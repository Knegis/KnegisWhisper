//! Re-recognition is an explicit, local job. It never uses the original
//! cloud provider or changes the default transcription language.
pub(super) mod audio;
#[cfg(test)]
mod tests;

use super::{whisper_for_note, MeetingRuntime, MeetingState};
use kw_notes_core::{
    correction::{self as jobs, Failure, RecognitionJob, ReviewPage, Source},
    recordings::{self, ownership},
};
use serde::Serialize;
use std::{fs::File, sync::Arc, time::Duration};
use tauri::State;
use ts_rs::TS;

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecognitionStatus {
    pub job: Option<RecognitionJob>,
    pub unavailable: Option<String>,
    pub delete_after: bool,
}

struct Recording {
    source: Source,
    file: File,
    lease: tokio::sync::OwnedRwLockReadGuard<()>,
}

async fn recording(runtime: &MeetingRuntime, note_id: i64) -> Result<Recording, String> {
    let pool = runtime.db.pool();
    let source = jobs::source(pool, note_id).await?;
    let path = recordings::resolve(&runtime.recording_root(), &source.key)
        .ok_or("The attached recording name is invalid.")?;
    let lease = ownership::reading(&path)?;
    // The attachment may have been replaced while waiting for the lease.
    if jobs::source(pool, note_id).await? != source {
        return Err("The recording changed. Refresh and try again.".into());
    }
    let file = audio::open(&path)
        .map_err(|_| "The attached recording is missing or cannot be read. Check Replay.")?;
    Ok(Recording {
        source,
        file,
        lease,
    })
}

#[tauri::command]
pub async fn meeting_recognition_status(
    runtime: State<'_, Arc<MeetingRuntime>>,
    note_id: i64,
) -> Result<RecognitionStatus, String> {
    let job = jobs::job(runtime.db.pool(), note_id).await?;
    let (unavailable, delete_after) = match recording(&runtime, note_id).await {
        Ok(audio) => (None, audio.source.delete_after),
        Err(reason) => (Some(reason), false),
    };
    Ok(RecognitionStatus {
        job,
        unavailable,
        delete_after,
    })
}

pub(super) fn supports(model: &str, language: &str) -> bool {
    if model.starts_with("kb-whisper-") {
        language == "sv"
    } else {
        matches!(
            language,
            "sv" | "en" | "da" | "fi" | "no" | "de" | "fr" | "es"
        )
    }
}

