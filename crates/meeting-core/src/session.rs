//! Ownership of a recording generation. No device, UI or database dependencies.
use kw_audio_core::CapturePermit;
use tokio::sync::watch;

/// One handle per start. Closing it permanently disables both inputs and
/// wakes asynchronous preparation, even if a driver is still opening.
#[derive(Debug, Clone)]
pub struct CaptureControl {
    permit: CapturePermit,
    closed: watch::Sender<bool>,
}

impl Default for CaptureControl {
    fn default() -> Self {
        Self {
            permit: CapturePermit::default(),
            closed: watch::Sender::new(false),
        }
    }
}

impl CaptureControl {
    #[must_use]
    pub fn permit(&self) -> &CapturePermit {
        &self.permit
    }
    pub fn stop(&self) {
        self.permit.close();
        self.closed.send_replace(true);
    }
    pub async fn stopped(&self) {
        let mut closed = self.closed.subscribe();
        let _ = closed.wait_for(|done| *done).await;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SessionPhase {
    #[default]
    Idle,
    Starting,
    Recording,
    Finishing,
}

/// The microphone can be in use during device preparation.
#[must_use]
pub const fn microphone_under_way(phase: SessionPhase) -> bool {
    matches!(phase, SessionPhase::Starting | SessionPhase::Recording)
}

#[must_use]
pub const fn window_has_something_to_say(phase: SessionPhase, offer_outstanding: bool) -> bool {
    !matches!(phase, SessionPhase::Idle) || offer_outstanding
}

/// Serialises meeting transitions and identifies the session completing them.
///
/// The generation is not an allowance for concurrent meetings. Starts are
/// refused while recording or finishing. It is the second line of defence: a
/// completion carrying an older generation cannot publish Idle or hide a
/// window belonging to a later session even if a future caller changes that
/// policy.
#[derive(Debug, Default)]
pub struct SessionLifecycle {
    phase: SessionPhase,
    generation: u64,
    control: CaptureControl,
    exiting: bool,
}

impl SessionLifecycle {
    #[must_use]
    pub fn control(&self) -> CaptureControl {
        self.control.clone()
    }

    pub fn exit(&mut self) {
        self.exiting = true;
        self.control.stop();
    }

    #[must_use]
    pub const fn exiting(&self) -> bool {
        self.exiting
    }

    #[must_use]
    pub fn recording(&self, generation: u64) -> bool {
        self.phase == SessionPhase::Recording && self.generation == generation
    }

    #[must_use]
    pub const fn phase(&self) -> SessionPhase {
        self.phase
    }

    /// Discard may resume recording only if its durable intent could not
    /// be written and this generation is still the session being closed.
    pub fn resume_after_failed_discard(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Finishing {
            return false;
        }
        self.phase = SessionPhase::Recording;
        true
    }

    pub fn begin_start(&mut self) -> Result<u64, &'static str> {
        if self.exiting {
            return Err("The app is closing.");
        }
        if self.phase != SessionPhase::Idle {
            return Err("a meeting is already starting, recording, or finishing");
        }
        self.generation = self.generation.wrapping_add(1);
        self.control = CaptureControl::default();
        self.phase = SessionPhase::Starting;
        Ok(self.generation)
    }

    pub fn started(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Starting {
            return false;
        }
        self.phase = SessionPhase::Recording;
        true
    }

    pub fn start_failed(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Starting {
            return false;
        }
        self.control.stop();
        self.phase = SessionPhase::Idle;
        true
    }

    pub fn begin_finish(&mut self) -> Result<u64, &'static str> {
        if self.phase != SessionPhase::Recording {
            return Err("no meeting is being recorded");
        }
        self.phase = SessionPhase::Finishing;
        Ok(self.generation)
    }

    pub fn begin_recovery(&mut self) -> Result<u64, &'static str> {
        if self.exiting {
            return Err("The app is closing.");
        }
        if self.phase != SessionPhase::Idle {
            return Err("finish the current meeting before recovering a recording");
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = SessionPhase::Finishing;
        Ok(self.generation)
    }

    pub fn finished(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Finishing {
            return false;
        }
        self.control.stop();
        self.phase = SessionPhase::Idle;
        true
    }

    #[must_use]
    pub const fn may_poll(&self) -> bool {
        !self.exiting && matches!(self.phase, SessionPhase::Idle)
    }

    /// Detection may survey now: the generation to hand back to
    /// [`Self::still_may_poll`] once the survey is in (KNEG-613).
    #[must_use]
    pub const fn poll_ticket(&self) -> Option<u64> {
        if self.may_poll() {
            Some(self.generation)
        } else {
            None
        }
    }

