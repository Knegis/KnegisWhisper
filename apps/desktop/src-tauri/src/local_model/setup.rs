//! First-use information and the single durable choice made by the guide.
//! Asset sizes come from the same host-specific catalog as the installer.
use super::{LocalTranscription, LOCAL_MODEL_KEY, SIDECAR};
use crate::dictation::ROUTE_SETTINGS_KEY;
use kw_storage::{settings, Db};
use std::sync::Arc;
use tauri::State;

#[derive(Debug, Clone, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct SpeechSetupOptions {
    cpu_threads: u32,
    runtime_bytes: Option<u64>,
    remembered: Option<String>,
}

#[tauri::command]
pub async fn speech_setup_options(
    state: State<'_, crate::state::AppState>,
    local: State<'_, Arc<LocalTranscription>>,
) -> Result<SpeechSetupOptions, String> {
    Ok(SpeechSetupOptions {
        cpu_threads: kw_sidecar::cpu::inference_threads(),
        runtime_bytes: local
            .catalog
            .resolve(SIDECAR)
            .ok()
            .map(|(_, asset)| asset.size_bytes),
        remembered: settings::get_strict(state.db().pool(), LOCAL_MODEL_KEY)
            .await
            .map_err(|e| e.to_string())?,
    })
}

/// A cached asset can disappear while the consent screen is open. Do not
/// silently replace a free activation with a download, or enlarge a download.
pub(super) fn check_consent(
    approved: Option<u64>,
    engine: u64,
    model: Option<u64>,
) -> Result<(), String> {
    if let Some(approved) = approved {
        let needed = model.and_then(|size| size.checked_add(engine));
        if needed.is_none_or(|bytes| bytes > approved) {
            return Err("The download size changed. Review the updated size and try again.".into());
        }
    }
    Ok(())
}

pub(super) async fn remember(
    db: &Db,
    model: &str,
    languages: Option<&[String]>,
) -> Result<(), String> {
    let mut tx = db.pool().begin().await.map_err(|e| e.to_string())?;
    settings::set_on(&mut *tx, LOCAL_MODEL_KEY, &model)
        .await
        .map_err(|e| e.to_string())?;
    settings::set_on(&mut *tx, crate::local_asr::SHERPA_MODEL_KEY, &"")
        .await
        .map_err(|e| e.to_string())?;
    if let Some(languages) = languages {
        let mut route = settings::get_strict_on::<kw_transcription_core::RouteSettings, _>(
            &mut *tx,
            ROUTE_SETTINGS_KEY,
        )
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
        route.use_local_whisper = true;
        route.transcription_mode = Some("local".into());
        route.local_language = None;
        languages.clone_into(&mut route.local_languages);
        settings::set_on(&mut *tx, ROUTE_SETTINGS_KEY, &route)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::local_model::{model_to_resume, Resume};
    #[test]
    fn download_cannot_grow_after_consent() {
        assert!(check_consent(Some(50), 0, Some(50)).is_ok());
        assert!(check_consent(Some(50), 5, Some(50)).is_err());
        assert!(check_consent(Some(60), 5, Some(50)).is_ok());
        assert!(check_consent(Some(60), 5, None).is_err());
        assert!(check_consent(Some(0), 0, Some(0)).is_ok());
        assert!(check_consent(Some(0), 1, Some(0)).is_err());
    }

    #[tokio::test]
    async fn remember_switches_engine_route_and_language_together() {
        let db = Db::open_in_memory().await.unwrap();
        settings::set(db.pool(), crate::local_asr::SHERPA_MODEL_KEY, &"other")
            .await
            .unwrap();
        let languages = vec!["sv".into()];
        remember(&db, "kb-whisper-base", Some(&languages))
            .await
            .unwrap();
        assert_eq!(
            model_to_resume(&db).await,
            Resume::Model("kb-whisper-base".into())
        );
        let route = settings::get_strict::<kw_transcription_core::RouteSettings>(
            db.pool(),
            ROUTE_SETTINGS_KEY,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(route.dictation_languages(), languages);
        assert_eq!(
            settings::get::<String>(db.pool(), crate::local_asr::SHERPA_MODEL_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("")
        );
        settings::set(db.pool(), ROUTE_SETTINGS_KEY, &"broken")
            .await
            .unwrap();
        settings::set(db.pool(), crate::local_asr::SHERPA_MODEL_KEY, &"other")
            .await
            .unwrap();
        assert!(remember(&db, "base", Some(&languages)).await.is_err());
        assert_eq!(
            settings::get::<String>(db.pool(), LOCAL_MODEL_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("kb-whisper-base")
        );
        assert_eq!(
            settings::get::<String>(db.pool(), crate::local_asr::SHERPA_MODEL_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("other")
        );
    }
}
