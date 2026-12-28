//! The startup task owns all preparation. A dropped IPC response does not
//! release the recording slot. No device or provider call holds that lock.
use super::*;
use crate::diagnostics::Issue;
use kw_local_api::discovery::AccessGuard;
use kw_meeting_core::session::CaptureControl;
use std::future::Future;

const REVOKED: &str = "Local API access was revoked before capture started.";
const CANCELLED: &str = "Meeting startup was cancelled.";
const INDICATOR_LEASE: Duration = Duration::from_secs(2);
/// A round of [`MeetingRuntime::watch_indicator`] takes under two seconds. One
/// that took this long was the computer sleeping, not a slow window.
const SLEPT: Duration = Duration::from_secs(30);

struct Attempt {
    generation: u64,
    control: CaptureControl,
    api: Option<Arc<AccessGuard>>,
    ended: Option<Arc<OnceLock<RecorderEnd>>>,
}

impl Attempt {
    async fn before_grant<T>(
        &self,
        seconds: u64,
        step: &str,
        task: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let revoked = async {
            match &self.api {
                Some(api) => api.wait_revoked().await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            biased;
            () = self.control.stopped() => Err(CANCELLED.into()),
            () = revoked => Err(REVOKED.into()),
            result = tokio::time::timeout(Duration::from_secs(seconds),task) =>
                result.map_err(|_|format!("Timed out while {step}."))?,
        }
    }

    fn grant(&self, activation: &sync_mpsc::Sender<()>) -> Result<(), String> {
        // The only operation under the revocation lock is a nonblocking,
        // one-shot grant. A subsequent API disconnect cannot retain ownership.
        let commit = || {
            if !self.control.permit().grant(INDICATOR_LEASE) {
                return Err(CANCELLED.to_owned());
            }
            activation
                .send(())
                .map_err(|_| "The prepared recorder has stopped.".to_owned())
        };
        match &self.api {
            Some(guard) => guard
                .while_active(commit)
                .ok_or_else(|| REVOKED.to_owned())?,
            None => commit(),
        }
    }
}

impl MeetingRuntime {
    /// Begin a meeting, to be saved as `plan` says.
    pub async fn start(
        self: &Arc<Self>,
        provider_id: &str,
        system_audio: bool,
        plan: MeetingPlan,
        calendar: CalendarLinkChoice,
    ) -> Result<Sources, String> {
        self.start_authorized(provider_id, system_audio, plan, calendar, None, None)
            .await
    }

    pub(crate) async fn start_authorized(
        self: &Arc<Self>,
        provider_id: &str,
        system_audio: bool,
        plan: MeetingPlan,
        calendar: CalendarLinkChoice,
        offer_generation: Option<u64>,
        api_guard: Option<Arc<AccessGuard>>,
    ) -> Result<Sources, String> {
        let runtime = Arc::clone(self);
        let provider_id = provider_id.to_owned();
        tokio::spawn(async move {
            let _microphone_use = crate::capture_interlock::CaptureInterlock::shared().recording()?;
            let mut attempt = {
                let mut lifecycle = runtime.lifecycle.lock().await;
                if let Some(expected) = offer_generation {
                    let watch = runtime.watch.lock().await;
                    if watch.watcher.offer_generation() != Some(expected) {
                        return Err("The meeting offer has ended.".into());
                    }
                }
                let generation = lifecycle.begin_start().map_err(str::to_owned)?;
                runtime.emit_state(MeetingState::Starting);
                Attempt { generation, control: lifecycle.control(), api: api_guard, ended: None }
            };
            let generation = attempt.generation;
            let result = async {
                let plan = attempt.before_grant(10,"reading meeting preferences",plan_at_start(&runtime.db, plan, &provider_id, calendar)).await?;
                runtime.start_live(&provider_id,system_audio,plan,&mut attempt).await
            }.await;
            match result {
                Ok(sources) => Ok(sources),
                Err(message) => {
                    attempt.control.stop();
                    if let Some(ended) = attempt.ended {
                        if ended.get().is_none() {
                            let wait = async {
                                while ended.get().is_none() { tokio::time::sleep(Duration::from_millis(10)).await; }
                            };
                            if tokio::time::timeout(Duration::from_secs(2),wait).await.is_err() {
                                let owner = Arc::clone(&runtime);
                                tokio::spawn(async move {
                                    while ended.get().is_none() { tokio::time::sleep(Duration::from_millis(50)).await; }
                                    owner.failed_start(generation).await;
                                });
                                return Err(format!("{message} Waiting for the recorder to close. Check Meetings for retained audio."));
                            }
                        }
                    }
                    runtime.failed_start(generation).await;
                    Err(message)
                }
            }
        }).await.map_err(|_|"Meeting startup was interrupted. Check Meetings before retrying.".to_owned())?
    }

