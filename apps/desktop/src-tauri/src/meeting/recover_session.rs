//! Claim an interrupted recording and turn its saved plan and audio into a note.

use super::*;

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
            rows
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
        let result = self.recover_recording_inner(storage_key).await;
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
        let (segments, speaker_note, transcription_error) =
            match self.transcribe_whole(&path, None, &[]).await {
                Ok(Some(pass)) => {
                    let (segments, speaker_note) = unlabelled(&pass, speakers_wanted);
                    (segments, speaker_note, None)
                }
                Ok(None) => (Vec::new(), None, None),
                Err(error) => (Vec::new(), None, Some(error)),
            };
        claimed_recovery_failure(
            &path,
            provisional_note_id,
            &segments,
            transcription_error.as_deref(),
        )?;
        let label_speakers = speakers_wanted && speaker_note.is_none() && !segments.is_empty();
        if segments.is_empty() && notes.trim().is_empty() {
            return Err(format!(
                "No note was saved from {}: {}. The recording remains available for another attempt.",
                path.display(),
                transcription_error.unwrap_or_else(|| "no speech was transcribed and there were no typed notes".into())
            ));
        }
        let mut details = if provisional_note_id.is_some() {
            "Recovered after the application closed while this meeting was being saved. The transcript is from the whole recording, transcribed afterwards."
        } else {
            "Recovered after an interrupted meeting. The recording may end abruptly, and the original capture-source details are unavailable."
        }.to_owned();
        if let Some(error) = transcription_error {
            details.push_str(&format!(
                " The whole-recording transcription failed: {error}. Typed notes were preserved."
            ));
        } else if segments.is_empty() {
            details.push_str(" Nothing was transcribed; this note contains the typed notes.");
        }
        if let Some(speaker_note) = speaker_note {
            details.push_str(&format!(" {speaker_note}"));
        }
        self.progress_stage(FinalisationStage::SavingNote).await;
        drop(lease);
        let outcome = save_recovered_labelling(
            &self.db,
            &path,
            storage_key,
            &notes,
            &segments,
            &details,
            duration,
            label_speakers,
            provisional_note_id,
        )
        .await?;
        if let MeetingOutcome::Saved { note_id, .. } = &outcome {
            if Some(*note_id) == provisional_note_id {
                self.shell.note_completed(*note_id);
            }
        }
        Ok(outcome)
    }
}
