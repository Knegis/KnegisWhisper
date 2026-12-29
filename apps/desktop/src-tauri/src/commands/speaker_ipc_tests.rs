use super::*;
use serde_json::{json, Value};
use tauri::WebviewWindow;

use super::workflow_ipc_tests::invoke;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn picked_database_ipc_imports_committed_wal_rows_and_reports_the_selected_file() {
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selected.db");
    let writer = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .pragma("wal_autocheckpoint", "0"),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE spaces (title TEXT)")
        .execute(&writer)
        .await
        .unwrap();
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&writer)
        .await
        .unwrap();
    sqlx::query("INSERT INTO spaces VALUES ('committed fixture')")
        .execute(&writer)
        .await
        .unwrap();
    let grants = DialogGrants::default();
    let (canonical, _) = grants.grant_selection(&path, true).unwrap();
    let app = tauri::test::mock_builder()
        .manage(AppState::in_memory().await.unwrap())
        .manage(grants)
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            import_openwhispr
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = WebviewWindow::builder(&app, "main", Default::default())
        .build()
        .unwrap();
    let result = invoke(&main, "import_openwhispr", json!({"request":{"path":path}})).unwrap();
    assert_eq!(result["source"], json!(canonical));
    assert!(result["leftBehindTables"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["table"] == "spaces" && entry["rows"] == 1));
    writer.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_close_releases_only_the_unused_import_selection() {
    use tauri::Manager as _;
    let app = tauri::test::mock_builder()
        .manage(DialogGrants::default())
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            release_import_files
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = WebviewWindow::builder(&app, "main", Default::default())
        .build()
        .unwrap();
    let grants = app.state::<DialogGrants>();
    let dir = tempfile::tempdir().unwrap();
    let pick = |database| {
        let path = dir
            .path()
            .join(if database { "picked.db" } else { "picked.wav" });
        std::fs::write(&path, b"fixture").unwrap();
        let (_, selection) = grants.grant_selection(&path, database).unwrap();
        let file = std::sync::Arc::downgrade(&grants.authorise(&selection.path).unwrap());
        (selection, file)
    };
    for database in [false, true] {
        let (active, retained) = pick(database);
        let (other, unused) = pick(!database);
        let close = || {
            invoke(
                &main,
                "release_import_files",
                json!({"selectionId": other.id}),
            )
            .unwrap()
        };
        close();
        assert!(unused.upgrade().is_none(), "unused handle is still open");
        assert!(grants.authorise(&other.path).is_err());
        assert!(
            grants.authorise(&active.path).is_ok(),
            "retry lost its pick"
        );
        let (_, replacement) = pick(!database);
        close();
        assert!(
            replacement.upgrade().is_some(),
            "late close released a new pick"
        );
        invoke(&main, "release_import_files", json!({})).unwrap();
        assert!(retained.upgrade().is_none() && replacement.upgrade().is_none());
    }
}

