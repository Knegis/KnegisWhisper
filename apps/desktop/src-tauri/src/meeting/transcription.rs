//! Resolve a complete or partial transcript and save the result with its recording.

use super::*;

impl MeetingRuntime {
    /// Save the streaming transcript or recover from the recording, then write the note.
    ///
    /// `live_failure` carries why the streaming transcription stopped, when it
    /// did. It changes two things and nothing else: an empty result becomes
    /// `Failed` naming the provider's own words rather than `NothingTranscribed`
    /// -- which is the sentence a genuinely quiet room gets, and the confusion
    /// KNEG-79 is about -- and a note that *was* produced says in its own text
    /// that the live half failed.
    pub(super) async fn keep(
        &self,
        provider_id: &str,
        finished: Finished,
        transcript: MeetingTranscript,
        live_failure: Option<&str>,
        save: &SaveAs,
    ) -> MeetingOutcome {
        let path = finished.path.display().to_string();
        let notes = save.notes.as_str();

        if let Some(unwritten) = &finished.unwritten {
            tracing::error!(
                seconds = unwritten.seconds,
                first_error = %unwritten.first_error,
                "the meeting recording is missing audio it could not write"
            );
        }
        if finished.clipped > 0 {
            // Counted rather than corrected -- see `MixFeed`. A number here is
            // what would justify building a limiter.
            tracing::warn!(
                clipped = finished.clipped,
                "the mixed recording exceeded full scale and was clamped"
            );
        }

        // Speaker labels are not worked out here. The note is saved first and
        // they are added to it afterwards (`crate::speaker_labels`): the
        // analysis takes minutes, and a note that does not exist yet is lost
        // with whatever ends the application during them.
        let speakers_wanted = crate::diarization::is_enabled(&self.db).await;
        let has_audio = finished.mic_delivered == Delivered::Audio
            || finished.system_delivered == Delivered::Audio;
        let lease = match kw_notes_core::recordings::ownership::reading(&finished.path) {
            Ok(lease) => lease,
            Err(error) => {
                return MeetingOutcome::Failed {
                    message: error.into(),
                }
            }
        };
        let provisional = if notes::live_is_whole(provider_id, &transcript, live_failure, has_audio)
        {
            None
        } else {
            save_provisional(&self.db, save, &finished, &transcript, provider_id).await
        };
        let mut partial_note = None;
        let mut saved =
            select_transcript(provider_id, &transcript, live_failure, has_audio, async {
                if save.languages.len() > 1 {
                    if finished.unwritten.is_some() {
                        return Err(
                            "Language timing cannot be verified after a recording write error."
                                .into(),
                        );
                    }
                    let model = save
                        .whole_pass_model
                        .as_deref()
                        .ok_or("The live speech model is unavailable.")?;
                    let (rows, warning) = self
                        .transcribe_changes(
                            &finished.path,
                            model,
                            &save.languages,
                            notes::running_segments(&transcript),
                        )
                        .await?;
                    partial_note = warning;
                    return Ok((rows, None));
                }
                match self
                    .transcribe_whole(
                        &finished.path,
                        save.whole_pass_model.as_deref(),
                        &save.languages,
                    )
                    .await?
                {
                    Some(pass) => Ok(unlabelled(&pass, speakers_wanted)),
                    None => Ok((Vec::new(), None)),
                }
            })
            .await;
        // The route of the text being saved, not of the live view (KNEG-368).
        if partial_note.is_some() {
            saved.from_partials = true;
            saved.partial_note = partial_note;
        }
        let made_by = transcribed_by(provider_id, &saved);
        drop(lease);
        let label_speakers = speakers_wanted && can_label(&saved);
        let from_partials = saved.from_partials;

        if saved.segments.is_empty() && notes.trim().is_empty() {
            if let Some(provisional) = &provisional {
                if let Err(error) =
                    kw_notes_core::provisional::discard(self.db.pool(), provisional.note_id).await
                {
                    tracing::warn!(%error, "could not discard the empty provisional meeting note");
                }
            }

            // The distinction this whole change exists for. An empty result used
            // to become `NothingTranscribed` whatever caused it, and that is
            // what a quiet room produces -- so a provider that rejected the
            // session and a room with nobody talking arrived on screen as the
            // same sentence. A provider that said something was wrong now says
            // it here instead.
            //
            // The recording keeps no note, so it is offered under Interrupted:
            // the plan stays beside it to name, file and keep or delete a
            // note recovered from it.
            draft::remove_sidecar(&finished.path);
            return match live_failure {
                Some(reason) => MeetingOutcome::Failed {
                    message: failed_message(&path, reason),
                },
                None => MeetingOutcome::NothingTranscribed {
                    recording_path: path,
                    mic: finished.mic_delivered,
                    system: finished.system_delivered,
                    reconnects: transcript.reconnects,
                },
            };
        }

        let Some((note, removal)) = compose_stopped(
            save,
            &finished,
            &saved,
            transcript.gaps,
            live_failure,
            made_by.as_ref(),
        ) else {
            return MeetingOutcome::Failed {
                message: "The meeting note had no content".into(),
            };
        };
        self.progress_stage(FinalisationStage::SavingNote).await;
        let completed = if let Some(provisional) = &provisional {
            match complete_stopped(&self.db, provisional, &note, &finished, removal, label_speakers).await {
                Ok(Some(stopped)) => {
                    self.shell.note_completed(stopped.note_id);
                    Some(stopped)
                }
                Ok(None) => return MeetingOutcome::Failed { message: "The recording changed during processing. Refresh Meetings before retrying.".into() },
                Err(err) => return MeetingOutcome::Failed {
                    message: format!("The recording is at {path} but the whole transcript could not be saved to its note: {err}. The note keeps what was saved when the meeting stopped; press Recover on this recording under Meetings to try again."),
                },
            }
        } else {
            None
        };
        let stopped = match completed {
            Some(stopped) => Ok(stopped),
            None => {
                save_stopped_labelling(
                    &self.db,
                    note,
                    &save.plan,
                    &finished.path,
                    finished.duration_seconds,
                    removal,
                    label_speakers,
                )
                .await
            }
        };
        match stopped {
            Ok(stopped) => MeetingOutcome::Saved {
                note_id: stopped.note_id,
                speaker_labels_pending: stopped.speaker_labels_pending,
                duration_seconds: finished.duration_seconds,
                recording_path: path,
                recording_attached: stopped.recording_attached,
                recovery_completes_note: stopped.recovery_completes_note,
                gaps: if from_partials { transcript.gaps } else { 0 },
                reconnects: transcript.reconnects,
                transcript_is_partials: from_partials && !saved.segments.is_empty(),
                language_notice: save.language_notice.clone(),
                folder_missing: stopped.folder_missing,
                recording_removal: stopped.recording_removal,
                recording_removal_error: stopped.recording_removal_error,
                unwritten_seconds: finished.unwritten.as_ref().map_or(0.0, |lost| lost.seconds),
            },
            Err(err) => {
                tracing::error!(error = %err, provider = provider_id, "could not save the meeting note");
                MeetingOutcome::Failed {
                    message: format!(
                        "The recording is at {path} but the note could not be saved: {err}{}",
                        if notes.trim().is_empty() {
                            String::new()
                        } else {
                            " Check Meetings for recovery or copy the unsaved draft before quitting.".into()
                        }
                    ),
                }
            }
        }
    }

