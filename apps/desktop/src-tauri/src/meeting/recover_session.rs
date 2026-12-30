//! Claim an interrupted recording and turn its saved plan and audio into a note.

use super::*;

async fn provisional_captions(
    db: &Db,
    id: Option<i64>,
) -> Result<Vec<kw_notes_core::Segment>, String> {
    let Some(id) = id else { return Ok(Vec::new()) };
    let previous = kw_notes_core::notes::get(db.pool(), id)
        .await
        .map_err(|_| "Could not read the previous meeting captions. The note is unchanged.")?
        .ok_or("The previous meeting note is no longer available.")?;
    let Some(raw) = previous.transcript.filter(|text| !text.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    if raw.len() > kw_notes_core::transcript_page::MAX_RAW_BYTES {
        return Err(
            "The previous captions are too large to check safely. The note is unchanged.".into(),
        );
    }
    serde_json::from_str(&raw)
        .map_err(|_| "Could not verify the previous captions. The note is unchanged.".into())
}

impl MeetingRuntime {
    /// List only files with no saved recording relation, while idle.
    pub async fn recoverable_recordings(
        &self,
    ) -> Result<Vec<recovery::RecoverableRecording>, String> {
        let Some(ticket) = self.lifecycle.lock().await.poll_ticket() else {
            return Ok(Vec::new());
        };
        let rows = recovery::refresh(&self.db, &self.recording_root()).await;
        if self.lifecycle.lock().await.still_may_poll(ticket) {
            rows.map_err(|error| {
                self.seams
                    .incidents
                    .annotate(crate::diagnostics::Issue::RecoveryList, &error)
            })
        } else {
            Ok(Vec::new())
        }
    }

    /// Recover one interrupted recording using the normal whole-file engine.
    pub async fn recover_recording(&self, storage_key: &str) -> Result<MeetingOutcome, String> {
        let generation = self
            .lifecycle
            .lock()
            .await
            .begin_recovery()
            .map_err(str::to_owned)?;
        self.begin_progress(generation, FinalisationKind::Recovery)
            .await;
        self.emit_state(MeetingState::Finishing);
        let result = self
            .recover_recording_inner(storage_key)
            .await
            .map_err(|error| {
                self.seams
                    .incidents
                    .annotate(crate::diagnostics::Issue::Recovery, &error)
            });
        self.end_progress(generation).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
        }
        result
    }

    async fn recover_recording_inner(&self, storage_key: &str) -> Result<MeetingOutcome, String> {
        let directory = self.recording_root();
        let path = kw_notes_core::recordings::resolve(&directory, storage_key)
            .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
            .ok_or("Invalid meeting recording name")?;
        let lease = kw_notes_core::recordings::ownership::exclusive(&path)?;
        let selected = recovery::scan(&self.db, &directory)
            .await?
            .into_iter()
            .find(|candidate| candidate.storage_key == storage_key)
            .ok_or("This recording is no longer available for recovery")?;
        let provisional_note_id = selected.note_id;
        let sidecar = draft::sidecar_path(&path);
        let notes = match std::fs::symlink_metadata(&sidecar) {
            Ok(metadata) if metadata.is_file() => {
                std::fs::read_to_string(&sidecar).map_err(|error| {
                    format!(
                        "Could not read typed notes at {}: {error}",
                        sidecar.display()
                    )
                })?
            }
            Ok(_) => {
                return Err(format!(
                    "Typed notes at {} are not a regular file",
                    sidecar.display()
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(format!(
                    "Could not inspect typed notes at {}: {error}",
                    sidecar.display()
                ))
            }
        };
        let duration = kw_audio_core::wav::recover_interrupted(&path).map_err(|error| {
            format!(
                "Could not recover the recording at {}: {error}. Typed notes, if any, remain at {}",
                path.display(),
                sidecar.display()
            )
        })?;
        // Automatic, whatever was chosen since: the meeting it came from may
        // not have been on the `local` provider at all.
        // Speaker labels are added once the note is saved, as for Stop.
        let speakers_wanted = crate::diarization::is_enabled(&self.db).await;
        let loaded = language::checkpoint::load(&path);
        let saved = loaded.as_ref().ok().and_then(Option::as_ref);
        let timeline = saved.map_or(&[][..], |plan| plan.changes.as_slice());
        let mut language_notice =
            language::unconfirmed(saved.and_then(|plan| plan.requested.as_deref()));
        if loaded.is_err() {
            language_notice=Some("The saved language changes were unreadable. Recovery used automatic language detection. Check the transcript.".into());
        }
        let mut partial_note = None;
        let (segments, pass_notice, transcription_error) =
            if let Some(plan) = saved.filter(|_| timeline.len() > 1) {
                let captions = provisional_captions(&self.db, provisional_note_id).await?;
                let _loan = self
                    .seams
                    .whole_pass
                    .is_none()
                    .then(|| self.meeting_server.loan(plan.model.clone()));
                match self
                    .transcribe_changes(&path, &plan.model, timeline, captions)
                    .await
                {
                    Ok(intervals) => {
                        partial_note = intervals.partial_note;
                        (intervals.segments, intervals.notice, None)
                    }
                    Err(message) => (Vec::new(), None, Some(message)),
                }
            } else {
                match self.transcribe_whole(&path, None, timeline).await {
                    Ok(Some(pass)) => {
                        let (segments, notice) = unlabelled(&pass, speakers_wanted);
                        (segments, notice, None)
                    }
                    Ok(None) => (Vec::new(), None, None),
                    Err(error) => (Vec::new(), None, Some(error)),
                }
            };
        claimed_recovery_failure(
            &path,
            provisional_note_id,
            &segments,
            transcription_error.as_deref(),
        )?;
        let recovery = if partial_note.is_some() || loaded.is_err() || language_notice.is_some() {
            RecoveredAudio::Incomplete
        } else if matches!(pass_notice, Some(notes::PassNotice::TimingMismatch)) {
            RecoveredAudio::TimingMismatch
        } else if speakers_wanted && pass_notice.is_none() && !segments.is_empty() {
            RecoveredAudio::LabelSpeakers
        } else {
            RecoveredAudio::Complete
        };
        if segments.is_empty() && notes.trim().is_empty() {
            return Err(format!(
                "No note was saved from {}: {}. The recording remains available for another attempt.",
                path.display(),
                transcription_error.unwrap_or_else(|| "no speech was transcribed and there were no typed notes".into())
            ));
        }
        let mut details = if provisional_note_id.is_some() {
            "Recovered after saving this meeting was interrupted. The transcript is from the whole recording, transcribed afterwards."
        } else {
            "Recovered after an interrupted meeting. The recording may end abruptly, and the original capture-source details are unavailable."
        }.to_owned();
        if let Some(note) = partial_note {
            details = format!("Recovered after an interruption. {note}");
        }
        if matches!(loaded, Ok(None))
            && draft::read_plan(&path)
                .is_some_and(|plan| plan.live_provider_id.as_deref() == Some("local"))
        {
            details.push_str(" No saved language changes were available. Recovery used automatic language detection.");
        }
        let languages = language::describe(timeline, duration);
        if !languages.is_empty() {
            details.push_str(&format!(" {languages}."));
        }
        if let Some(notice) = &language_notice {
            details.push_str(&format!(" {notice}"));
        }
        if let Some(error) = transcription_error {
            details.push_str(&format!(
                " The whole-recording transcription failed: {error}. Typed notes were preserved."
            ));
        } else if segments.is_empty() {
            details.push_str(" Nothing was transcribed; this note contains the typed notes.");
        }
        if let Some(notice) = pass_notice {
            details.push_str(&format!(" {}", notice.message()));
        }
        self.progress_stage(FinalisationStage::SavingNote).await;
        drop(lease);
        let mut outcome = save_recovered_labelling(
            &self.db,
            &path,
            storage_key,
            &notes,
            &segments,
            &details,
            duration,
            recovery,
            provisional_note_id,
        )
        .await?;
        if let MeetingOutcome::Saved {
            language_notice: notice,
            ..
        } = &mut outcome
        {
            *notice = language_notice;
        }
        if let MeetingOutcome::Saved { note_id, .. } = &outcome {
            if Some(*note_id) == provisional_note_id {
                self.shell.note_completed(*note_id);
            }
        }
        Ok(outcome)
    }
}
