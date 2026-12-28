//! What a meeting does to the application around it: the windows, the events
//! the screens listen for, the tray and the level meters.
//!
//! One trait rather than an `AppHandle` held by the runtime, so the runtime's
//! own lifecycle -- Start, Stop, Discard, Recover and exit -- can be driven by
//! the runtime harness (`runtime_harness.rs`) with nothing but a temporary
//! database and directory. [`TauriShell`] is the application's, and each
//! method is the call the runtime made directly before this seam existed,
//! unchanged.

use std::sync::Arc;
use std::time::Duration;

use kw_meeting_core::TranscriptEvent;
use tauri::{AppHandle, Emitter as _, Manager as _};
use tokio::sync::watch;
use tokio::time::Instant;

use super::finalisation::FinalisationUpdate;
use super::recorder::{Levels, LostSources, RecordingFile};
use super::{
    MeetingOutcome, MeetingState, Offer, OFFER_EVENT, OUTCOME_EVENT, PLAN_CHANGED_EVENT,
    STATE_EVENT, TRANSCRIPT_EVENT,
};
use crate::audio_level::{LevelSession, LevelSource};

/// A change to the one meeting window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowChange {
    Show(crate::meeting_window::Mode),
    Hide,
    /// Show or hide it by whether it has something to say (KNEG-167).
    Reconcile(bool),
    /// Whether it may take focus.
    Activatable(bool),
    /// Bring it back if it was minimised: it has something to say that can't
    /// wait.
    Restore,
}

/// What the platform says about the meeting window, for `meeting_status`.
#[derive(Debug, Clone, Default)]
pub(super) struct WindowReport {
    pub(super) excluded: Option<kw_overlay::CaptureExclusion>,
    pub(super) activatable: Option<bool>,
}

/// Everything the meeting runtime does outside itself.
#[async_trait::async_trait]
pub(super) trait MeetingShell: Send + Sync + std::fmt::Debug {
    async fn indicate(&self, session: &str, restore: bool) -> Result<(), String>;
    /// The recording was stopped because its sign was not confirmed in time,
    /// `slept` when that was the computer sleeping (KNEG-725).
    fn indicator_lost(&self, slept: bool);
    async fn handoff(&self, session: &str);
    /// Tell the screens and the tray what the session is doing.
    fn state(&self, state: MeetingState);
    /// One piece of live transcript, as it is produced.
    fn transcript(&self, event: &TranscriptEvent);
    /// How the meeting ended.
    fn outcome(&self, outcome: &MeetingOutcome);
    /// The recording offer, or `None` to withdraw it, to the meeting window only.
    fn offer(&self, offer: Option<&Offer>) -> Result<(), String>;
    /// Where Stop or recovery has got to.
    fn progress(&self, update: FinalisationUpdate);
    /// The running meeting's plan was edited, a capture stopped, or saving the
    /// audio stopped or resumed: every window reads the status again.
    fn plan_changed(&self);
    /// A note was completed: its speakers and summary may now be worked on.
    fn note_completed(&self, note_id: i64);
    fn window(&self, change: WindowChange);
    /// Keep where the panel was, before it changes size.
    async fn remember_panel_placement(&self);
    /// Publish the captures' levels for the Meetings page (KNEG-371).
    fn meters(&self, levels: Levels);
    /// Ask the meeting window for typed notes it has not sent yet.
    async fn flush_typed_notes(&self, within: Duration) -> Result<(), String>;
    /// What the platform reports about the meeting window.
    fn window_report(&self) -> WindowReport;
}

/// The application's shell.
pub(super) struct TauriShell {
    app: AppHandle,
}

impl std::fmt::Debug for TauriShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TauriShell").finish_non_exhaustive()
    }
}

impl TauriShell {
    pub(super) const fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[async_trait::async_trait]
impl MeetingShell for TauriShell {
    async fn indicate(&self, session: &str, restore: bool) -> Result<(), String> {
        super::indicator::verify(&self.app, session, restore).await
    }

    async fn handoff(&self, session: &str) {
        if !super::indicator::handoff(&self.app, session).await {
            let _ = crate::window_ipc::deliver(&self.app, "main", "meeting-edit-unconfirmed", &());
        }
    }

    fn indicator_lost(&self, slept: bool) {
        let _ = crate::window_ipc::deliver(&self.app, "main", "meeting-indicator-lost", &slept);
    }

    fn state(&self, state: MeetingState) {
        super::indicator::set_state(&self.app, state);
        crate::tray::meeting(&self.app, state.is_running());

        deliver_meeting_event(&self.app, STATE_EVENT, &state);
    }

    fn transcript(&self, event: &TranscriptEvent) {
        deliver_meeting_event(&self.app, TRANSCRIPT_EVENT, event);
    }

    fn outcome(&self, outcome: &MeetingOutcome) {
        deliver_meeting_event(&self.app, OUTCOME_EVENT, outcome);
    }

    fn offer(&self, offer: Option<&Offer>) -> Result<(), String> {
        crate::window_ipc::deliver(&self.app, crate::meeting_window::LABEL, OFFER_EVENT, &offer)
            .map_err(|err| err.to_string())
    }

    fn progress(&self, update: FinalisationUpdate) {
        let _ = self.app.emit("meeting-progress", update);
    }

    fn plan_changed(&self) {
        let _ = self.app.emit(PLAN_CHANGED_EVENT, ());
    }