    /// Transcribe the finished recording in one request, on `chosen_model` when
    /// one was chosen for this meeting.
    pub(super) async fn transcribe_changes(
        &self,
        path: &std::path::Path,
        model: &str,
        changes: &[kw_meeting_core::language::Change],
        live: Vec<kw_notes_core::Segment>,
    ) -> Result<(Vec<kw_notes_core::Segment>, Option<String>), String> {
        self.progress_stage(FinalisationStage::TranscribingRecording)
            .await;
        if let Some(seam) = &self.seams.whole_pass {
            return Ok((
                seam.transcribe(path, Some(model), changes)
                    .await?
                    .map(|pass| unlabelled(&pass, false).0)
                    .unwrap_or_default(),
                None,
            ));
        }
        let _usage = self.meeting_server.begin_on(model).await?;
        let port = self
            .local
            .port
            .read()
            .ok()
            .and_then(|port| *port)
            .ok_or("The local speech model stopped.")?;
        let engine = whisper_for_note(
            self.policy.clone(),
            port,
            Some(model.to_owned()),
            self.local
                .speech
                .finder(kw_audio_core::vad::Context::Meeting),
        );
        let file =
            correction::audio::open(path).map_err(|_| "Could not open the saved recording.")?;
        correction::audio::recognize_plan(file, &engine, changes, live)
            .await
            .map(|result| (result.segments, result.incomplete))
            .map_err(|err| format!("Could not verify every language interval ({err:?})."))
    }

