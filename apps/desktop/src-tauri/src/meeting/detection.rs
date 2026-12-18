//! Meeting surveys, prompt delivery and offer dismissal.

use super::*;

impl MeetingRuntime {
    /// Poll for meetings and offer to record one, once per meeting.
    ///
    /// Called on a timer. Returns nothing: an offer is delivered by showing the
    /// notification window, and there is deliberately no path from here to
    /// [`Self::start`].
    pub async fn poll_for_meetings(&self) {
        // Nothing to look for while a meeting is being recorded or finished. A
        // Start after this check may overlap one survey; its result is then
        // discarded by the check under the lock below.
        let Some(ticket) = self.lifecycle.lock().await.poll_ticket() else {
            return;
        };

        // Both readings from one process table, so the capture list and the
        // process list are the same instant. The survey reads every process and
        // every audio session on every capture device, synchronously, so it runs
        // on a blocking thread and before the lifecycle lock is taken: a Start or
        // Stop pressed meanwhile doesn't wait for it (KNEG-613; about 6 ms on an
        // 8-core laptop with 318 processes, measured 2026-12-10).
        let survey = match tokio::task::spawn_blocking(meeting_detect::survey).await {
            Ok(survey) => survey,
            Err(err) => {
                tracing::warn!(error = %err, "the meeting detection survey failed");
                return;
            }
        };
        let lists: Lists =
            kw_storage::settings::get_or(self.db.pool(), LISTS_KEY, Lists::default())
                .await
                .unwrap_or_default();
        let prompt = kw_storage::settings::get_or(self.db.pool(), PROMPT_KEY, PROMPT_BY_DEFAULT)
            .await
            .unwrap_or(PROMPT_BY_DEFAULT);

        // Hold the transition lock until the offer is delivered. A start cannot
        // slip between `consider` and the window operation, and finishing is not
        // mistaken for idle merely because it already took `Live` out. Asked
        // again here, because a meeting may have started during the survey, or
        // started and ended; the decision is made under the lock, from a
        // reading a few milliseconds old.
        let lifecycle = self.lifecycle.lock().await;
        if !lifecycle.still_may_poll(ticket) {
            return;
        }
        let detected = meeting_detect::detect(&survey.running, &survey.capturing, &lists);

        let transition = {
            let mut held = self.watch.lock().await;
            held.detected = detected.clone();
            held.microphone = Some(survey.microphone);
            // `consider` runs whether or not prompting is on, so its
            // already-offered bookkeeping stays correct if the setting is turned
            // on mid-call -- otherwise switching it on would immediately prompt
            // for a meeting that started an hour ago.
            held.watcher.consider(&detected, prompt)
        };

        match transition {
            Transition::Offer(offer) => {
                tracing::info!("meeting detected; recording offered");
                if let Err(err) = self.shell.offer(Some(&offer)) {
                    tracing::warn!(error = %err, "could not deliver the recording offer");
                }
                self.shell
                    .window(WindowChange::Show(crate::meeting_window::Mode::Compact));
            }
            Transition::Withdraw => {
                tracing::info!("the meeting behind the recording offer ended");
                if let Err(err) = self.shell.offer(None) {
                    tracing::warn!(error = %err, "could not withdraw the recording offer");
                }
                self.shell.window(WindowChange::Hide);
            }
            Transition::None => {}
        }

        // This must run after every poll that reached the transition, including
        // `None`: KNEG-167 is specifically the case where a missed hide edge
        // leaves no transition to correct the empty visible window.
        let offer_outstanding = {
            let held = self.watch.lock().await;
            held.watcher.outstanding_offer().is_some()
        };
        let has_something_to_say =
            window_has_something_to_say(lifecycle.phase(), offer_outstanding);
        self.shell
            .window(WindowChange::Reconcile(has_something_to_say));
    }

    /// Dismiss the outstanding offer without recording.
    ///
    /// The provider stays suppressed until its current call ends, which is what
    /// stops a dismissed offer coming back five seconds later without swallowing
    /// the next call in a client that remains open.
    pub async fn dismiss(&self) {
        let lifecycle = self.lifecycle.lock().await;
        if !lifecycle.may_poll() {
            return;
        }
        let mut watch = self.watch.lock().await;
        if watch.watcher.outstanding_offer().is_none() {
            return;
        }
        watch.watcher.dismiss();
        drop(watch);
        self.shell.window(WindowChange::Hide);
        if let Err(err) = self.shell.offer(None) {
            tracing::warn!(error = %err, "could not clear the recording offer");
        }
    }

    /// Start the detection timer.
    ///
    /// Spawned once at startup and runs for the life of the process. The interval
    /// ticks regardless of how long a poll took, and a poll that overran simply
    /// makes the next one immediate rather than accumulating.
    ///
    /// `tauri::async_runtime::spawn`, not `tokio::spawn`. This is called from
    /// the `setup` hook, which runs on the main thread with no Tokio runtime
    /// entered, and bare `tokio::spawn` panics there -- taking the whole
    /// process down before the first window is usable. Every other background
    /// task in this crate already spawns this way; this one did not, and no
    /// test caught it because the panic needs a real Tauri app to happen in.
    pub fn watch(self: &Arc<Self>) {
        let runtime = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut ticker = tokio::time::interval(DETECT_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                runtime.poll_for_meetings().await;
            }
        });
    }
}