    /// Detection may still use a survey begun with `ticket`: polling is
    /// allowed, and no session started or was recovered meanwhile. The phase
    /// alone can't say so, because a Start that failed or a meeting already
    /// stopped leaves it Idle again.
    #[must_use]
    pub const fn still_may_poll(&self, ticket: u64) -> bool {
        self.may_poll() && self.generation == ticket
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_is_sticky_and_cannot_cross_a_generation() {
        let mut session = SessionLifecycle::default();
        let first = session.begin_start().unwrap();
        let old = session.control();
        assert!(session.start_failed(first));
        old.stopped().await;
        let second = session.begin_start().unwrap();
        old.stop();
        let new = session.control();
        assert!(!new.permit().cancelled());
        session.exit();
        new.stopped().await;
        assert!(new.permit().cancelled());
        assert!(session.start_failed(second));
        assert!(session.begin_start().is_err() && session.begin_recovery().is_err());
        assert!(!session.may_poll());
    }
    #[test]
    fn finishing_blocks_both_a_new_start_and_detection_polling() {
        let mut lifecycle = SessionLifecycle::default();
        let generation = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(generation));
        assert_eq!(lifecycle.begin_finish().unwrap(), generation);

        assert!(!lifecycle.may_poll());
        assert_eq!(
            lifecycle.begin_start(),
            Err("a meeting is already starting, recording, or finishing")
        );
        assert_eq!(lifecycle.phase, SessionPhase::Finishing);
    }

    #[test]
    fn recovery_reserves_the_meeting_slot_until_it_finishes() {
        let mut lifecycle = SessionLifecycle::default();
        let recovery = lifecycle.begin_recovery().unwrap();
        assert!(!lifecycle.may_poll());
        assert!(lifecycle.begin_start().is_err());
        assert!(lifecycle.begin_recovery().is_err());
        assert!(lifecycle.finished(recovery));
        assert!(lifecycle.may_poll());
        assert!(lifecycle.begin_start().is_ok());
    }

    #[test]
    fn an_old_completion_cannot_idle_or_hide_a_newer_session() {
        let mut lifecycle = SessionLifecycle::default();
        let first = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(first));
        assert_eq!(lifecycle.begin_finish().unwrap(), first);
        assert!(lifecycle.finished(first));

        let second = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(second));
        assert!(!lifecycle.finished(first));
        assert_eq!(lifecycle.phase, SessionPhase::Recording);
        assert!(!lifecycle.may_poll());
    }

    #[test]
    fn a_failed_start_releases_only_its_own_reservation() {
        let mut lifecycle = SessionLifecycle::default();
        let first = lifecycle.begin_start().unwrap();
        assert!(lifecycle.start_failed(first));
        assert_eq!(lifecycle.phase, SessionPhase::Idle);
        assert!(lifecycle.may_poll());

        let second = lifecycle.begin_start().unwrap();
        assert!(!lifecycle.start_failed(first));
        assert_eq!(lifecycle.phase, SessionPhase::Starting);
        assert!(lifecycle.start_failed(second));
    }

    #[test]
    fn a_survey_taken_while_a_session_came_and_went_is_not_used() {
        // KNEG-613: the poll surveys outside the lock, so a Start can begin and
        // end while it runs. The phase alone is Idle again afterwards; the
        // ticket taken before the survey is what tells the reading is stale.
        let mut lifecycle = SessionLifecycle::default();
        let unchanged = lifecycle.poll_ticket().unwrap();
        assert!(lifecycle.still_may_poll(unchanged));

        let failed = lifecycle.poll_ticket().unwrap();
        let start = lifecycle.begin_start().unwrap();
        assert!(lifecycle.start_failed(start));
        assert!(lifecycle.may_poll());
        assert!(!lifecycle.still_may_poll(failed));

        let stopped = lifecycle.poll_ticket().unwrap();
        let start = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(start));
        assert_eq!(lifecycle.begin_finish().unwrap(), start);
        assert!(lifecycle.finished(start));
        assert!(!lifecycle.still_may_poll(stopped));

        let recovered = lifecycle.poll_ticket().unwrap();
        let recovery = lifecycle.begin_recovery().unwrap();
        assert!(lifecycle.finished(recovery));
        assert!(!lifecycle.still_may_poll(recovered));

        let recording = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(recording));
        assert_eq!(lifecycle.poll_ticket(), None);
    }
    #[test]
    fn only_a_current_discard_may_reopen_its_recording() {
        let mut lifecycle = SessionLifecycle::default();
        let start = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(start));
        let finish = lifecycle.begin_finish().unwrap();
        assert!(!lifecycle.resume_after_failed_discard(finish + 1));
        assert!(lifecycle.resume_after_failed_discard(finish));
        assert_eq!(lifecycle.phase(), SessionPhase::Recording);
        assert!(!lifecycle.finished(finish));
    }
}