    pub(super) async fn transcribe_whole(
        &self,
        path: &std::path::Path,
        chosen_model: Option<&str>,
        changes: &[kw_meeting_core::language::Change],
    ) -> Result<Option<WholePass>, String> {
        self.progress_stage(FinalisationStage::TranscribingRecording)
            .await;
        if let Some(seam) = &self.seams.whole_pass {
            return seam.transcribe(path, chosen_model, changes).await;
        }
        use kw_transcription_core::local::Inference;

        // This pass's use of the whisper server, held until its one request is
        // answered, so a model change can't stop the server under it
        // (KNEG-414). Taken before the port is read, so a change that is
        // running is waited for. Not when a Parakeet model is selected: that
        // wins below and uses no server, and holding one would refuse a change
        // for nothing. A chosen model is loaded again if somebody changed the
        // model in the moment since the live windows ended, and a refusal then
        // keeps the partials, as any failure of this pass does.
        let whisper_answers =
            chosen_model.is_some() || crate::local_asr::resolve(&self.sherpa).is_none();
        let _using = match chosen_model {
            Some(model) => Some(self.meeting_server.begin_on(model).await?),
            None if whisper_answers => Some(
                self.local
                    .users
                    .begin(crate::local_model::ServerUser::Meeting)
                    .await,
            ),
            None => None,
        };

        // The same engine dictation would use, through the same function, and
        // that is the whole of the 2026-09-01 fix. This used to build a
        // `WhisperServer` directly and fail with "the local model server is not
        // running" whenever a sherpa model was selected -- which is the
        // documented one-local-engine state, so the whole-recording pass was
        // failing for anybody who had chosen Parakeet, and every meeting note
        // silently became the live partials. Found by a person reading a saved
        // note, not by a test.
        let whisper = if whisper_answers {
            let recorded = *self
                .local
                .port
                .read()
                .map_err(|_| "the local model server's state could not be read".to_owned())?;
            // Captions from a cloud service need no local server, so often none
            // is running when the meeting ends, and none is after a restart
            // when Recover asks. This only looked for one until KNEG-722.
            let port = crate::local_model::ensure_whisper(
                &self.policy,
                recorded,
                self.local_revive.as_ref(),
            )
            .await
            .map_err(|err| format!("the local model server could not be started: {err}"))?;
            let model = self
                .local
                .model
                .read()
                .map_err(|_| "the local model could not be read".to_owned())?
                .clone();
            Some(whisper_for_note(
                self.policy.clone(),
                port,
                model,
                self.local
                    .speech
                    .finder(kw_audio_core::vad::Context::Meeting),
            ))
        } else {
            None
        };

        let engine =
            whole_pass_engine(chosen_model.is_some(), &self.sherpa, whisper)?.ok_or_else(|| {
                "no local engine is available: start a model under Settings > Transcription > Local"
                    .to_owned()
            })?;

        let wav = tokio::fs::read(path)
            .await
            .map_err(|e| format!("could not read the recording: {e}"))?;

        let language = changes
            .first()
            .map(|change| change.language.as_str())
            .filter(|code| !code.is_empty());
        match engine.transcribe(wav, language, None).await? {
            // Timings are kept when the engine produced them and the note is
            // no worse without them. Until 2026-09-01 both arms collapsed to
            // one string, with a comment saying this pass "is not asked for
            // timings" -- true then, and the reason speaker labels had nothing
            // to attach to. Until 2026-09-26 it was still not asked for them
            // on whisper: the server was built bare, so the request said
            // `json` and `Text` came back every time (KNEG-326; see
            // `whisper_for_note`). `Text` remains a possible answer from an
            // engine that reports no timings, so an empty `timings` stays an
            // ordinary state rather than a fault, and `labelled` says so on
            // the note.
            Inference::Timed { text, segments } if !text.trim().is_empty() => Ok(Some(WholePass {
                text,
                timings: segments,
            })),
            Inference::Text(text) if !text.trim().is_empty() => Ok(Some(WholePass {
                text,
                timings: Vec::new(),
            })),
            Inference::Text(_) | Inference::Timed { .. } | Inference::Empty => Ok(None),
            Inference::Rejected { status, body } => {
                Err(format!("the local server answered {status}: {body}"))
            }
        }
    }
}
