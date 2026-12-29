//! Stop, discard and exit share ownership of recorder closure and resource release.

use super::*;

impl MeetingRuntime {
    /// Stop, finalize the transcript, and keep a note.
    ///
    /// **Everything below the `take` runs, whatever goes wrong.** This used to
    /// `?` out of three places -- the recorder thread having stopped, the
    /// recorder not answering, and the pump failing -- each of which left `Live`
    /// already taken and skipped the whole tail: no `OUTCOME_EVENT`, no
    /// `MeetingState::Idle`, no `meeting_window::set_visible(false)`, no
    /// `watch.forget`. The runtime was idle and the screen still said
    /// "Recording", with nothing left to press: `guard` in `useRefresh.ts` does
    /// not reload when a mutation throws, so the frontend stayed on `finishing`,
    /// where the meeting screen (then `SettingsMeetings.tsx`, now
    /// `views/Meetings.tsx`) renders no Stop or Discard and disables Start.
    /// Only restarting the application cleared it.
    ///
    /// A failure is an outcome now, not an early return -- `MeetingOutcome::
    /// Failed`, naming the WAV, which is already on disk by the time any of this
    /// can go wrong and is the one artefact that cannot be recreated.
    pub async fn stop(self: &Arc<Self>) -> Result<MeetingOutcome, String> {
        self.stop_session(None, None).await
    }

    pub(super) async fn stop_session(
        self: &Arc<Self>,
        expected: Option<String>,
        last_edit: Option<(u64, String)>,
    ) -> Result<MeetingOutcome, String> {
        let (generation, live) = {
            let mut lifecycle = self.lifecycle.lock().await;
            let mut held = self.live.lock().await;
            let live = held.as_ref().ok_or("no meeting is being recorded")?;
            if expected.is_some() && expected != calendar_link::session_id(&live.recording_path) {
                return Err(
                    "That meeting already ended. Refresh to see the current recording.".into(),
                );
            }
            let generation = lifecycle.begin_finish().map_err(str::to_owned)?;
            (
                generation,
                held.take().ok_or("no meeting is being recorded")?,
            )
        };
        // This sends synchronously, before any UI, provider, file or editor work.
        live.control.stop();
        let closing = close_recorder(&live.commands);
        let runtime = Arc::clone(self);
        // Losing an IPC caller must not abandon the recording in Finishing.
        let (confirmed, capture_closed) = oneshot::channel();
        let task = tokio::spawn(async move {
            if let (Some(session), Some((revision, text))) = (expected, last_edit) {
                // A stage which arrived later wins over this button's snapshot.
                let _ = runtime.notes.stage(&session, revision, text);
            }
            runtime
                .finish_stop(generation, live, closing, confirmed)
                .await
        });
        // The owned task keeps the slot until the writer has really finished.
        if tokio::time::timeout(Duration::from_secs(10), capture_closed)
            .await
            .is_err()
        {
            return Err("The recorder is still closing. Check Meetings for its status. New recordings are blocked until this one closes.".into());
        }
        task.await.map_err(|_| {
            "Meeting processing was interrupted. Check Meetings for recovery.".to_owned()
        })
    }