    fn note_completed(&self, note_id: i64) {
        let _ = self.app.emit(crate::speaker_labels::EVENT, note_id);
        let _ = self.app.emit(crate::summaries::SUMMARY_EVENT, note_id);
    }

    fn window(&self, change: WindowChange) {
        match change {
            WindowChange::Show(mode) => crate::meeting_window::show(&self.app, mode),
            WindowChange::Hide => crate::meeting_window::hide(&self.app),
            WindowChange::Reconcile(something) => {
                crate::meeting_window::reconcile(&self.app, something);
            }
            WindowChange::Activatable(activatable) => {
                crate::meeting_window::set_activatable(&self.app, activatable);
            }
            WindowChange::Restore => crate::meeting_window::unminimize(&self.app),
        }
    }

    async fn remember_panel_placement(&self) {
        crate::meeting_window::remember_panel_placement(&self.app).await;
    }

    fn meters(&self, levels: Levels) {
        // "You", and "Others" when system audio opened. Each publisher ends by
        // itself when the recorder thread drops its capture, however the
        // meeting ends.
        crate::audio_level::publish(
            &self.app,
            LevelSession::Meeting,
            LevelSource::Microphone,
            levels.microphone,
        );
        if let Some(system) = levels.system {
            crate::audio_level::publish(
                &self.app,
                LevelSession::Meeting,
                LevelSource::System,
                system,
            );
        }
    }

    async fn flush_typed_notes(&self, within: Duration) -> Result<(), String> {
        crate::quit::flush_typed_notes(&self.app, within).await
    }

    fn window_report(&self) -> WindowReport {
        // Asked of the window rather than remembered, so the screen reports
        // what the platform actually did rather than what was attempted at
        // startup.
        let window = self.app.get_webview_window(crate::meeting_window::LABEL);
        WindowReport {
            excluded: window
                .as_ref()
                .map(crate::meeting_window::capture_exclusion),
            activatable: window
                .as_ref()
                .and_then(crate::overlay::native_handle)
                .and_then(|handle| {
                    kw_platform::window::is_non_activating(handle)
                        .ok()
                        .map(|n| !n)
                }),
        }
    }
}

/// Have every window read the status again when a capture stops (KNEG-708), and
/// when saving the audio stops or resumes (KNEG-736), and bring back a minimised
/// meeting window when it stops. Ends with the recorder thread, which holds the
/// other halves.
pub(super) async fn tell_windows(
    shell: Arc<dyn MeetingShell>,
    mut lost: watch::Receiver<LostSources>,
    mut file: watch::Receiver<RecordingFile>,
    pause: Duration,
) {
    let mut back = WindowReturn::new(pause);
    loop {
        let changed = tokio::select! {
            changed = lost.changed() => changed,
            changed = file.changed() => changed,
            () = tokio::time::sleep_until(back.next), if back.put_off => Ok(()),
        };
        if changed.is_err() {
            return;
        }
        let failing = file.borrow().failing.is_some();
        if back.is_due(failing, Instant::now()) {
            shell.window(WindowChange::Restore);
        }
        shell.plan_changed();
    }
}

/// When a minimised meeting window comes back because the audio isn't being
/// saved, which it can't say while it is minimised.
///
/// Coming back covers what the person is doing, and may take the keyboard, so
/// there is a pause before it does that again. If saving stops again sooner than
/// that, the window comes back after the pause, unless saving works by then.
#[derive(Debug)]
struct WindowReturn {
    pause: Duration,
    failing: bool,
    put_off: bool,
    /// Not before this.
    next: Instant,
}

impl WindowReturn {
    fn new(pause: Duration) -> Self {
        Self {
            pause,
            failing: false,
            put_off: false,
            next: Instant::now(),
        }
    }

    fn is_due(&mut self, failing: bool, now: Instant) -> bool {
        self.put_off = failing && (self.put_off || !self.failing);
        self.failing = failing;
        let due = self.put_off && now >= self.next;
        if due {
            self.put_off = false;
            self.next = now + self.pause;
        }
        due
    }
}

/// Deliver a meeting event to the two windows that show meetings.
fn deliver_meeting_event(app: &AppHandle, name: &'static str, payload: &impl serde::Serialize) {
    for label in ["main", crate::meeting_window::LABEL] {
        if let Err(err) = crate::window_ipc::deliver(app, label, name, payload) {
            tracing::warn!(error = %err, event = name, window = label, "could not deliver a meeting event");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_came_back_does_so_again_only_after_the_pause() {
        let pause = Duration::from_secs(300);
        let mut back = WindowReturn::new(pause);
        let start = back.next;
        let at = |seconds| start + Duration::from_secs(seconds);

        assert!(!back.is_due(false, at(10)));
        assert!(back.is_due(true, at(20)));
        assert!(!back.is_due(true, at(400)), "said once for each failure");
        // Saving works again, and stops again long after that.
        assert!(!back.is_due(false, at(410)));
        assert!(back.is_due(true, at(420)));

        // Again within the pause: put off, and still due once it is over.
        assert!(!back.is_due(false, at(430)));
        assert!(!back.is_due(true, at(440)));
        assert!(back.put_off);
        assert!(!back.is_due(true, at(719)));
        assert!(back.is_due(true, at(720)));
        assert!(!back.put_off);

        // Saving works by then: there is nothing left to say.
        assert!(!back.is_due(false, at(730)));
        assert!(!back.is_due(true, at(740)));
        assert!(!back.is_due(false, at(750)));
        assert!(!back.put_off);
        assert!(!back.is_due(false, at(1100)));
    }
}
