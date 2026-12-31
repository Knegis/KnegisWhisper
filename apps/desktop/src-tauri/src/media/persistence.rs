//! Publish a transcribed import and retain its recording as one operation.

use super::*;

/// Persist only after transcription succeeds; a failed transaction owns no file.
pub(super) async fn save_import(
    db: &Db,
    transcript: kw_transcription_core::Transcript,
    source: MediaImportSource,
    original: &Path,
    converted: &Path,
    directory: &Path,
) -> Result<MediaImportResult, MediaImportError> {
    save_import_job(db, transcript, source, original, converted, directory, None).await
}

pub(super) async fn save_import_job(
    db: &Db,
    mut transcript: kw_transcription_core::Transcript,
    source: MediaImportSource,
    original: &Path,
    converted: &Path,
    directory: &Path,
    job: Option<&str>,
) -> Result<MediaImportResult, MediaImportError> {
    let mut pending =
        crate::recording_attach::prepare_copy(db, converted.to_owned(), directory.to_owned())
            .await
            .map_err(|detail| MediaImportError::Persistence { detail })?;
    let original_name = original
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let title = original
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let duration_ms = (pending.duration * 1000.0).round() as u64;
    // Both the returned cues and the stored rows must describe the full text.
    // Other transcribers can also supply a Transcript directly.
    let mismatch = transcript.timing_mismatch
        || kw_transcription_core::local::timings_disagree(&transcript.text, &transcript.segments);
    if mismatch {
        transcript.segments.clear();
    }
    let segments: Vec<ImportedSegment> = transcript.segments.iter().map(Into::into).collect();
    let saved_segments: Vec<StoredImportSegment> = if transcript.segments.is_empty() {
        vec![StoredImportSegment {
            text: transcript.text.clone(),
            timestamp: 0.0,
            end_timestamp: pending.duration,
            words: Vec::new(),
        }]
    } else {
        transcript.segments.iter().map(Into::into).collect()
    };
    let note = kw_notes_core::notes::NewNote {
        title,
        content: String::new(),
        note_type: Some("import".to_owned()),
        recording_details: mismatch.then(|| crate::transcript_words::TIMING_MISMATCH.to_owned()),
        transcript: Some(serde_json::to_string(&saved_segments).map_err(|e| {
            MediaImportError::Persistence {
                detail: e.to_string(),
            }
        })?),
        audio_duration_seconds: Some(pending.duration),
        // From the route the transcript came back from (KNEG-368).
        transcribed_by: crate::transcribed_by::route(&transcript.provider)
            .as_ref()
            .and_then(kw_notes_core::TranscribedBy::to_json),
        ..Default::default()
    };
    let retained_bytes = std::fs::metadata(&pending.path)
        .map_err(|e| MediaImportError::io(&pending.path, e))?
        .len();
    // Even cancellation during the commit must leave a published WAV intact.
    // Startup can remove an abandoned copy using its reservation.
    pending.committed = true;
    let saved = kw_notes_core::notes::create_with_recording_job(
        db.pool(),
        &note,
        &pending.key,
        pending.duration,
        &original_name,
        job,
    )
    .await;
    let (note_id, recording) = match saved {
        Ok(saved) => saved,
        Err(_) => {
            // A committed insert consumes its reservation. Even on a lost
            // reply keep the WAV until SQLite confirms the result.
            let row =
                kw_notes_core::recordings::ownership::attached_note(db.pool(), &pending.key).await;
            pending.committed = !matches!(row, Ok(None));
            let Some(note_id) = row.ok().flatten() else {
                return Err(MediaImportError::Persistence {
                    detail:
                        "Could not confirm the imported note. Check Activity before trying again."
                            .into(),
                });
            };
            let recording = kw_notes_core::recordings::get(db.pool(), note_id)
                .await
                .ok()
                .flatten()
                .filter(|recording| recording.storage_key == pending.key)
                .ok_or_else(|| MediaImportError::Persistence {
                    detail: "The imported recording changed. Check the saved note.".into(),
                })?;
            (note_id, recording)
        }
    };
    Ok(MediaImportResult {
        note_id,
        recording,
        retained_bytes,
        text: transcript.text,
        provider: transcript.provider,
        model: transcript.model,
        segments,
        duration_ms,
        source,
    })
}