    async fn failed_start(&self, generation: u64) {
        if self.lifecycle.lock().await.start_failed(generation) {
            self.emit_state(MeetingState::Idle);
            // Record can be pressed on a meeting offer, which then says why
            // nothing is recorded. It would be hidden with the window.
            let offered = {
                let watch = self.watch.lock().await;
                watch.watcher.outstanding_offer().is_some()
            };
            self.shell.window(if offered {
                WindowChange::Show(crate::meeting_window::Mode::Compact)
            } else {
                WindowChange::Hide
            });
            self.shell.window(WindowChange::Activatable(false));
        }
    }

    async fn start_live(
        self: &Arc<Self>,
        provider_id: &str,
        system_audio: bool,
        resolved: calendar_link::StartPlan,
        attempt: &mut Attempt,
    ) -> Result<Sources, String> {
        let calendar_link::StartPlan {
            mut plan,
            mut notice,
            choices,
        } = resolved;
        let explain = |issue, error: String| {
            if attempt.control.permit().cancelled() || matches!(error.as_str(), REVOKED | CANCELLED)
            {
                error
            } else {
                self.seams.incidents.annotate(issue, &error)
            }
        };
        let provider_error = |error| explain(Issue::MeetingProvider, error);
        let client = resolve_client(provider_id).map_err(provider_error)?;
        let processing = Arc::new(
            self.policy
                .processing()
                .enter(crate::processing::meeting_on_device(provider_id))
                .map_err(|e| e.to_string())?,
        );
        let credentials = Arc::clone(&self.credentials);
        let id = provider_id.to_owned();
        let key_ref = attempt
            .before_grant(10, "checking provider credentials", async move {
                tokio::task::spawn_blocking(move || {
                    resolve_key_ref(&id, client, credentials.as_ref())
                })
                .await
                .map_err(|_| "Credential lookup was interrupted.".to_owned())?
            })
            .await
            .map_err(provider_error)?;
        let (events_tx, events_rx) = kw_meeting_core::live::channel();
        let built = attempt
            .before_grant(15, "preparing the transcription provider", async {
                match &self.seams.provider {
                    Some(seam) => seam.build(client, events_tx).await,
                    None => self.provider(client, events_tx).await,
                }
            })
            .await
            .map_err(provider_error)?;
        let ProviderBuild {
            mut provider,
            stream_lease,
            server_use,
            model_loan,
        } = built;
        let caps = provider.capabilities();
        // The provider's own first declared rate, and the pump converts to it.
        // This used to be hardcoded to 16 kHz, which meant OpenAI Realtime -- 24
        // kHz only -- could never have connected at all: `connect` would have
        // refused every time, correctly, and the client would have looked broken.
        let session_rate = *caps.sample_rates.first().ok_or_else(|| {
            format!(
                "{} declares no sample rate, so nothing can be sent to it",
                caps.name
            )
        })?;

        let language: String =
            kw_storage::settings::get_or(self.db.pool(), LANGUAGE_KEY, String::new())
                .await
                .unwrap_or_default();
        let keyterms = kw_storage::dictionary::words(self.db.pool())
            .await
            .map_err(|err| format!("Could not read vocabulary: {err}"))?;

        // Refuses here, before anything is opened, when the provider cannot
        // detect a language and none is set -- see `resolve_provider_config`'s
        // doc comment. A guessed language would be a worse transcript that
        // looks like a working one, so this never picks one on its own.
        let config = resolve_provider_config(
            provider_id,
            caps,
            key_ref,
            session_rate,
            &language,
            &keyterms,
        )
        .map_err(provider_error)?;
        let initial_language = config.language.clone();
        let language_model = if client == Client::LocalWindow {
            self.local.model.read().ok().and_then(|model| model.clone())
        } else {
            None
        };
        if let Err(err) = attempt
            .before_grant(15, "connecting to live transcription", async {
                provider
                    .connect(config)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
        {
            cancel_provider(provider.as_mut()).await;
            return Err(provider_error(err));
        }
        let (path, started_at) = recording_start(
            &self.recording_root(),
            chrono::Utc::now(),
            uuid::Uuid::new_v4(),
        );
        let session = calendar_link::session_id(&path).ok_or("Invalid meeting filename.")?;
        let prepared = async {
            let microphone = crate::dictation::load_device(&self.db).await;
            self.shell.window(WindowChange::Show(crate::meeting_window::Mode::Panel));
            self.shell.window(WindowChange::Activatable(true));
            attempt.before_grant(5, "showing the recording indicator",self.shell.indicate(&session,true)).await?;
            let permit = attempt.control.permit().clone();
            let resumable = client == Client::LocalWindow;
            let mut pending = match &self.seams.recorder {
                Some(seam) => seam.open(path.clone(),system_audio,microphone,permit,resumable),
                None => spawn_recorder(path.clone(),system_audio,microphone,permit,resumable),
            }?;
            attempt.ended = Some(Arc::clone(&pending.ended));
            attempt.before_grant(10,"preparing the recording devices",async {
                (&mut pending.prepared).await.map_err(|_|"The recorder stopped during preparation.".to_owned())?
            }).await?;
            let plan_path = path.clone();
            let mut prepared_plan = plan.clone();
            let mut prepared_notice = notice;
            let metadata_permit = attempt.control.permit().clone();
            let metadata = tokio::task::spawn_blocking(move || {
                draft::remove_sidecar(&plan_path);
                calendar_link::persist_start(&plan_path,&mut prepared_plan,&mut prepared_notice);
                draft::mark_unfinished(&plan_path);
                // This blocking operation may finish after a timeout. It owns
                // only the private path and can never reopen the next draft.
                if metadata_permit.cancelled() {
                    let _ = kw_notes_core::recordings::companions::remove_for(&plan_path);
                    return Err(CANCELLED.to_owned());
                }
                if !draft::is_unfinished(&plan_path) || !draft::plan_path(&plan_path).is_file() {
                    return Err("Could not save recovery information. Check disk space before recording.".to_owned());
                }
                Ok((prepared_plan,prepared_notice))
            });
            (plan, notice) = attempt.before_grant(2,"writing recording metadata",async {
                metadata.await.map_err(|_| "Recording setup was interrupted.".to_owned())?
            }).await?;
            attempt.before_grant(5,"confirming the recording indicator",self.shell.indicate(&session,false)).await?;
            self.notes.open_fresh(&path);
            attempt.grant(&pending.activate)?;
            self.watch_indicator(attempt, session.clone());
            tokio::select! {
                biased;
                () = attempt.control.stopped() => Err(CANCELLED.into()),
                result = tokio::time::timeout(Duration::from_secs(3),pending.playing()) =>
                    result.map_err(|_| "Timed out while starting the recording devices. Check Meetings for retained audio.".to_owned())?,
            }
        }.await;

        let Recorder {
            audio,
            commands,
            sources,
            ended: recorder_end,
            levels,
            released,
            lost,
            file,
        } = match prepared {
            Ok(recorder) => recorder,
            Err(error) => {
                let error = if matches!(error.as_str(), REVOKED | CANCELLED | NO_ROOM)
                    || attempt.control.permit().cancelled()
                {
                    error
                } else {
                    self.seams.incidents.annotate(Issue::Devices, &error)
                };
                attempt.control.stop();
                self.notes.take();
                cancel_provider(provider.as_mut()).await;
                return Err(error);
            }
        };

        // Grant and wait happen without either lock. Revalidate under both
        // before publication so a late reply cannot replace a new session.
        let mut lifecycle = self.lifecycle.lock().await;
        if !attempt.control.permit().accepting()
            || lifecycle.exiting()
            || !lifecycle.started(attempt.generation)
        {
            drop(lifecycle);
            attempt.control.stop();
            drop(commands);
            self.notes.take();
            cancel_provider(provider.as_mut()).await;
            return Err(CANCELLED.to_owned());
        }
        let mut held = self.live.lock().await;
        self.shell.meters(levels);

        // The pump announces its own ending, which is the whole of KNEG-95's
        // fix: until now the failure was detected at second zero and reported
        // whenever the user happened to press Stop. What it must not announce
        // is the ending Stop asked for -- and since a provider that faults on
        // the final frame ends the pump *during* `finish_recording`, which can
        // run for minutes, that is the common case rather than a rare race.
        // `announce_transcript_ended` decides it under the `live` lock.
        let languages = language::Languages::new(
            client,
            language_model,
            initial_language,
            &audio,
            &path,
            Arc::clone(&self.shell),
        );
        let language_updates = languages.updates();
        let transcript_failure = Arc::new(OnceLock::new());
        let (cancel_pump, cancellation) = oneshot::channel();
        let pump = tokio::spawn({
            let shell = Arc::clone(&self.shell);
            let live = Arc::clone(&self.live);
            let sending = Arc::clone(&processing);
            let mine = Arc::clone(&transcript_failure);
            let ended = Arc::clone(&recorder_end);
            async move {
                let result = pump(
                    provider,
                    session_rate,
                    audio,
                    events_rx,
                    Arc::clone(&shell),
                    cancellation,
                    language_updates,
                )
                .await;
                // No more live windows go to the server: a model change may
                // go ahead, whether this ended at Stop or on its own.
                drop(sending);
                drop(server_use);
                // On normal completion the audio channel has closed and the
                // recorder guard has run. Explicit cancellation can end sooner;
                // that path already took Live, so no failure is announced.
                let reason = live_transcript_ended(
                    result
                        .as_ref()
                        .map(|_| ())
                        .map_err(|failure| &failure.error),
                    ended.get().copied(),
                );
                let interruption = match result.as_ref().err().map(|failure| &failure.error) {
                    Some(MeetingError::LiveAudio(kind)) => Some(*kind),
                    _ => None,
                };
                announce_transcript_ended(
                    &live,
                    shell.as_ref(),
                    &mine,
                    TranscriptFailure {
                        reason,
                        interruption,
                    },
                )
                .await;
                result
            }
        });

        // Every window reads the status again when a capture stops (KNEG-708),
        // and when saving the audio stops or resumes (KNEG-736). Ends with the
        // recorder thread, which holds the other halves.
        tokio::spawn({
            let shell = Arc::clone(&self.shell);
            let mut lost = lost.clone();
            let mut file = file.clone();
            async move {
                // Bringing the window back can take the keyboard, so a disk that
                // hovers at full does it once in five minutes at most.
                let mut restored: Option<std::time::Instant> = None;
                loop {
                    let (changed, saving) = tokio::select! {
                        changed = lost.changed() => (changed, false),
                        changed = file.changed() => (changed, true),
                    };
                    if changed.is_err() {
                        return;
                    }
                    // Minimised, the window can't say that audio is being lost.
                    if saving
                        && file.borrow().failing.is_some()
                        && restored.is_none_or(|at| at.elapsed() > Duration::from_secs(300))
                    {
                        restored = Some(std::time::Instant::now());
                        shell.window(WindowChange::Restore);
                    }
                    shell.plan_changed();
                }
            }
        });

        *held = Some(Live {
            languages,
            lost,
            file,
            _processing: processing,
            provider_id: provider_id.to_owned(),
            commands,
            pump,
            cancel_pump,
            recorder_end,
            released,
            control: attempt.control.clone(),
            recording_path: path,
            sources: sources.clone(),
            started: std::time::Instant::now(),
            plan,
            calendar_notice: notice,
            calendar_choices: choices,
            started_at,
            stream_lease,
            model_loan,
            transcript_failure,
        });

        drop(held);
        self.watch.lock().await.watcher.recording_started();
        self.emit_state(MeetingState::Recording);
        drop(lifecycle);
        Ok(sources)
    }

    fn watch_indicator(self: &Arc<Self>, attempt: &Attempt, session: String) {
        let owner = Arc::downgrade(self);
        let control = attempt.control.clone();
        let generation = attempt.generation;
        let ended = attempt.ended.clone();
        tokio::spawn(async move {
            loop {
                // The wall clock: the monotonic one may stand still in sleep.
                let round = std::time::SystemTime::now();
                tokio::select! {
                    () = control.stopped() => return,
                    () = tokio::time::sleep(Duration::from_millis(750)) => {}
                }
                let Some(runtime) = owner.upgrade() else {
                    control.stop();
                    return;
                };
                // The live provider may have ended before the recorder.
                // Its exit event cannot then clear a native recording badge.
                if matches!(
                    ended.as_ref().and_then(|cell| cell.get()),
                    Some(RecorderEnd::Panicked)
                ) {
                    let lifecycle = runtime.lifecycle.lock().await;
                    if lifecycle.recording(generation) {
                        runtime.emit_state(MeetingState::Stalled);
                        return;
                    }
                }
                let pulse = async {
                    if matches!(
                        tokio::time::timeout(
                            Duration::from_millis(600),
                            runtime.shell.indicate(&session, false)
                        )
                        .await,
                        Ok(Ok(()))
                    ) {
                        return true;
                    }
                    matches!(
                        tokio::time::timeout(
                            Duration::from_millis(500),
                            runtime.shell.indicate(&session, true)
                        )
                        .await,
                        Ok(Ok(()))
                    )
                };
                let alive = tokio::select! {
                    biased;
                    () = control.stopped() => return,
                    alive = pulse => alive,
                };
                if alive && control.permit().renew(INDICATOR_LEASE) {
                    continue;
                }
                control.stop();
                if runtime.lifecycle.lock().await.recording(generation) {
                    runtime
                        .shell
                        .indicator_lost(round.elapsed().is_ok_and(|took| took > SLEPT));
                    let _ = runtime.stop_session(Some(session), None).await;
                }
                return;
            }
        });
    }
}
