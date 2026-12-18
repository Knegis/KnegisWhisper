//! Exercise the same Tauri handlers and on-disk database used by the desktop.
//! The webview runtime is simulated. Reopen using a fresh pool and app state.
use super::*;
use serde_json::{json, Value};
use tauri::{test::MockRuntime, Manager as _, WebviewWindow};

pub(super) fn invoke(
    window: &WebviewWindow<tauri::test::MockRuntime>,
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

struct Library {
    _host: tauri::App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
}

impl Library {
    async fn open(dir: &std::path::Path) -> Self {
        let db = kw_storage::Db::open(&dir.join("library.db")).await.unwrap();
        let state = AppState::in_memory()
            .await
            .unwrap()
            .with_test_db(db)
            .with_recording_directory(dir.join("recordings"));
        let app = tauri::test::mock_builder()
            .manage(state)
            .invoke_handler(tauri::generate_handler![
                notes_create,
                notes_get,
                notes_update,
                notes_search,
                notes_trash,
                notes_restore,
                notes_delete_forever,
                crate::summaries::note_summary_update,
                crate::summaries::note_summary_get,
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        Self { _host: app, window }
    }

    async fn close(self) {
        self.window.state::<AppState>().db().close().await;
    }

    fn send(&self, command: &str, body: Value) -> Result<Value, Value> {
        invoke(&self.window, command, body)
    }
    fn ok(&self, command: &str, body: Value) -> Value {
        self.send(command, body).unwrap()
    }
    fn search(&self, query: &str) -> Vec<i64> {
        self.ok("notes_search", json!({"query":query,"limit":10}))
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["id"].as_i64().unwrap())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Library benchmark via tools/ci/performance.mjs"]
async fn search_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let app = Library::open(dir.path()).await;
    // Use real FTS triggers. 50 matching rows for each of 100 distinct keys.
    let inserted = sqlx::query(
        "WITH RECURSIVE seq(id) AS (
        SELECT 1 UNION ALL SELECT id+1 FROM seq WHERE id < 5000
    ) INSERT INTO notes (title, content) SELECT 'Minutes ' || id,
          'Meeting plan ' || printf('district%03d',id%100) || ' ' || ? FROM seq",
    )
    .bind("Discuss the agenda and agree a date for the follow up. ".repeat(5))
    .execute(app.window.state::<AppState>().db().pool())
    .await
    .unwrap();
    assert_eq!(inserted.rows_affected(), 5000);
    assert_eq!(app.search("district099").len(), 10);
    let mut samples = Vec::new();
    for i in 0..50 {
        let term = format!("district{i:03}");
        let begin = std::time::Instant::now();
        let hits = app.search(&term);
        samples.push(begin.elapsed().as_micros());
        assert_eq!(hits.len(), 10);
        assert!(hits.iter().all(|id| id % 100 == i));
    }
    app.close().await;
    println!(
        "KW_BENCH {}",
        json!({"querySamplesUs":samples,"notes":5000})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_edit_replies_conflicts_search_and_trash_survive_reopening() {
    let dir = tempfile::tempdir().unwrap();
    let app = Library::open(dir.path()).await;
    let id = app
        .ok(
            "notes_create",
            json!({"request":{"title":"Firstdraft","content":"Notes before review"}}),
        )
        .as_i64()
        .unwrap();
    assert_eq!(app.search("Firstdraft"), [id]);
    let edit = json!({"id":id,"request":{"title":"Skärgård","content":"Båtmöte i maj","expectedTitle":"Firstdraft","expectedContent":"Notes before review"}});
    // The operation commits but the editor loses confirmation. A stale
    // save must return an explicit conflict and leave the newer text intact.
    drop(app.ok("notes_update", edit.clone()));
    let failure = app.send("notes_update", edit).unwrap_err();
    assert_eq!(failure["code"], "conflict");
    let summary = json!({"id":id,"revision":0,"content":"Avresa på onsdag"});
    drop(app.ok("note_summary_update", summary));
    let refusal = app
        .send(
            "note_summary_update",
            json!({"id":id,"revision":0,"content":"Incorrect later response"}),
        )
        .unwrap_err();
    assert_eq!(refusal["code"], "conflict");
    assert_ne!(failure["reference"], refusal["reference"]);
    let reports = serde_json::to_value(app.window.state::<AppState>().incidents.recent()).unwrap();
    assert_eq!(reports[0]["reference"], refusal["reference"]);
    assert_eq!(reports[1]["reference"], failure["reference"]);
    assert!(!reports.to_string().contains("Skärgård"));
    app.close().await;

    let app = Library::open(dir.path()).await;
    let key = json!({"id":id});
    let note = app.ok("notes_get", key.clone());
    assert_eq!(note["content"], "Båtmöte i maj");
    assert_eq!(note["title"], "Skärgård");
    assert_eq!(app.search("Båtmöte"), [id]);
    assert_eq!(app.search("Skärgård"), [id]);
    assert!(app.search("Firstdraft").is_empty());
    let saved = app.ok("note_summary_get", key.clone());
    assert_eq!(saved["content"], "Avresa på onsdag");
    assert_eq!(saved["revision"], 1);
    assert_eq!(app.ok("notes_trash", key.clone()), true);
    assert!(app.search("Skärgård").is_empty());
    assert_eq!(
        app.send(
            "note_summary_update",
            json!({"id":id,"revision":1,"content":"Trashed edit"})
        )
        .unwrap_err()["code"],
        "trashed"
    );
    assert_eq!(app.ok("notes_restore", key.clone()), true);
    assert_eq!(app.search("Skärgård"), [id]);
    assert_eq!(
        app.ok("note_summary_get", key.clone())["content"],
        saved["content"]
    );
    assert_eq!(app.ok("notes_trash", key.clone()), true);
    assert_eq!(app.ok("notes_delete_forever", key.clone()), true);
    app.close().await;

    let after = Library::open(dir.path()).await;
    assert!(after.ok("notes_get", key).is_null());
    assert!(after.search("Båtmöte").is_empty());
    after.close().await;
}