/// The grant holds the chosen file open, so an import that worked must end it
/// and one that failed must not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_database_is_kept_for_another_try_and_let_go_once_imported() {
    use kw_storage::transcriptions::{record, NewTranscription, Status};
    use sqlx::sqlite::SqliteConnectOptions;
    use tauri::Manager as _;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("selected.db");
    let options = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let source = sqlx::SqlitePool::connect_with(options).await.unwrap();
    sqlx::query("CREATE TABLE spaces (title TEXT)")
        .execute(&source)
        .await
        .unwrap();
    source.close().await;

    let state = AppState::in_memory().await.unwrap();
    let db = state.db().clone();
    let app = tauri::test::mock_builder()
        .manage(state)
        .manage(DialogGrants::default())
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            import_openwhispr,
            release_import_files
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = WebviewWindow::builder(&app, "main", Default::default())
        .build()
        .unwrap();
    let grants = app.state::<DialogGrants>();
    let pick = || {
        grants.grant_selection(&path, true).unwrap();
        std::sync::Arc::downgrade(&grants.authorise(path.to_str().unwrap()).unwrap())
    };
    let import = || invoke(&main, "import_openwhispr", json!({"request":{"path":path}}));

    // An import needs an empty library, so the first try fails.
    let entry = NewTranscription {
        text: "hello".to_owned(),
        ..Default::default()
    };
    record(db.pool(), &entry, Status::Completed).await.unwrap();
    let picked = pick();
    let refused = import().unwrap_err();
    assert!(refused.as_str().unwrap().contains("already has 1 row"));
    assert!(picked.upgrade().is_some(), "a retry needs the same pick");

    sqlx::query("DELETE FROM transcriptions")
        .execute(db.pool())
        .await
        .unwrap();
    import().unwrap();
    assert!(picked.upgrade().is_none(), "the file is still open");
    let refused = import().unwrap_err();
    assert!(refused.as_str().unwrap().contains("not chosen through"));

    // Chosen again, and then the page closes without an import.
    let picked = pick();
    invoke(&main, "release_import_files", json!({})).unwrap();
    assert!(picked.upgrade().is_none(), "the file is still open");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_first_try_keeps_the_setup_guide_and_one_that_worked_ends_it() {
    use kw_storage::transcriptions::{record, NewTranscription, Status};
    let state = AppState::in_memory().await.unwrap();
    let db = state.db().clone();
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            setup_guide_pending,
            setup_guide_dismiss
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = WebviewWindow::builder(&app, "main", Default::default())
        .build()
        .unwrap();
    let pending = || invoke(&main, "setup_guide_pending", json!({})).unwrap();
    assert_eq!(pending(), json!(true));

    let failed = NewTranscription {
        error_message: Some("no key".to_owned()),
        ..Default::default()
    };
    record(db.pool(), &failed, Status::Failed).await.unwrap();
    assert_eq!(
        pending(),
        json!(true),
        "a failed first try still needs the guide"
    );

    let worked = NewTranscription {
        text: "hello".to_owned(),
        ..Default::default()
    };
    record(db.pool(), &worked, Status::Completed).await.unwrap();
    assert_eq!(pending(), json!(false));

    kw_storage::transcriptions::clear(db.pool()).await.unwrap();
    invoke(&main, "setup_guide_dismiss", json!({})).unwrap();
    assert_eq!(pending(), json!(false), "closed is closed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn window_ipc_enforces_window_and_native_calendar_ownership() {
    let state = AppState::in_memory().await.unwrap();
    let db = state.db().clone();
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            settings_set,
            home_titles_hidden,
            home_set_titles_hidden,
            crate::processing::processing_status,
            settings_get
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let update = tauri::WebviewWindowBuilder::new(&app, "update", Default::default())
        .build()
        .unwrap();
    let pref = json!({"key":"appearance.theme","value":"dark"});
    assert!(invoke(&update, "settings_set", pref.clone()).is_err());
    assert_eq!(
        invoke(&main, "settings_get", json!({"key":"appearance.theme"})).unwrap(),
        Value::Null
    );
    invoke(&main, "settings_set", pref).unwrap();
    assert_eq!(
        invoke(&main, "settings_get", json!({"key":"appearance.theme"})).unwrap(),
        "dark"
    );
    assert_eq!(
        invoke(&main, "home_titles_hidden", json!({})).unwrap(),
        false
    );
    assert!(invoke(&update, "home_set_titles_hidden", json!({"hidden":true})).is_err());
    invoke(&main, "home_set_titles_hidden", json!({"hidden":true})).unwrap();
    assert_eq!(
        invoke(&main, "home_titles_hidden", json!({})).unwrap(),
        true
    );
    assert!(invoke(
        &main,
        "settings_set",
        json!({"key":HOME_TITLES_HIDDEN_KEY,"value":false})
    )
    .is_err());
    kw_storage::settings::set(db.pool(), HOME_TITLES_HIDDEN_KEY, &"invalid")
        .await
        .unwrap();
    assert!(invoke(&main, "home_titles_hidden", json!({})).is_err());
    let status = invoke(&main, "processing_status", json!({})).unwrap();
    assert_eq!(status["localOnly"], false);
    assert_eq!(status["cleanup"]["state"], "off");
    assert!(invoke(&update, "processing_status", json!({})).is_err());
    for key in [
        crate::processing::LOCAL_ONLY_KEY,
        crate::meeting::PROVIDER_KEY,
        crate::reasoning::CLEANUP_SETTINGS_KEY,
        crate::dictation::ROUTE_SETTINGS_KEY,
        crate::summaries::SUMMARY_SETTINGS_KEY,
    ] {
        assert!(invoke(&main, "settings_set", json!({"key":key,"value":"fixture"})).is_err());
        assert!(settings::get::<String>(db.pool(), key)
            .await
            .unwrap()
            .is_none());
    }
    for provider in ["google", "microsoft"] {
        for field in ["account", "lastSync", "cleanupRefs", "clientId"] {
            let key = format!("calendar.{provider}.{field}");
            settings::set(db.pool(), &key, &"native state")
                .await
                .unwrap();
            assert!(invoke(&main, "settings_set", json!({"key":key,"value":"fixture"})).is_err());
            assert!(invoke(&main, "settings_get", json!({"key":key})).is_err());
            assert_eq!(
                settings::get::<String>(db.pool(), &key)
                    .await
                    .unwrap()
                    .as_deref(),
                Some("native state")
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_note_ids_cannot_redirect_export_or_deletion_over_ipc() {
    let state = AppState::in_memory().await.unwrap();
    let db = state.db().clone();
    let lower = 9_007_199_254_740_992i64;
    for (id, title) in [(lower, "first"), (lower + 1, "second")] {
        sqlx::query("INSERT INTO notes (id,title,content) VALUES (?,?,'fixture')")
            .bind(id)
            .bind(title)
            .execute(db.pool())
            .await
            .unwrap();
    }
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            note_export,
            notes_delete_forever
        ]))
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let rounded = (lower + 1) as f64 as i64;
    assert_eq!(rounded, lower);
    for (cmd, payload) in [
        ("note_export", json!({"id":rounded,"format":"txt"})),
        ("notes_delete_forever", json!({"id":rounded})),
    ] {
        let error = invoke(&main, cmd, payload).unwrap_err();
        assert!(
            error.to_string().contains("cannot be represented exactly"),
            "{error}"
        );
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes WHERE id >= ?")
        .bind(lower)
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 2);
}

fn speaker_window(
    state: AppState,
) -> (
    tauri::App<tauri::test::MockRuntime>,
    WebviewWindow<tauri::test::MockRuntime>,
) {
    let app = tauri::test::mock_builder()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            note_transcript_rows,
            note_speaker_rename,
            note_lines_set_speaker,
            note_speaker_suggestions,
            note_export
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    (app, window)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_lines_to_another_speaker_shows_in_rows_and_exports_over_ipc() {
    // KNEG-578.
    let state = AppState::in_memory().await.unwrap();
    let transcript = json!([
        {"text":"Hello", "timestamp":0.0, "speaker":"speaker_0", "speakerName":"Speaker 1", "speakerIsPlaceholder":true},
        {"text":"Hi", "timestamp":30.0, "speaker":"speaker_0", "speakerName":"Speaker 1", "speakerIsPlaceholder":true}
    ]).to_string();
    let id = notes::create(
        state.db().pool(),
        &notes::NewNote {
            title: "Meeting".into(),
            transcript: Some(transcript),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (_app, window) = speaker_window(state);
    let line = |speaker: &str| json!([{"index":1,"speakerId":speaker,"text":"Hi"}]);

    invoke(
        &window,
        "note_lines_set_speaker",
        json!({"id":id,"lines":line("speaker_0"),"target":{"kind":"new","name":"Anna"}}),
    )
    .unwrap();
    let rows = invoke(&window, "note_transcript_rows", json!({"id":id})).unwrap();
    assert_eq!(rows["speakers"][0]["name"], "Speaker 1");
    assert_eq!(rows["speakers"][1]["name"], "Anna");
    assert_eq!(rows["rows"][0]["moved"], false);
    assert_eq!(rows["rows"][1]["moved"], true);
    let exported = invoke(&window, "note_export", json!({"id":id,"format":"txt"})).unwrap();
    assert!(exported["content"].as_str().unwrap().contains("Anna"));

    let stale = invoke(
        &window,
        "note_lines_set_speaker",
        json!({"id":id,"lines":line("speaker_0"),"target":{"kind":"detected"}}),
    )
    .unwrap_err();
    assert_eq!(stale["code"], "conflict");
    assert_eq!(stale["unchanged"], true);
    invoke(
        &window,
        "note_lines_set_speaker",
        json!({"id":id,"lines":line("added_1"),"target":{"kind":"speaker","id":"speaker_0"}}),
    )
    .unwrap();
    let rows = invoke(&window, "note_transcript_rows", json!({"id":id})).unwrap();
    assert_eq!(rows["speakers"].as_array().unwrap().len(), 1);
    assert_eq!(rows["rows"][1]["moved"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_a_speaker_updates_rows_exports_and_suggestions_over_ipc() {
    let state = AppState::in_memory().await.unwrap();
    let db = state.db().clone();
    let transcript = json!([
        {"text":"Hello", "timestamp":0.0, "speaker":"speaker_0", "speakerName":"Speaker 1", "speakerIsPlaceholder":true},
        {"text":"Hi", "timestamp":3.0, "speaker":"speaker_1", "speakerName":"Speaker 2", "speakerIsPlaceholder":true}
    ]).to_string();
    let id = notes::create(
        db.pool(),
        &notes::NewNote {
            title: "Meeting".into(),
            transcript: Some(transcript),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let second = notes::create(
        db.pool(),
        &notes::NewNote {
            title: "Second".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (_app, window) = speaker_window(state);
    let rows = invoke(&window, "note_transcript_rows", json!({"id":id})).unwrap();
    assert_eq!(rows["speakers"][0]["name"], "Speaker 1");
    assert_eq!(rows["speakers"][0]["id"], "speaker_0");
    invoke(
        &window,
        "note_speaker_rename",
        json!({"id":id,"speakerId":"speaker_0","name":"Axel"}),
    )
    .unwrap();
    let rows = invoke(&window, "note_transcript_rows", json!({"id":id})).unwrap();
    assert_eq!(rows["speakers"][0]["name"], "Axel");
    let exported = invoke(&window, "note_export", json!({"id":id,"format":"txt"})).unwrap();
    assert!(exported["content"].as_str().unwrap().contains("Axel"));
    assert!(!exported["content"].as_str().unwrap().contains("Speaker 1"));
    let suggestions = invoke(&window, "note_speaker_suggestions", json!({"id":second})).unwrap();
    assert_eq!(suggestions[0], "Axel");
    invoke(
        &window,
        "note_speaker_rename",
        json!({"id":id,"speakerId":"speaker_0","name":" "}),
    )
    .unwrap();
    let rows = invoke(&window, "note_transcript_rows", json!({"id":id})).unwrap();
    assert_eq!(rows["speakers"][0]["name"], "Speaker 1");
    let missing = invoke(
        &window,
        "note_speaker_rename",
        json!({"id":id+100,"speakerId":"speaker_0","name":"Axel"}),
    )
    .unwrap_err();
    assert!(missing.to_string().contains("no note with that id"));
    let many =
        serde_json::to_string(&vec![json!({"text":"Word","speaker":"speaker_0"}); 300]).unwrap();
    let paged_id = notes::create(
        db.pool(),
        &notes::NewNote {
            title: "Paged".into(),
            transcript: Some(many),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let first = invoke(&window, "note_transcript_rows", json!({"id":paged_id})).unwrap();
    assert_eq!(first["rows"].as_array().unwrap().len(), 256);
    assert_eq!(first["speakers"].as_array().unwrap().len(), 1);
    let next = json!({"id":paged_id, "continuation":first["continuation"]});
    let last = invoke(&window, "note_transcript_rows", next.clone()).unwrap();
    assert_eq!(last["rows"][0]["index"], 256);
    assert!(last["continuation"].is_null());
    assert!(invoke(&window, "note_transcript_rows", next).is_err());
}
