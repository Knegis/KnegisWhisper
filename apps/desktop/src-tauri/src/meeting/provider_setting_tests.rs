use super::*;
use serde_json::{json, Value};

fn invoke(
    window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    command: &str,
    body: Value,
) -> Result<Value, Value> {
    tauri::test::get_ipc_response(
        window,
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: window.url().unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.into(),
        },
    )
    .map(|response| response.deserialize().unwrap())
}

/// The meeting settings' commands over mock IPC, in one app with one
/// window: the app must outlive the window, so both are returned.
async fn settings_window() -> (
    tauri::App<tauri::test::MockRuntime>,
    tauri::WebviewWindow<tauri::test::MockRuntime>,
) {
    let state = crate::state::AppState::in_memory().await.unwrap();
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            meeting_provider,
            meeting_set_provider,
            meeting_local_model,
            meeting_set_local_model,
            meeting_delete_recordings,
            meeting_set_delete_recordings
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    (app, main)
}

// Driven over mock IPC rather than by calling the functions, because the
// property that matters is the one the screen sees: the value it saved is
// the value it gets back, and a bad id changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chosen_provider_round_trips_and_an_unknown_one_is_refused() {
    let (_app, main) = settings_window().await;

    // Nothing chosen yet: the screen and the offer use their own defaults.
    assert_eq!(
        invoke(&main, "meeting_provider", json!({})).unwrap(),
        Value::Null
    );

    let err = invoke(
        &main,
        "meeting_set_provider",
        json!({"provider": "not-a-real-provider"}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("no meeting client"), "{err}");
    assert_eq!(
        invoke(&main, "meeting_provider", json!({})).unwrap(),
        Value::Null
    );

    invoke(&main, "meeting_set_provider", json!({"provider": "local"})).unwrap();
    assert_eq!(
        invoke(&main, "meeting_provider", json!({})).unwrap(),
        json!("local")
    );
}

// As Settings > Meetings sees it: Automatic until a model is chosen,
// Automatic again when it's cleared, and never a model this build can't name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_meeting_model_is_automatic_until_chosen_and_refuses_an_unknown_one() {
    let (_app, main) = settings_window().await;
    let read = || invoke(&main, "meeting_local_model", json!({})).unwrap();

    assert_eq!(read(), Value::Null);

    invoke(&main, "meeting_set_local_model", json!({"model": "base"})).unwrap();
    assert_eq!(read(), json!("base"));

    let err = invoke(
        &main,
        "meeting_set_local_model",
        json!({"model": "no-such-model"}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("no-such-model"), "{err}");
    assert_eq!(read(), json!("base"), "the refused one isn't saved");

    invoke(&main, "meeting_set_local_model", json!({"model": null})).unwrap();
    assert_eq!(read(), Value::Null);
}

#[test]
fn a_model_chosen_for_meetings_makes_the_note_whatever_dictation_has_selected() {
    let policy = NetworkPolicy::new().unwrap();
    let server = || kw_transcription_core::local::WhisperServer::new(policy.clone(), 8178, None);
    // A selected sherpa model that can't be built: its answer, an error, is
    // what tells the two routes apart here.
    let parakeet: crate::local_asr::Selection = Arc::new(std::sync::RwLock::new(Some(
        "no-such-sherpa-model".to_owned(),
    )));

    assert!(whole_pass_engine(false, &parakeet, Some(server())).is_err());
    assert!(whole_pass_engine(true, &parakeet, Some(server()))
        .unwrap()
        .is_some());
    // Nothing to send it to is still said, not guessed around.
    assert!(whole_pass_engine(true, &parakeet, None).unwrap().is_none());
}

#[tokio::test]
async fn a_blank_or_absent_meeting_model_is_automatic() {
    let db = Db::open_in_memory().await.unwrap();
    assert_eq!(chosen_meeting_model(&db).await, None);
    for blank in ["", "  "] {
        kw_storage::settings::set(db.pool(), MEETING_MODEL_KEY, &blank)
            .await
            .unwrap();
        assert_eq!(chosen_meeting_model(&db).await, None, "{blank:?}");
    }
    kw_storage::settings::set(db.pool(), MEETING_MODEL_KEY, &"base")
        .await
        .unwrap();
    assert_eq!(chosen_meeting_model(&db).await.as_deref(), Some("base"));
}

// KNEG-409, as Settings > Meetings sees it: off until it is turned on,
// and the value saved is the value read back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_recordings_is_off_until_turned_on_and_round_trips() {
    let (_app, main) = settings_window().await;

    assert_eq!(
        invoke(&main, "meeting_delete_recordings", json!({})).unwrap(),
        json!(false)
    );
    for enabled in [true, false] {
        invoke(
            &main,
            "meeting_set_delete_recordings",
            json!({ "enabled": enabled }),
        )
        .unwrap();
        assert_eq!(
            invoke(&main, "meeting_delete_recordings", json!({})).unwrap(),
            json!(enabled)
        );
    }
}

#[test]
fn microphone_ownership_includes_starting_but_not_finishing() {
    assert!(!microphone_under_way(SessionPhase::Idle));
    assert!(microphone_under_way(SessionPhase::Starting));
    assert!(microphone_under_way(SessionPhase::Recording));
    assert!(!microphone_under_way(SessionPhase::Finishing));
}

#[tokio::test]
async fn a_missing_folder_retry_keeps_the_recording_attached_to_one_note() {
    let db = Db::open_in_memory().await.unwrap();
    let folder = kw_notes_core::notes::create_folder(db.pool(), "Racing")
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER folder_goes BEFORE INSERT ON notes WHEN NEW.folder_id IS NOT NULL BEGIN DELETE FROM folders WHERE id = NEW.folder_id; END").execute(db.pool()).await.unwrap();
    let plan = MeetingPlan {
        folder_id: Some(folder),
        ..Default::default()
    };
    let (id, missing) = create_meeting_note(
        &db,
        kw_notes_core::notes::NewNote {
            content: "retained".into(),
            ..Default::default()
        },
        &plan,
        Some(("recovered.wav", 90.0)),
    )
    .await
    .unwrap();
    assert!(missing);
    assert_eq!(
        kw_notes_core::notes::list(db.pool(), None, None, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    let attachment = kw_notes_core::recordings::get(db.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attachment.storage_key, "recovered.wav");
    assert_eq!(attachment.duration_seconds, Some(90.0));
}