fn check_model(model: &str, language: &str) -> Result<(), String> {
    let registry = kw_provider_registry::registry()
        .map_err(|_| "Could not check the installed speech models.")?;
    let selected = registry
        .local_asr
        .whisper
        .iter()
        .find(|m| m.id == model)
        .ok_or("Choose a local Whisper model.")?;
    if !supports(model, language) {
        return Err("Choose a supported language. For speech outside Swedish, use a multilingual Whisper model.".into());
    }
    let cache = kw_storage::paths::model_cache_dir().map_err(|e| e.to_string())?;
    if !kw_transcription_core::models::is_installed(&cache.path, selected) {
        return Err("Install the selected model under Settings → Transcription first.".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn meeting_recognition_start(
    runtime: State<'_, Arc<MeetingRuntime>>,
    note_id: i64,
    model: String,
    language: String,
    previous: Option<String>,
) -> Result<String, String> {
    if runtime.state().await != MeetingState::Idle {
        return Err("Finish the current meeting before starting another transcription.".into());
    }
    let check_model_id = model.clone();
    let check_language = language.clone();
    tokio::task::spawn_blocking(move || check_model(&check_model_id, &check_language))
        .await
        .map_err(|_| "Could not check the installed speech models.")??;
    let recording = recording(&runtime, note_id).await?;
    let operation = jobs::begin(
        runtime.db.pool(),
        note_id,
        &recording.source,
        &language,
        &model,
        previous.as_deref(),
    )
    .await?;
    let reply = operation.clone();
    let id = operation.clone();
    let runtime = Arc::clone(runtime.inner());
    let db = runtime.db.clone();
    tokio::spawn(async move {
        // A worker panic, interrupted request or renderer navigation must not
        // leave a job permanently marked processing.
        let worker =
            tokio::spawn(
                async move { run(&runtime, note_id, &id, recording, model, &language).await },
            );
        if let Err(why) = worker.await.unwrap_or(Err(Failure::Processing)) {
            if jobs::fail(db.pool(), &operation, why).await.is_err() {
                tracing::warn!("could not save recognition failure");
            }
        }
    });
    Ok(reply)
}

async fn run(
    runtime: &MeetingRuntime,
    note_id: i64,
    operation: &str,
    recording: Recording,
    model: String,
    language: &str,
) -> Result<(), Failure> {
    let pool = runtime.db.pool();
    let Recording {
        source,
        file,
        lease: _lease,
    } = recording;
    let loan = runtime.meeting_server.loan(model);
    let _usage = runtime
        .meeting_server
        .begin_on(loan.model_id())
        .await
        .map_err(|_| Failure::Model)?;
    let port = runtime
        .local
        .port
        .read()
        .ok()
        .and_then(|p| *p)
        .ok_or(Failure::Model)?;
    let engine = whisper_for_note(
        runtime.policy.clone(),
        port,
        Some(loan.model_id().to_owned()),
        runtime
            .local
            .speech
            .finder(kw_audio_core::vad::Context::Meeting),
    );
    if jobs::source(pool, note_id)
        .await
        .map_err(|_| Failure::Changed)?
        != source
    {
        return Err(Failure::Changed);
    }
    let recognition = audio::recognize(file, &engine, language);
    tokio::pin!(recognition);
    let mut tick = tokio::time::interval(Duration::from_millis(750));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (rows, digest) = loop {
        tokio::select! {
            result=&mut recognition => break result?,
            _=tick.tick() => {
                if !jobs::running(pool,operation).await.map_err(|_|Failure::Processing)? {
                    return Ok(());
                }
            }
        }
    };
    jobs::complete(pool, operation, &digest, &rows).await?;
    Ok(())
}

#[tauri::command]
pub async fn meeting_recognition_review(
    runtime: State<'_, Arc<MeetingRuntime>>,
    note_id: i64,
    operation: String,
    offset: u32,
) -> Result<ReviewPage, String> {
    Ok(jobs::review(runtime.db.pool(), note_id, &operation, offset).await?)
}

#[tauri::command]
pub async fn meeting_recognition_cancel(
    runtime: State<'_, Arc<MeetingRuntime>>,
    note_id: i64,
    operation: String,
) -> Result<(), String> {
    Ok(jobs::cancel(runtime.db.pool(), note_id, &operation).await?)
}

#[tauri::command]
pub async fn meeting_recognition_accept(
    runtime: State<'_, Arc<MeetingRuntime>>,
    note_id: i64,
    operation: String,
    confirmed: bool,
    delete_after: bool,
) -> Result<(), String> {
    let pool = runtime.db.pool();
    let expected = jobs::candidate_hash(pool, note_id, &operation).await?;
    let Recording {
        source,
        file,
        lease,
    } = recording(&runtime, note_id).await?;
    if delete_after != source.delete_after {
        return Err("The recording retention choice changed. Refresh before replacing.".into());
    }
    let (file, hash) = tokio::task::spawn_blocking(move || audio::identify(file))
        .await
        .map_err(|_| "Could not check this recording.")?
        .map_err(|_| "Could not read this recording.")?;
    if hash != expected {
        return Err(
            "The recording changed. Discard this result and transcribe the current audio.".into(),
        );
    }
    jobs::accept(pool, note_id, &operation, &source, &hash, confirmed).await?;
    drop(file);
    drop(lease);
    if source.delete_after {
        // The deletion intent was saved in the acceptance transaction. A
        // failure remains visible and retryable. Never repeat acceptance.
        if kw_notes_core::recording_state::retry(pool, note_id, &runtime.recording_root())
            .await
            .is_err()
        {
            tracing::warn!("saved transcript, could not confirm recording removal");
        }
    }
    runtime.shell.note_completed(note_id);
    Ok(())
}
