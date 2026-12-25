//! A single privacy choice for speech, cleanup and summaries. All routes
//! (including imports and the automation API) share the same execution gate.

use crate::{
    dictation::{DictationRuntime, ROUTE_SETTINGS_KEY},
    meeting::PROVIDER_KEY,
    reasoning::{CleanupSettings, CleanupSlot, CLEANUP_SETTINGS_KEY},
    state::AppState,
    summaries::SUMMARY_SETTINGS_KEY,
};
use kw_app_core::dictation::SessionState;
use kw_network_policy::{NetworkPolicy, ProcessingChange, ProcessingPolicy};
use kw_notes_core::summary::{self, SummarySettings};
use kw_storage::{settings, Db};
use kw_transcription_core::RouteSettings;
use std::sync::Arc;
use tauri::State;

mod report;
pub use report::*;

pub const LOCAL_ONLY_KEY: &str = "processing.localOnly";

pub async fn restore(db: &Db, policy: &NetworkPolicy) -> anyhow::Result<()> {
    let local_only = match settings::get_strict(db.pool(), LOCAL_ONLY_KEY).await {
        Ok(value) => value.unwrap_or(false),
        Err(_) => {
            tracing::warn!("Could not verify local-only setting. Blocking remote processing.");
            true
        }
    };
    policy.processing().change()?.commit(local_only);
    Ok(())
}

pub fn meeting_on_device(id: &str) -> bool {
    kw_meeting_core::capabilities(id).is_some_and(|caps| !caps.audio_leaves_device)
}

pub fn edit(
    policy: &ProcessingPolicy,
    runtime: &DictationRuntime,
) -> Result<kw_network_policy::DestinationChange, String> {
    let change = policy.dictation_settings().map_err(|e| e.to_string())?;
    check_idle(runtime.state())?;
    Ok(change)
}

fn check_idle(state: SessionState) -> Result<(), String> {
    if state == SessionState::Idle {
        Ok(())
    } else {
        Err("Finish dictation before changing the processing destination.".into())
    }
}

#[tauri::command]
pub async fn processing_set_local_only(
    state: State<'_, AppState>,
    runtime: State<'_, Arc<DictationRuntime>>,
    local_only: bool,
) -> Result<(), String> {
    // Let persistence and publication finish together even if the view unmounts.
    let state = state.inner().clone();
    let runtime = Arc::clone(&runtime);
    tokio::spawn(async move {
        let change = state.policy().processing().change().map_err(|_| {
            "Local only is unchanged. Stop recording or wait for imports, summaries and other processing to finish, then try again.".to_owned()
        })?;
        check_idle(runtime.state())?;
        apply(&state, runtime.cleanup_slot(), change, local_only).await
    })
    .await
    .map_err(|_| {
        "Could not confirm the privacy setting. Check Privacy before recording.".to_owned()
    })?
}

async fn apply(
    state: &AppState,
    cleanup_slot: &CleanupSlot,
    change: ProcessingChange<'_>,
    local_only: bool,
) -> Result<(), String> {
    const FAILURE: &str = "Could not save your processing choices. Check disk space and try again.";
    let mut tx = state
        .db()
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| FAILURE)?;
    let mut cleanup_route = None;
    if local_only {
        let registry =
            kw_provider_registry::registry().map_err(|_| "Provider information is unavailable.")?;
        let mut speech: RouteSettings = settings::get_strict_on(&mut *tx, ROUTE_SETTINGS_KEY)
            .await
            .map_err(|_| "Check transcription settings before switching.")?
            .unwrap_or_default();
        let meeting: Option<String> = settings::get_strict_on(&mut *tx, PROVIDER_KEY)
            .await
            .map_err(|_| "Check meeting settings before switching.")?;
        let mut cleanup: CleanupSettings = settings::get_strict_on(&mut *tx, CLEANUP_SETTINGS_KEY)
            .await
            .map_err(|_| "Check cleanup settings before switching.")?
            .unwrap_or_default();
        let mut summaries: SummarySettings =
            settings::get_strict_on(&mut *tx, SUMMARY_SETTINGS_KEY)
                .await
                .map_err(|_| "Check summary settings before switching.")?
                .unwrap_or_default();

        // Preserve languages, credentials, the configured cloud model and any
        // working loopback server. Turning the rule off never opts back in.
        if !kw_transcription_core::route::resolve(registry, &speech, &Default::default())
            .is_ok_and(|route| route.on_device())
        {
            speech.transcription_mode = Some("local".into());
            speech.use_local_whisper = true;
            settings::set_on(&mut *tx, ROUTE_SETTINGS_KEY, &speech)
                .await
                .map_err(|_| FAILURE)?;
        }
        if !meeting.as_deref().is_some_and(meeting_on_device) {
            settings::set_on(&mut *tx, PROVIDER_KEY, &"local")
                .await
                .map_err(|_| FAILURE)?;
        }
        cleanup_route = cleanup
            .resolve(registry)
            .ok()
            .flatten()
            .filter(|(route, _)| route.on_device());
        if cleanup.enabled && cleanup_route.is_none() {
            cleanup.enabled = false;
            settings::set_on(&mut *tx, CLEANUP_SETTINGS_KEY, &cleanup)
                .await
                .map_err(|_| FAILURE)?;
        }
        let summary_local =
            crate::summaries::route(&summaries).is_ok_and(|route| route.on_device());
        if !summary_local {
            summaries.enabled = false;
        }
        summary::save_local_only(&mut tx, &summaries, summary_local)
            .await
            .map_err(|_| FAILURE)?;
    }
    settings::set_on(&mut *tx, LOCAL_ONLY_KEY, &local_only)
        .await
        .map_err(|_| FAILURE)?;
    if tx.commit().await.is_err() {
        // An ambiguous commit must not weaken a user's privacy choice.
        change.commit(true);
        return Err("Could not confirm the saved setting. Remote processing is blocked. Check Privacy before recording.".into());
    }
    if local_only {
        *cleanup_slot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = cleanup_route;
    }
    change.commit(local_only);
    Ok(())
}

#[cfg(test)]
mod tests;