    async fn finish_stop(
        &self,
        generation: u64,
        live: Live,
        closing: impl std::future::Future<Output = Result<Finished, String>>,
        confirmed: oneshot::Sender<()>,
    ) -> MeetingOutcome {
        self.begin_progress(generation, FinalisationKind::Stop)
            .await;
        if let Some(session) = calendar_link::session_id(&live.recording_path) {
            self.shell.handoff(&session).await;
        }
        let notes = self.notes.take();
        self.emit_state(MeetingState::Finishing);
        let devices = async {
            while live.released.get().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::pin!(devices);
        if tokio::time::timeout(Duration::from_secs(3), &mut devices)
            .await
            .is_err()
        {
            self.progress_stage(FinalisationStage::StopUnconfirmed)
                .await;
            devices.await;
        }
        self.progress_stage(FinalisationStage::ClosingRecording)
            .await;
        let closed = closing.await;
        while closed.is_err() && live.recorder_end.get().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = confirmed.send(());
        self.progress_stage(FinalisationStage::FinishingLiveTranscript)
            .await;
        self.notes.flush().await;
        let Live {
            provider_id,
            languages,
            mut pump,
            cancel_pump,
            recording_path,
            stream_lease,
            model_loan,
            plan,
            started_at,
            ..
        } = live;

        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            self.shell.remember_panel_placement(),
        )
        .await;
        self.shell
            .window(WindowChange::Show(crate::meeting_window::Mode::Compact));

        let transcript = match tokio::time::timeout(Duration::from_secs(75), &mut pump).await {
            Ok(transcript) => pump_result(transcript),
            Err(_) => {
                let _ = cancel_pump.send(());
                let (retained, _) = pump_result(pump.await);
                (
                    retained,
                    Some("Live transcription timed out while stopping.".into()),
                )
            }
        };
        drop(stream_lease);
        let (active_model, languages, pending) = languages.finish().await;
        let save = SaveAs {
            title: note_title(plan.title.as_deref(), started_at),
            plan,
            notes,
            whole_pass_model: model_loan
                .as_ref()
                .map(|loan| loan.model_id().to_owned())
                .or_else(|| active_model.filter(|_| languages.len() > 1)),
            languages,
            language_notice: language::unconfirmed(pending.as_deref()),
        };
        let mut outcome = self
            .finish_recording(&provider_id, closed, transcript, &recording_path, &save)
            .await;
        // The note is saved, so nothing needs the meeting's model any more.
        if let MeetingOutcome::Failed { message } = &mut outcome {
            *message = self
                .seams
                .incidents
                .annotate(crate::diagnostics::Issue::MeetingSave, message);
        }
        drop(model_loan);
        // Whatever the outcome, the meeting ended here and not in a crash.
        draft::clear_unfinished(&recording_path);
        // Before Idle is published: a Quit waiting for this meeting to be
        // saved must see that it was not.
        if !matches!(outcome, MeetingOutcome::Saved { .. }) {
            crate::quit::meeting_ended_without_note();
        } else {
            self.notes.settled(&recording_path);
        }

        self.end_progress(generation).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
            self.shell.window(WindowChange::Hide);
            self.shell.window(WindowChange::Activatable(false));
            // Recording one Zoom call must not stop the next being offered,
            // even if Zoom never quit in between.
            self.watch.lock().await.watcher.forget(&provider_id);

            self.shell.outcome(&outcome);
        }
        outcome
    }

    /// Turn the recorder and provider replies into one outcome.
    ///
    /// Split out of [`MeetingRuntime::stop`] precisely so that `stop`'s tail
    /// runs on every path through here. Nothing in this function returns an
    /// `Err`: every failure it can meet becomes a `MeetingOutcome`.
    async fn finish_recording(
        &self,
        provider_id: &str,
        closed: Result<Finished, String>,
        live_transcript: (MeetingTranscript, Option<String>),
        recording_path: &std::path::Path,
        save: &SaveAs,
    ) -> MeetingOutcome {
        let path = recording_path.display().to_string();
        let finished = match closed {
            Ok(finished) => finished,
            Err(reason) => {
                tracing::error!(provider = provider_id, %reason, "the recording could not be closed");
                let mut message = failed_message(&path, &reason);
                // Only the typed notes' sidecar goes, on both arms below. The
                // recording is left with no note, so Meetings offers it under
                // Interrupted, and the plan beside it is what names and files
                // a note recovered from it (KNEG-365) and decides whether its
                // recording is kept (KNEG-409).
                let partial = SavedTranscript {
                    segments: notes::running_segments(&live_transcript.0),
                    speaker_note: None,
                    partial_note: None,
                    from_partials: true,
                    used_streaming: false,
                };
                if let Some(mut note) = compose_note(
                    save.title.clone(), &save.notes, &partial.segments,
                    "The recorder failed to close normally. These are the typed notes and any available live captions. Check Meetings to recover the recording.",
                    0.0, transcribed_by(provider_id, &partial).as_ref(),
                ) {
                    note.audio_duration_seconds = None;
                    self.progress_stage(FinalisationStage::SavingNote).await;
                    if save_pending_note(&self.db, &save.plan, note, recording_path).await.is_some() {
                        self.notes.settled(recording_path);
                        draft::remove_sidecar(recording_path);
                        message.push_str(" A note keeps the available text. Recover the recording from Meetings.");
                    } else {
                        message.push_str(" Check Meetings for recovery or copy the unsaved draft before quitting.");
                    }
                } else {
                    draft::remove_sidecar(recording_path);
                }
                return MeetingOutcome::Failed { message };
            }
        };

        let (transcript, failure) = live_transcript;
        self.keep(provider_id, finished, transcript, failure.as_deref(), save)
            .await
    }

    /// Abandon the meeting and delete the recording.
    #[cfg(all(test, feature = "tauri-test"))]
    pub(super) async fn cancel(self: &Arc<Self>) -> Result<(), String> {
        self.cancel_session(None).await
    }

    pub(super) async fn cancel_session(
        self: &Arc<Self>,
        expected: Option<String>,
    ) -> Result<(), String> {
        let runtime = Arc::clone(self);
        let task = tokio::spawn(async move { runtime.discard_session(expected).await });
        tokio::time::timeout(Duration::from_secs(10),task)
            .await.map_err(|_| "Discard has not finished. Check Meetings before leaving. The recording may still be closing.".to_owned())?
            .map_err(|_| "Discard was interrupted. Check Meetings for pending work.".to_owned())?
    }

    async fn discard_session(&self, expected: Option<String>) -> Result<(), String> {
        let (generation, live) = {
            let mut lifecycle = self.lifecycle.lock().await;
            let mut held = self.live.lock().await;
            if let (Some(expected), Some(live)) = (expected, held.as_ref()) {
                if Some(expected) != calendar_link::session_id(&live.recording_path) {
                    return Err("That meeting already ended. Nothing was discarded.".into());
                }
            }
            let generation = lifecycle.begin_finish().map_err(str::to_owned)?;
            (
                generation,
                held.take().ok_or("no meeting is being recorded")?,
            )
        };
        let recording_path = live.recording_path.clone();
        let marker = {
            let path = recording_path.clone();
            // Freeze the revision before preparing the receipt. An edit arriving
            // during disk I/O must never receive a false acknowledgement.
            let text = self.notes.take();
            let plan = live.plan.clone();
            let started = live.started_at;
            tokio::task::spawn_blocking(move || discard::begin(&path, text, &plan, started))
                .await
                .unwrap_or_else(|_| Err("Discard preparation interrupted".into()))
        };
        if let Err(error) = marker {
            self.notes.resume(&recording_path);
            self.live.lock().await.replace(live);
            self.lifecycle
                .lock()
                .await
                .resume_after_failed_discard(generation);
            self.emit_state(MeetingState::Recording);
            return Err(format!("The meeting was not discarded. The request could not be saved: {error}. Press Stop and save to keep the meeting."));
        }
        // Before the recorder: once its audio ends, an uncancelled transcriber
        // finishes normally and waits for words that are being thrown away.
        let _ = live.cancel_pump.send(());
        live.control.stop();
        let (reply, released) = oneshot::channel();
        let _ = live.commands.send(RecorderCommand::Cancel { reply });
        self.emit_state(MeetingState::Finishing);
        self.notes.flush().await;
        let _ = live.pump.await;
        let _ = live.languages.finish().await;
        drop(live.stream_lease);
        if released.await.is_err() {
            while live.recorder_end.get().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let result = discard::finish(&self.db, &recording_path).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
            self.shell.window(WindowChange::Hide);
            self.shell.window(WindowChange::Activatable(false));
            self.watch.lock().await.watcher.forget(&live.provider_id);
            let outcome = match &result {
                Ok(note_id) => {
                    self.notes.settled(&recording_path);
                    MeetingOutcome::Cancelled { note_id: *note_id }
                }
                Err(_) => MeetingOutcome::Failed {
                    message: "Discard is pending. Reopen Meetings to finish saving the notes and deleting audio.".into(),
                },
            };
            self.shell.outcome(&outcome);
        }
        result
            .map(|_| ())
            .map_err(|error| format!("Discard is pending. {error}"))
    }

    /// Close a meeting that is being recorded because the application is
    /// exiting, and keep everything it has.
    ///
    /// The recorder is closed as Stop closes it, so the WAV has its header, and
    /// nothing more is done: no transcription, no note. The recording, what
    /// was typed, the plan and the marker that says the meeting never ended
    /// all stay, and the next launch offers it for recovery from every screen.
    ///
    /// Until KNEG-563 the shutdown called [`Self::cancel`] here, which deleted
    /// the recording of a meeting nobody had chosen to discard.
    ///
    /// Does nothing while a meeting is being saved or none is running. The
    /// phase is left at finishing on purpose: the process is ending, and that
    /// refuses a new meeting until it has.
    pub async fn end_for_exit(&self) {
        if tokio::time::timeout(Duration::from_secs(8), self.shutdown_capture())
            .await
            .is_err()
        {
            tracing::warn!("Exit deadline reached. Retaining meeting files for recovery.");
        }
    }

    async fn shutdown_capture(&self) {
        let mut lifecycle = self.lifecycle.lock().await;
        lifecycle.exit();
        if lifecycle.begin_finish().is_err() {
            return;
        }
        drop(lifecycle);
        let Some(live) = self.live.lock().await.take() else {
            return;
        };
        // Send Finish before asking the panel for its last edit.
        let closing = close_recorder(&live.commands);
        if let Err(reason) = self
            .shell
            .flush_typed_notes(std::time::Duration::from_secs(2))
            .await
        {
            tracing::warn!(%reason, "typed notes could not be collected while exiting");
        }
        // A bounded sidecar failure must not make RAM the last copy on exit.
        let typed = self.notes.take();
        if !self.notes.flush().await && !typed.trim().is_empty() {
            let note = kw_notes_core::notes::NewNote {
                title: note_title(live.plan.title.as_deref(), live.started_at),
                content: typed,
                note_type: Some("meeting".into()),
                recording_details: Some("Saved while exiting. Recover this recording in Meetings to add the transcript.".into()),
                ..Default::default()
            };
            if save::save_pending_note(&self.db, &live.plan, note, &live.recording_path)
                .await
                .is_some()
            {
                self.notes.settled(&live.recording_path);
            } else {
                tracing::error!("The last meeting draft could not be saved to the sidecar or the local database.");
            }
        }

        let closed = closing.await;
        let _ = live.cancel_pump.send(());
        if let Err(err) = live.pump.await {
            tracing::warn!(error = %err, "the transcription task failed while exiting");
        }
        let _ = live.languages.finish().await;
        drop(live.stream_lease);
        match closed {
            Ok(_) => tracing::info!(
                recording = %live.recording_path.display(),
                "the application is exiting during a meeting; its recording is kept for recovery"
            ),
            Err(reason) => tracing::warn!(
                recording = %live.recording_path.display(),
                %reason,
                "the recording could not be closed while exiting; it is kept as it is"
            ),
        }
    }
}

/// Ask the recorder to stop, and wait for what it wrote.
///
/// A free function taking the command channel rather than a `MeetingRuntime`
/// method, for the reason `resolve_key_ref` is one: it can then be reasoned
/// about, and its three failures named, with no `AppHandle` in sight. Each of
/// those three used to be a `?` in `stop`.
pub(super) fn close_recorder(
    commands: &sync_mpsc::Sender<RecorderCommand>,
) -> impl std::future::Future<Output = Result<Finished, String>> + use<> {
    let (reply, result) = oneshot::channel();
    let sent = commands.send(RecorderCommand::Finish { reply }).is_ok();
    async move {
        if !sent {
            return Err("the recording thread had already stopped".to_owned());
        }
        result
            .await
            .map_err(|_| "the recording thread did not answer".to_owned())?
    }
}
