#![allow(clippy::unwrap_used)]
use super::*;
use kw_reasoning_core::ChatRoute;
use std::sync::RwLock;

async fn switch(state: &AppState, slot: &CleanupSlot, local_only: bool) -> Result<(), String> {
    let policy = state.policy().processing();
    apply(state, slot, policy.change().unwrap(), local_only).await
}

#[tokio::test]
async fn local_only_restores_on_restart_and_never_implicitly_reactivates_cloud() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("profile.db");
    let state = AppState::in_memory()
        .await
        .unwrap()
        .with_test_db(Db::open(&path).await.unwrap());
    let pool = state.db().pool();
    let cloud = RouteSettings {
        transcription_mode: Some("providers".into()),
        cloud_transcription_provider: Some("openai".into()),
        cloud_transcription_model: Some("whisper-1".into()),
        local_languages: vec!["sv".into()],
        ..Default::default()
    };
    settings::set(pool, ROUTE_SETTINGS_KEY, &cloud)
        .await
        .unwrap();
    settings::set(pool, PROVIDER_KEY, &"openai-realtime")
        .await
        .unwrap();
    let cleanup = CleanupSettings {
        enabled: true,
        model: Some("test-model".into()),
        provider: Some("openai".into()),
        ..Default::default()
    };
    settings::set(pool, CLEANUP_SETTINGS_KEY, &cleanup)
        .await
        .unwrap();
    let slot = Arc::new(RwLock::new(
        cleanup
            .resolve(kw_provider_registry::registry().unwrap())
            .unwrap(),
    ));
    let summaries = SummarySettings {
        enabled: true,
        model: "test-model".into(),
        provider: "openai".into(),
        ..Default::default()
    };
    summary::save_settings(pool, &summaries).await.unwrap();
    let before = report::report(&state).await.unwrap();
    for step in [
        before.speech,
        before.cleanup,
        before.meeting,
        before.summary,
    ] {
        assert!(
            matches!(
                step,
                ProcessingStep::Configured {
                    on_device: false,
                    ..
                }
            ),
            "{step:?}"
        );
    }
    switch(&state, &slot, true).await.unwrap();
    let after = report::report(&state).await.unwrap();
    assert!(matches!(
        after.speech,
        ProcessingStep::Configured {
            on_device: true,
            ..
        }
    ));
    assert!(matches!(
        after.meeting,
        ProcessingStep::Configured {
            on_device: true,
            ..
        }
    ));
    assert!(slot.read().unwrap().is_none());
    assert_eq!(after.cleanup, ProcessingStep::Off);
    assert!(!after.automatic_summaries);
    assert_eq!(after.summary, ProcessingStep::Blocked);
    state.db().pool().close().await;
    let db = Db::open(&path).await.unwrap();
    let state = AppState::in_memory().await.unwrap().with_test_db(db);
    restore(state.db(), state.policy()).await.unwrap();
    assert!(state.policy().processing().local_only());
    switch(&state, &slot, false).await.unwrap();
    assert!(!state.policy().processing().local_only());
    let speech: RouteSettings = settings::get_strict(state.db().pool(), ROUTE_SETTINGS_KEY)
        .await
        .unwrap()
        .unwrap();
    assert!(speech.use_local_whisper);
    assert_eq!(speech.dictation_languages(), vec!["sv"]);
    assert_eq!(
        speech.cloud_transcription_model,
        cloud.cloud_transcription_model
    );
    assert!(!report::report(&state).await.unwrap().automatic_summaries);
}

#[tokio::test]
async fn unknown_routes_never_read_as_local_and_a_failed_switch_preserves_all_routes() {
    let state = AppState::in_memory().await.unwrap();
    let pool = state.db().pool();
    // Nothing chosen isn't unknown: nothing is sent.
    let new = report::report(&state).await.unwrap();
    assert_eq!(new.speech, ProcessingStep::NotChosen);
    settings::set(pool, ROUTE_SETTINGS_KEY, &"broken")
        .await
        .unwrap();
    settings::set(pool, CLEANUP_SETTINGS_KEY, &"broken")
        .await
        .unwrap();
    settings::set(pool, PROVIDER_KEY, &"openai-realtime")
        .await
        .unwrap();
    let status = report::report(&state).await.unwrap();
    assert_eq!(status.speech, ProcessingStep::Unknown);
    assert_eq!(status.cleanup, ProcessingStep::Unknown);
    assert!(switch(&state, &Default::default(), true).await.is_err());
    assert!(!state.policy().processing().local_only());
    assert_eq!(
        settings::get_strict::<String>(pool, PROVIDER_KEY)
            .await
            .unwrap()
            .as_deref(),
        Some("openai-realtime")
    );
    settings::set(pool, LOCAL_ONLY_KEY, &"broken")
        .await
        .unwrap();
    restore(state.db(), state.policy()).await.unwrap();
    assert!(state.policy().processing().local_only());
    assert_eq!(
        report::report(&state).await.unwrap().meeting,
        ProcessingStep::Blocked
    );
}

#[tokio::test]
async fn a_local_cleanup_and_local_summaries_stay_enabled() {
    let state = AppState::in_memory().await.unwrap();
    let pool = state.db().pool();
    let cleanup = CleanupSettings {
        enabled: true,
        provider: Some("local".into()),
        model: Some("test".into()),
        ..Default::default()
    };
    settings::set(pool, CLEANUP_SETTINGS_KEY, &cleanup)
        .await
        .unwrap();
    let summaries = SummarySettings {
        enabled: true,
        model: "test".into(),
        provider: "local".into(),
        ..Default::default()
    };
    summary::save_settings(pool, &summaries).await.unwrap();
    let slot = CleanupSlot::default();
    switch(&state, &slot, true).await.unwrap();
    assert_eq!(
        *slot.read().unwrap(),
        Some((ChatRoute::Local, "test".into()))
    );
    let report = report::report(&state).await.unwrap();
    assert!(report.automatic_summaries);
    assert!(matches!(
        report.summary,
        ProcessingStep::Configured {
            on_device: true,
            ..
        }
    ));
}

#[test]
fn an_in_flight_dictation_locks_the_cleanup_destination() {
    for active in [
        SessionState::Recording,
        SessionState::Transcribing,
        SessionState::Inserting,
    ] {
        assert!(check_idle(active).is_err());
    }
    assert!(check_idle(SessionState::Idle).is_ok());
}
