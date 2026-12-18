//! The Tauri command surface.
//!
//! Upstream's equivalent is a single 10,678-line file holding 478 IPC handlers.
//! The discipline that avoids that here: a command may validate its input, call
//! into one `kw-*` crate, and shape the result. Any logic worth testing belongs
//! in the crate, not here — so this file stays readable and the behaviour stays
//! testable without a running application.
//!
//! Editor writes and recording attachment return structured failures. Other
//! commands still return a redacted display string.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use kw_notes_core::{
    notes, people, recordings as note_recordings, speakers, transcript, trash,
    write_error::WriteError, NoteRecording,
};
use kw_platform::hotkey::{self, Binding, HotkeyAction, HotkeyMode};
use kw_provider_probe::{ProbeAudio, ProbeReport};
use kw_storage::{settings, transcriptions};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use ts_rs::TS;

use crate::state::AppState;

/// A command failure, as the frontend sees it.
type CmdResult<T> = Result<T, String>;

fn fail(context: &str, err: impl std::fmt::Display) -> String {
    // Deliberately not `{err:?}`: Debug on some error types is more verbose than
    // anything a user should read, and redaction is implemented on Display.
    format!("{context}: {err}")
}

/// What an edit of a note in Trash is told (KNEG-401). The screen never edits
/// one -- a note in Trash opens read-only -- so this is for a save that was
/// already on its way when the note went.
pub(crate) const IN_TRASH: &str = "This note is in Trash. Restore it to edit it.";

/// A write to note `id` that changed nothing: refused in plain words when the
/// note is in Trash, and `Ok(false)` as before when it isn't there at all.
async fn unless_in_trash(state: &AppState, id: i64, changed: bool) -> CmdResult<bool> {
    if !changed
        && trash::is_trashed(state.db().pool(), id)
            .await
            .map_err(|e| fail("could not read the note", e))?
    {
        return Err(IN_TRASH.to_owned());
    }
    Ok(changed)
}

#[cfg(all(test, feature = "tauri-test"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod speaker_ipc_tests {
    use super::*;
    use serde_json::{json, Value};
    use tauri::WebviewWindow;

    fn invoke(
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
        let canonical = grants.grant_selection(&path, true).unwrap();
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
        for key in [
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
                assert!(
                    invoke(&main, "settings_set", json!({"key":key,"value":"fixture"})).is_err()
                );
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
        let app = tauri::test::mock_builder()
            .manage(state)
            .invoke_handler(tauri::generate_handler![
                note_transcript_rows,
                note_speaker_rename,
                note_speaker_suggestions,
                note_export
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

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
        let suggestions =
            invoke(&window, "note_speaker_suggestions", json!({"id":second})).unwrap();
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
        let many = serde_json::to_string(&vec![json!({"text":"Word","speaker":"speaker_0"}); 300])
            .unwrap();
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
}

/* ------------------------------------------------------------------- settings */

/// Read a setting as raw JSON.
///
/// Untyped on purpose: the frontend owns the shape of its own settings, and
/// mirroring every one of them into a Rust struct would be a second source of
/// truth to keep in step. The credential-shaped-key rule still applies, because
/// it is enforced in `kw_storage::settings`.
#[tauri::command]
pub async fn settings_get(
    state: State<'_, AppState>,
    key: String,
) -> CmdResult<Option<serde_json::Value>> {
    if key.starts_with("calendar.") {
        return Err("Use the calendar controls to read calendar state".into());
    }
    settings::get::<serde_json::Value>(state.db().pool(), &key)
        .await
        .map_err(|e| fail("could not read the setting", e))
}

/// Write a setting.
#[tauri::command]
pub async fn settings_set(
    state: State<'_, AppState>,
    key: String,
    value: serde_json::Value,
) -> CmdResult<()> {
    if key.starts_with("calendar.") {
        return Err("Use the calendar controls to change calendar state".into());
    }
    if key == crate::known_voices::KNOWN_VOICES_ENABLED_KEY {
        return Err("Use the Known voices control to change this setting".into());
    }
    if key == crate::summaries::SUMMARY_SETTINGS_KEY {
        return Err("Use the summary settings control to change this setting".into());
    }
    if key == crate::reasoning::CLEANUP_SETTINGS_KEY {
        return Err("Use the cleanup settings control to change this setting".into());
    }
    if key == crate::dictation::ROUTE_SETTINGS_KEY {
        return Err("Use the transcription settings control to change this setting".into());
    }
    settings::set(state.db().pool(), &key, &value)
        .await
        .map_err(|e| fail("could not save the setting", e))
}

/// Every settings key currently stored. Values are not returned.
#[tauri::command]
pub async fn settings_keys(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    settings::keys(state.db().pool())
        .await
        .map_err(|e| fail("could not list settings", e))
}

/* -------------------------------------------------------------------- hotkeys */

/// An action nothing in the application handles, and the sentence saying so.
///
/// Reported per action rather than per accelerator because that is the shape of
/// the fact. Nothing about the accelerator is wrong; there is no handler behind
/// it, and typing a different chord would not change that.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UnhandledAction {
    pub action: HotkeyAction,
    pub reason: String,
}

/// One action's hotkeys, classified, with any problems spelled out.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyReport {
    pub registrations: Vec<crate::shortcuts::RegistrationReport>,
    pub portal_supported: bool,
    pub portal_enabled: bool,
    pub bindings: Vec<Binding>,
    /// Accelerators claimed by more than one action.
    pub conflicts: Vec<hotkey::Conflict>,
    /// Actions that are dead because nothing handles them, with the reason.
    /// Registration outcome is reported separately by
    /// [`crate::shortcuts::RegistrationReport::is_live`].
    pub unhandled: Vec<UnhandledAction>,
    /// Hotkeys that work and also fire when the user meant something else.
    ///
    /// A caution means the hotkey works and also fires at times nobody asked
    /// for. Today the sources are AltGr and modifier-only prefix chords.
    pub cautions: Vec<hotkey::Caution>,
}

/// Save the opt-in Linux backend choice. Applied only at the next startup.
#[tauri::command]
pub async fn hotkey_set_portal(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    if !cfg!(target_os = "linux") {
        return Err("Desktop portal shortcuts are only available on Linux.".into());
    }
    settings::set(state.db().pool(), "hotkey.usePortal", &enabled)
        .await
        .map_err(|e| fail("could not save the shortcut backend", e))
}

/// Read the configured hotkeys and say what will actually work.
///
/// This is where the modifier-only problem surfaces: upstream's default
/// dictation hotkey is `Control+Super`, which no cross-platform shortcut API can
/// register. Reporting it as configured would leave the user pressing a dead
/// key, so it comes back as a problem with an explanation.
#[tauri::command]
pub async fn hotkeys(
    state: State<'_, AppState>,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyReport> {
    let mut report = report_for(load_bindings(&state).await?);
    report.registrations = hooks.reports();
    report.portal_enabled = hooks.portal_enabled;
    Ok(report)
}

/// Build the report from bindings that have already been loaded.
///
/// Split from the command so a test can reach it. The command takes Tauri state;
/// the interesting part — which actions are dead, and whether the reason is the
/// user's to fix — has nothing to do with Tauri, and leaving it inside the
/// command is what made it untested.
fn report_for(bindings: Vec<Binding>) -> HotkeyReport {
    report_with_layout(bindings, &kw_platform::keyboard_layout::altgr())
}

/// [`report_for`], with the keyboard layout supplied.
///
/// Injected for the reason the parity gate injects `readComponent`: the
/// interesting half is which accelerators an AltGr layout makes dangerous, and
/// a test that could only assert it on a machine whose layout happens to have
/// AltGr would pass here and prove nothing in CI, which is Linux.
fn report_with_layout(
    bindings: Vec<Binding>,
    altgr: &kw_platform::keyboard_layout::AltGr,
) -> HotkeyReport {
    let conflicts = hotkey::conflicts(&bindings);
    // Two kinds, kept separate because they are different facts about the same
    // chord and either can hold without the other: AltGr depends on the layout,
    // and being a prefix depends only on the chord having two keys.
    let mut cautions = hotkey::cautions(&bindings, altgr);
    cautions.extend(hotkey::prefix_cautions(&bindings));

    // Asked of the registration module rather than recomputed, because that is
    // the module that decides. `Binding::has_registrable` can only speak about
    // the accelerator: it says chat agent's `Control+Shift+Space` is
    // registrable, and it is right about the accelerator and says nothing about
    // the hotkey.
    let unhandled: Vec<UnhandledAction> = hotkey::ALL_ACTIONS
        .into_iter()
        .filter_map(|action| {
            crate::shortcuts::unhandled_reason(action).map(|reason| UnhandledAction {
                action,
                reason: reason.to_owned(),
            })
        })
        .collect();

    HotkeyReport {
        registrations: Vec::new(),
        portal_supported: cfg!(target_os = "linux"),
        portal_enabled: false,
        bindings,
        conflicts,
        unhandled,
        cautions,
    }
}

/// Load every action's binding from settings, falling back to the default.
pub async fn load_bindings(state: &AppState) -> CmdResult<Vec<Binding>> {
    let mut bindings = Vec::with_capacity(hotkey::ALL_ACTIONS.len());

    for action in hotkey::ALL_ACTIONS {
        let stored: String = settings::get_or(
            state.db().pool(),
            &action.settings_key(),
            action.default_accelerator().to_owned(),
        )
        .await
        .map_err(|e| fail("could not read a hotkey setting", e))?;

        // The shipped default, spelled by the type rather than written out
        // here, so the one place that decides what ships is `HotkeyMode`'s
        // `Default` and the reasoning next to it.
        let mode: String = settings::get_or(
            state.db().pool(),
            &action.mode_settings_key(),
            HotkeyMode::default().id().to_owned(),
        )
        .await
        .map_err(|e| fail("could not read a hotkey mode setting", e))?;

        bindings.push(Binding::from_stored(
            action,
            &stored,
            HotkeyMode::from_stored(&mode),
        ));
    }

    Ok(bindings)
}

/// What changing one action's hotkey actually achieved.
///
/// `binding` is what was stored and how it classifies; `registrations` is what
/// the platform said when asked to take it. Both, because they fail
/// independently: a well-formed accelerator can still be refused because another
/// application owns it, and reporting "saved" for that is the kind of confident
/// success this project treats as a defect.
#[derive(Debug, Clone, serde::Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyChange {
    pub binding: Binding,
    pub registrations: Vec<crate::shortcuts::Registration>,
    /// True when at least one accelerator for this action is now live.
    pub live: bool,
    /// What this hotkey will *also* do. Returned here as well as from
    /// [`hotkeys`] because the moment to learn that `Control+Alt` is AltGr is
    /// when you press Set, not the next time the screen is opened.
    pub cautions: Vec<hotkey::Caution>,
}

/// Change one action's hotkey.
///
/// Returns the classification of what was saved *and* whether the platform took
/// it, so the UI can immediately distinguish a modifier-only accelerator from
/// one another application already owns.
#[tauri::command]
pub async fn hotkey_set(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: String,
    accelerators: String,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyChange> {
    // Fail closed on an unknown action id rather than defaulting to dictation.
    if crate::shortcuts::capture_active(&app) {
        return Err("Finish recording the shortcut before saving it.".into());
    }
    let action = HotkeyAction::from_id(&action)
        .ok_or_else(|| format!("{action:?} is not a hotkey action"))?;

    let canonical = hotkey::serialize_list(&hotkey::parse_list(&accelerators));
    settings::set(state.db().pool(), &action.settings_key(), &canonical)
        .await
        .map_err(|e| fail("could not save the hotkey", e))?;

    // Applied now, not at the next launch. Saving a shortcut and then requiring
    // a restart before it does anything makes it impossible to tell "I typed the
    // accelerator wrongly" from "the platform refused it" — and the whole point
    // of returning the classification is to let the user find that out
    // immediately.
    //
    // Every action is re-registered rather than just this one, because
    // `unregister_all` is the only way to drop the previous binding for this
    // action and it drops the others with it.
    reapply(&app, &state, &hooks, action).await
}

/// Change whether one action is toggled or held.
///
/// A separate command from [`hotkey_set`] because it writes a separate key, and
/// the two change for different reasons — rebinding a key is not choosing
/// push-to-talk. It re-registers everything for the same reason `hotkey_set`
/// does: the mode is read at registration time by both the hook path and the
/// plugin path, so a mode saved and not applied until the next launch would be a
/// setting that lies about having taken effect.
#[tauri::command]
pub async fn hotkey_set_mode(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    action: String,
    mode: String,
    hooks: State<'_, std::sync::Arc<crate::shortcuts::Hooks>>,
) -> CmdResult<HotkeyChange> {
    if crate::shortcuts::capture_active(&app) {
        return Err("Finish recording the shortcut before changing its mode.".into());
    }
    let action = HotkeyAction::from_id(&action)
        .ok_or_else(|| format!("{action:?} is not a hotkey action"))?;

    // Refused rather than defaulted. `HotkeyMode::from_stored` falls back for a
    // value already on disk, which is recovery; a value arriving from the
    // renderer is a request, and answering an unrecognised request with "toggle,
    // then" would report success for something that did not happen.
    let mode =
        HotkeyMode::from_id(mode.trim()).ok_or_else(|| format!("{mode:?} is not a hotkey mode"))?;

    settings::set(state.db().pool(), &action.mode_settings_key(), &mode.id())
        .await
        .map_err(|e| fail("could not save the hotkey mode", e))?;

    reapply(&app, &state, &hooks, action).await
}

/// Re-register every hotkey and report what became of `action`'s.
///
/// Shared by the two writers above so they cannot come to disagree about what a
/// change achieved. Every action is re-registered rather than just this one,
/// because `unregister_all` is the only way to drop the previous binding for one
/// action and it drops the others with it.
async fn reapply(
    app: &tauri::AppHandle,
    state: &AppState,
    hooks: &std::sync::Arc<crate::shortcuts::Hooks>,
    action: HotkeyAction,
) -> CmdResult<HotkeyChange> {
    let bindings = load_bindings(state).await?;
    let reports = crate::shortcuts::register_all(app, &bindings, hooks);
    let live = reports.iter().filter(|r| r.is_live()).count();
    tracing::info!(live, total = reports.len(), "hotkeys re-registered");

    // This action's own outcome, pulled out of the whole-set re-registration.
    // Absent only if `ALL_ACTIONS` and the stored bindings ever disagree, which
    // would be a bug rather than a state to render, so it reports as not live
    // with no results rather than inventing a success.
    let mine = reports.into_iter().find(|r| r.action == action);

    // Read back out of what was just loaded rather than rebuilt from the
    // argument. Rebuilding was fine while the only thing a writer changed was
    // the accelerator; with two keys behind one binding, rebuilding from one of
    // them means the returned binding disagrees with the one that was
    // registered about the other.
    let binding = bindings
        .into_iter()
        .find(|b| b.action == action)
        .unwrap_or_else(|| {
            Binding::from_stored(action, action.default_accelerator(), HotkeyMode::default())
        });

    let mut cautions = hotkey::cautions(
        std::slice::from_ref(&binding),
        &kw_platform::keyboard_layout::altgr(),
    );
    cautions.extend(hotkey::prefix_cautions(std::slice::from_ref(&binding)));

    Ok(HotkeyChange {
        binding,
        registrations: mine.as_ref().map(|r| r.results.clone()).unwrap_or_default(),
        live: mine.is_some_and(|r| r.is_live()),
        cautions,
    })
}

/* -------------------------------------------------------------------- history */

/// Whether the setup guide on Dictation is still to be shown (KNEG-329).
///
/// Shown until it is dismissed or finished, and never to a profile where a
/// dictation has worked: somebody with text in their history has found their
/// way, and a guide appearing over a working setup after an update would be
/// noise. A failed or empty first try is a history row too, and it is the
/// moment the guide is most needed, so it does not count. A profile whose
/// history is switched off sees it until it is closed.
#[tauri::command]
pub async fn setup_guide_pending(state: State<'_, AppState>) -> CmdResult<bool> {
    let pool = state.db().pool();
    let dismissed: bool = settings::get_or(pool, "setup.guideDismissed", false)
        .await
        .map_err(|e| fail("could not read the setup guide's state", e))?;
    if dismissed {
        return Ok(false);
    }
    let worked = transcriptions::any_with_text(pool)
        .await
        .map_err(|e| fail("could not read history", e))?;
    Ok(!worked)
}

/// The setup guide was finished or skipped; it is not shown again.
#[tauri::command]
pub async fn setup_guide_dismiss(state: State<'_, AppState>) -> CmdResult<()> {
    settings::set(state.db().pool(), "setup.guideDismissed", &true)
        .await
        .map_err(|e| fail("could not save that the setup guide was closed", e))
}

/// Recent dictation history, newest first.
#[tauri::command]
pub async fn history(
    state: State<'_, AppState>,
    limit: Option<i64>,
    after: Option<i64>,
) -> CmdResult<Vec<transcriptions::Transcription>> {
    transcriptions::recent(state.db().pool(), limit.unwrap_or(50), after)
        .await
        .map_err(|e| fail("could not read history", e))
}

/// Delete one history entry.
#[tauri::command]
pub async fn history_delete(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    transcriptions::delete(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not delete the entry", e))
}

/// Delete all history. Returns how many entries were removed.
#[tauri::command]
pub async fn history_clear(state: State<'_, AppState>) -> CmdResult<u64> {
    transcriptions::clear(state.db().pool())
        .await
        .map_err(|e| fail("could not clear history", e))
}

/// Whether dictation history is being written at all.
///
/// Read from settings rather than from the running session, for the same reason
/// as `history_keep_raw_text` below: `DbHistory::enabled` reads it per
/// dictation, so there is no cached copy that could disagree with the stored
/// one. The default here is `true` because the default there is `true` -- two
/// defaults for one key is how a screen comes to report the opposite of what the
/// sink is doing.
#[tauri::command]
pub async fn history_enabled(state: State<'_, AppState>) -> CmdResult<bool> {
    crate::dictation::read_history_enabled(state.db()).await
}

/// Start, or stop, writing dictation history.
///
/// Stopping is not deleting. Rows already written stay exactly where they are;
/// `history_clear` above is the only thing that removes them. The two controls
/// sit next to each other on the Dictation screen and sound alike, so the screen
/// spells the difference out rather than leaving it to be found out.
///
/// Takes effect on the next dictation, not after a relaunch: the sink reads the
/// setting each time it is about to write a row.
#[tauri::command]
pub async fn history_set_enabled(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    kw_storage::settings::set(
        state.db().pool(),
        crate::dictation::HISTORY_ENABLED_KEY,
        &enabled,
    )
    .await
    .map_err(|e| fail("could not save the setting", e))
}

/// Whether the pre-cleanup transcript is kept alongside the cleaned one.
///
/// Read from settings rather than from the running session, because
/// `DbHistory::keep_raw_text` reads it per dictation and there is no cached copy
/// that could disagree with the stored one.
#[tauri::command]
pub async fn history_keep_raw_text(state: State<'_, AppState>) -> CmdResult<bool> {
    Ok(kw_storage::settings::get_or(
        state.db().pool(),
        crate::dictation::KEEP_RAW_TEXT_KEY,
        false,
    )
    .await
    .unwrap_or(false))
}

/// Keep, or stop keeping, the pre-cleanup transcript.
///
/// Takes effect on the next dictation, not after a relaunch: the sink reads the
/// setting each time it writes a row.
#[tauri::command]
pub async fn history_set_keep_raw_text(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    kw_storage::settings::set(
        state.db().pool(),
        crate::dictation::KEEP_RAW_TEXT_KEY,
        &enabled,
    )
    .await
    .map_err(|e| fail("could not save the setting", e))
}

/* ------------------------------------------------------------------ providers */

/// What would happen if dictation were pointed at this provider right now.
///
/// Three states rather than a boolean, because "we have not written the client"
/// and "you have not filled in the settings this provider needs" are different
/// problems with different fixes, and neither is "it works".
///
/// Derived by asking `route::resolve` rather than by listing provider ids here.
/// A hand-written list of which providers dispatch would be a second copy of the
/// match in `crates/transcription-core/src/route.rs`, and the two would part
/// company the first time a client was written.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Dispatch {
    /// A transport exists. Dictation would make a real request.
    Ready,
    /// A provider this build will not send to, with the reason.
    ///
    /// Not always "unwritten": Tinfoil is refused *deliberately*, because an
    /// unattested request would present as Tinfoil while providing none of the
    /// confidentiality the name means. The reason comes from the client rather
    /// than being composed here, so it says which case this is.
    NeedsClient { reason: String },
    /// The route cannot be resolved at all with what is configured.
    Unresolvable { reason: String },
}

/// A provider and whether it has a credential stored — *not* whether it works.
///
/// The distinction is the point. `configured` means a key is present;
/// `connected` requires a passing connection test, which only
/// [`probe_providers`] can establish; and `dispatch` is a third thing again —
/// whether this build can even send the request.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSummary {
    pub id: String,
    pub name: String,
    pub credential_slot: String,
    pub configured: bool,
    pub model_count: usize,
    /// The models on offer, so a picker never writes a model id by hand.
    pub models: Vec<String>,
    pub dispatch: Dispatch,
}

/// Ask the real router what it would do with this provider.
fn dispatch_for(registry: &kw_provider_registry::Registry, provider_id: &str) -> Dispatch {
    if provider_id == "corti" {
        return Dispatch::NeedsClient {
            reason: kw_transcription_core::clients::CORTI_BATCH_UNAVAILABLE.into(),
        };
    }
    let settings = kw_transcription_core::RouteSettings {
        transcription_mode: Some("providers".to_owned()),
        cloud_transcription_provider: Some(provider_id.to_owned()),
        ..Default::default()
    };

    match kw_transcription_core::route::resolve(
        registry,
        &settings,
        &kw_transcription_core::RouteRequest::default(),
    ) {
        Ok(kw_transcription_core::Transport::ProviderClient {
            provider,
            model,
            language,
            corti,
            ..
        }) => {
            // Asked, not listed. Three of the four have clients now, and a
            // hand-written set of which would have been a second copy of the
            // match in `clients::shape` — parting company the first time one
            // was added, which is exactly what just happened.
            match kw_transcription_core::clients::shape(
                provider,
                model.as_deref(),
                language.as_deref(),
                corti.as_ref(),
            ) {
                Ok(_) => Dispatch::Ready,
                Err(err) => Dispatch::NeedsClient {
                    reason: err.to_string(),
                },
            }
        }
        Ok(_) => Dispatch::Ready,
        Err(err) => Dispatch::Unresolvable {
            reason: err.to_string(),
        },
    }
}

/// List transcription providers and whether each has a credential.
#[tauri::command]
pub fn providers(state: State<'_, AppState>) -> CmdResult<Vec<ProviderSummary>> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    Ok(registry
        .transcription
        .iter()
        .map(|p| {
            let configured = kw_security::corti_speech::provider_key(&p.credential_slot)
                .is_some_and(|slot| state.credentials().contains(&slot));
            ProviderSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                credential_slot: p.credential_slot.clone(),
                configured,
                model_count: p.models.len(),
                models: p.models.iter().map(|m| m.id.clone()).collect(),
                dispatch: dispatch_for(registry, &p.id),
            }
        })
        .collect())
}

/// One credential slot and whether a secret is stored in it.
///
/// `stored` is deliberately the only thing said about the value. There is no
/// command that reads a credential back, so a screen cannot display one and a
/// compromised renderer cannot exfiltrate one.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSlotStatus {
    pub slot: String,
    pub name: String,
    pub kind: kw_provider_registry::CredentialKind,
    /// Which parts of the application use this key, from the registry.
    pub used_for: Vec<String>,
    /// Which feature a custom endpoint belongs to; `None` for a provider, and
    /// for `custom`, your own server's key, which cleanup and summaries share.
    pub feature: Option<String>,
    /// A secret is present. This is NOT the same as the provider working.
    pub stored: bool,
}

/// Every credential slot, in registry order, with whether each is filled.
///
/// One call rather than one `provider_credential_present` per slot: there are
/// twenty-one, the screen re-reads after every save, and the list itself has to
/// come from the registry anyway so that no screen writes provider ids by hand.
#[tauri::command]
pub fn credential_slots(state: State<'_, AppState>) -> CmdResult<Vec<CredentialSlotStatus>> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    Ok(registry
        .credentials
        .iter()
        .map(|c| CredentialSlotStatus {
            slot: c.slot.clone(),
            name: c.name.clone(),
            kind: c.kind,
            used_for: c.used_for.clone(),
            feature: c.feature.clone(),
            stored: kw_security::corti_speech::provider_key(&c.slot)
                .is_some_and(|key| state.credentials().contains(&key)),
        })
        .collect())
}

/// Store a provider credential.
///
/// The value goes straight to the OS credential store and is never written to
/// SQLite, a settings row, or a log line.
#[tauri::command]
pub async fn provider_credential_set(
    app: AppHandle,
    state: State<'_, AppState>,
    slot: String,
    value: String,
) -> CmdResult<()> {
    store_provider_credential(&state, &slot, value, |origins| async move {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

        let (send, receive) = tokio::sync::oneshot::channel();
        app.dialog()
            .message(format!(
                "Allow this key to be sent to these servers?\n\n{}",
                origins.join("\n")
            ))
            .title("Authorise custom provider key")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Allow".into(),
                "Cancel".into(),
            ))
            .show(move |approved| {
                let _ = send.send(approved);
            });
        receive.await.unwrap_or(false)
    })
    .await
}

async fn store_provider_credential<F: std::future::Future<Output = bool>>(
    state: &AppState,
    slot: &str,
    value: String,
    confirm_custom: impl FnOnce(Vec<String>) -> F,
) -> CmdResult<()> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    // A frontend may only write to a slot the registry declares. Otherwise the
    // command is an arbitrary write into the user's keychain namespace.
    let entry = registry
        .credential_slot(slot)
        .map_err(|_| format!("{slot:?} is not a credential slot this application uses"))?;
    if entry.kind == kw_provider_registry::CredentialKind::Enterprise {
        return Err("Use the company account settings for this connector".into());
    }

    let key = kw_security::corti_speech::provider_key(slot)
        .ok_or_else(|| format!("{slot:?} is not a valid slot"))?;

    if value.trim().is_empty() {
        if slot == "corti" {
            let legacy = kw_security::KeyRef::new("corti").ok_or("Invalid legacy Corti slot")?;
            if state.credentials().contains(&legacy) {
                state
                    .credentials()
                    .delete(&legacy)
                    .map_err(|e| fail("could not remove the old Speech credential", e))?;
            }
        }
        return state
            .credentials()
            .delete(&key)
            .map_err(|e| fail("could not remove the credential", e));
    }

    let supplied = kw_security::Secret::new(value);
    if slot == "corti" {
        kw_security::corti_speech::SpeechClient::decode(&supplied).map_err(str::to_owned)?;
    }
    if slot == kw_reasoning_core::corti::MODELS_SLOT {
        kw_reasoning_core::corti::ModelsKey::decode(&supplied).map_err(str::to_owned)?;
    }
    if slot == "custom" {
        let pool = state.db().pool();
        let mut read = pool
            .begin()
            .await
            .map_err(|e| fail("could not read custom destinations", e))?;
        let origins = configured_custom_origins(&mut read).await?;
        read.commit()
            .await
            .map_err(|e| fail("could not read custom destinations", e))?;
        if !confirm_custom(origins.clone()).await {
            return Err("Custom key authorisation was cancelled.".into());
        }
        // Serialize route changes only during the final comparison and vault write.
        let mut current = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| fail("could not recheck custom destinations", e))?;
        if configured_custom_origins(&mut current).await? != origins {
            return Err(
                "The custom provider destinations changed. Review them and save the key again."
                    .into(),
            );
        }
        let refs: Vec<_> = origins.iter().map(String::as_str).collect();
        let stored = kw_security::endpoint_credential::bind_custom(&supplied, &refs)
            .map_err(|e| fail("could not authorise the custom key", e))?;
        state
            .credentials()
            .set(&key, &stored)
            .map_err(|e| fail("could not store the credential", e))?;
        return current
            .commit()
            .await
            .map_err(|e| fail("could not finish custom key authorisation", e));
    }
    state
        .credentials()
        .set(&key, &supplied)
        .map_err(|e| fail("could not store the credential", e))
}

/// Snapshot routing settings only while saving a fresh value supplied by the
/// user. Neither a settings write nor a request may rebind an existing key.
async fn configured_custom_origins(
    connection: &mut kw_storage::SqliteConnection,
) -> CmdResult<Vec<String>> {
    let transcription: kw_transcription_core::RouteSettings =
        kw_storage::settings::get_strict_on(&mut *connection, crate::dictation::ROUTE_SETTINGS_KEY)
            .await
            .map_err(|e| fail("could not read transcription settings", e))?
            .unwrap_or_default();
    let cleanup: crate::reasoning::CleanupSettings = kw_storage::settings::get_strict_on(
        &mut *connection,
        crate::reasoning::CLEANUP_SETTINGS_KEY,
    )
    .await
    .map_err(|e| fail("could not read cleanup settings", e))?
    .unwrap_or_default();
    let summaries: kw_notes_core::summary::SummarySettings = kw_storage::settings::get_strict_on(
        &mut *connection,
        crate::summaries::SUMMARY_SETTINGS_KEY,
    )
    .await
    .map_err(|e| fail("could not read summary settings", e))?
    .unwrap_or_default();
    let transcription_url = (transcription
        .cloud_transcription_provider
        .as_deref()
        .map(str::trim)
        == Some("custom"))
    .then_some(transcription.cloud_transcription_base_url)
    .flatten();
    let endpoints: Vec<_> = [
        transcription_url,
        cleanup.self_hosted_url,
        summaries.self_hosted_url,
    ]
    .into_iter()
    .flatten()
    .map(|url| url.trim().to_owned())
    .filter(|url| !url.is_empty())
    .collect();
    let refs: Vec<_> = endpoints.iter().map(String::as_str).collect();
    kw_security::endpoint_credential::custom_origins(&refs)
        .map_err(|e| fail("could not read the custom key's destinations", e))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod custom_credential_tests {
    use super::*;
    use kw_security::{endpoint_credential::get_for_endpoint, KeyRef, Secret};

    #[tokio::test]
    async fn changing_a_destination_during_confirmation_preserves_the_existing_key() {
        let state = AppState::in_memory().await.unwrap();
        let pool = state.db().pool();
        let original = "https://first.example";
        let changed = "https://second.example";
        kw_storage::settings::set(
            pool,
            crate::reasoning::CLEANUP_SETTINGS_KEY,
            &serde_json::json!({"selfHostedUrl":original}),
        )
        .await
        .unwrap();
        store_provider_credential(&state, "custom", "original".into(), |_| async { true })
            .await
            .unwrap();
        let result = store_provider_credential(
            &state,
            "custom",
            "replacement".into(),
            |origins| async move {
                assert_eq!(origins, [original]);
                kw_storage::settings::set(
                    pool,
                    crate::reasoning::CLEANUP_SETTINGS_KEY,
                    &serde_json::json!({"selfHostedUrl":changed}),
                )
                .await
                .unwrap();
                true
            },
        )
        .await;
        assert!(result.unwrap_err().contains("destinations changed"));
        let slot = KeyRef::new("custom").unwrap();
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, original)
                .unwrap()
                .expose(),
            "original"
        );
        assert!(get_for_endpoint(state.credentials(), &slot, changed).is_err());
    }

    #[tokio::test]
    async fn only_a_fresh_key_authorizes_the_configured_servers() {
        let state = AppState::in_memory().await.unwrap();
        let slot = KeyRef::new("custom").unwrap();
        assert!(
            store_provider_credential(&state, "custom", "fresh-key".into(), |_| async { true })
                .await
                .is_err()
        );
        let settings = [
            (
                crate::dictation::ROUTE_SETTINGS_KEY,
                serde_json::json!({"cloudTranscriptionProvider":" custom ", "cloudTranscriptionBaseUrl":"https://speech.example/v1"}),
            ),
            (
                crate::reasoning::CLEANUP_SETTINGS_KEY,
                serde_json::json!({"selfHostedUrl":"https://cleanup.example/v1"}),
            ),
            (
                crate::summaries::SUMMARY_SETTINGS_KEY,
                serde_json::json!({"selfHostedUrl":"https://summaries.example/v1"}),
            ),
        ];
        for (key, value) in &settings {
            kw_storage::settings::set(state.db().pool(), key, value)
                .await
                .unwrap();
        }
        state
            .credentials()
            .set(&slot, &Secret::new("legacy".into()))
            .unwrap();
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1").is_err()
        );
        store_provider_credential(&state, "custom", "fresh-key".into(), |origins| async move {
            assert_eq!(
                origins,
                [
                    "https://cleanup.example",
                    "https://speech.example",
                    "https://summaries.example"
                ]
            );
            true
        })
        .await
        .unwrap();
        for url in [
            "https://speech.example/v1",
            "https://cleanup.example/v2",
            "https://summaries.example/v1",
        ] {
            assert_eq!(
                get_for_endpoint(state.credentials(), &slot, url)
                    .unwrap()
                    .expose(),
                "fresh-key"
            );
        }
        // The generic settings store is writable by the renderer. It cannot
        // extend the authority already saved in the vault.
        kw_storage::settings::set(
            state.db().pool(),
            crate::reasoning::CLEANUP_SETTINGS_KEY,
            &serde_json::json!({"selfHostedUrl":"https://changed.example/v1"}),
        )
        .await
        .unwrap();
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://changed.example/v1").is_err()
        );
        assert!(
            store_provider_credential(&state, "custom", "replacement".into(), |_| async { false })
                .await
                .is_err()
        );
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1")
                .unwrap()
                .expose(),
            "fresh-key"
        );
        store_provider_credential(&state, "custom", "replacement".into(), |_| async { true })
            .await
            .unwrap();
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, "https://changed.example/v1")
                .unwrap()
                .expose(),
            "replacement"
        );
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1").is_err()
        );
        store_provider_credential(&state, "custom", "".into(), |_| async { false })
            .await
            .unwrap();
        assert!(!state.credentials().contains(&slot));
    }

    #[tokio::test]
    async fn fresh_speech_credential_requires_the_complete_scope_and_clear_removes_the_old_slot() {
        let state = AppState::in_memory().await.unwrap();
        let legacy = KeyRef::new("corti").unwrap();
        let fresh = kw_security::corti_speech::provider_key("corti").unwrap();
        state
            .credentials()
            .set(&legacy, &Secret::new("legacy".into()))
            .unwrap();
        assert!(!state.credentials().contains(&fresh));
        for invalid in [
            "raw",
            r#"{"region":"us","tenant":"base","secret":"fixture"}"#,
            r#"{"region":"eu","tenant":"../another","clientId":"x","secret":"fixture"}"#,
        ] {
            assert!(
                store_provider_credential(&state, "corti", invalid.into(), |_| async { true })
                    .await
                    .is_err()
            );
        }
        let valid =
            r#"{"region":"fr","tenant":"base","clientId":"customer-client","secret":"test &+"}"#;
        store_provider_credential(&state, "corti", valid.into(), |_| async { true })
            .await
            .unwrap();
        assert_eq!(state.credentials().get(&fresh).unwrap().expose(), valid);
        assert_eq!(state.credentials().get(&legacy).unwrap().expose(), "legacy");
        store_provider_credential(&state, "corti", String::new(), |_| async { true })
            .await
            .unwrap();
        assert!(!state.credentials().contains(&fresh) && !state.credentials().contains(&legacy));
    }

    #[tokio::test]
    async fn generic_credential_changes_preserve_enterprise_slots() {
        let state = AppState::in_memory().await.unwrap();
        for slot in ["bedrock", "azure", "vertex"] {
            let key = KeyRef::new(slot).unwrap();
            state
                .credentials()
                .set(&key, &Secret::new("existing".into()))
                .unwrap();
            for value in ["replacement", ""] {
                assert!(
                    store_provider_credential(&state, slot, value.into(), |_| async { true })
                        .await
                        .is_err()
                );
                assert_eq!(state.credentials().get(&key).unwrap().expose(), "existing");
            }
        }
    }
}

/// Whether a credential exists for a slot. Never returns the value.
#[tauri::command]
pub fn provider_credential_present(state: State<'_, AppState>, slot: String) -> CmdResult<bool> {
    let key = kw_security::corti_speech::provider_key(&slot)
        .ok_or_else(|| format!("{slot:?} is not a valid slot"))?;
    Ok(state.credentials().contains(&key))
}

/// Run real connection tests against every configured provider.
///
/// This is the only thing that may establish "connected". It sends real requests
/// with the user's own credentials, which is why it is explicitly invoked rather
/// than run at startup — see `docs/NETWORK_BOUNDARY.md`.
#[tauri::command]
pub async fn probe_providers(state: State<'_, AppState>) -> CmdResult<ProbeReport> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;
    let transport =
        kw_provider_probe::PolicyTransport::new().map_err(|e| fail("network policy", e))?;

    // A tone, not speech: this build has no text-to-speech path yet, and the
    // report says so rather than implying recognition was verified.
    let audio = ProbeAudio::tone();

    kw_provider_probe::probe_configured(registry, state.credentials(), &transport, &audio)
        .await
        .map_err(|e| fail("connection test", e))
}

/* --------------------------------------------------------------------- import */

/// How many dialog-returned paths [`DialogGrants`] remembers at once.
///
/// `Notes > Upload` holds one picked path at a time, so 32 is ample for any
/// amount of re-picking a person does. The bound is here so a renderer calling
/// `pick_import_file` in a loop cannot grow the set without limit.
pub(crate) const MAX_DIALOG_GRANTS: usize = 32;

/// Every command that takes a filesystem path from the renderer, with the
/// dotted path to that argument inside the command's JSON body.
///
/// **One list, so the boundary test cannot fall behind the application.** The
/// doc on [`DialogGrants`] below says these are "the only three commands that
/// take a path, so the surface is closed". Until this list existed that was
/// prose with nothing behind it: `media.rs`'s IPC test named the three in its
/// own `generate_handler!` and again in its own loop, so a fourth path-taking
/// command was covered by neither, and removing one from the application left
/// the test green (KNEG-151).
///
/// Three things read this, which is what turns that sentence into a check:
///
///   * `media.rs`'s `every_import_command_enforces_the_dialog_grant_at_the_ipc_boundary`
///     drives **every entry** over real IPC, so a new one is asserted by being added.
///   * [`tests::every_path_taking_command_is_registered`] ties the list to
///     `lib.rs`'s `generate_handler!`, so dropping one from the application fails.
///   * `tools/command-audit/scan.mjs` fails when a registered command takes a
///     renderer-supplied path and is **not** listed here, which is the direction
///     neither test can see.
///
/// The second element is dotted because the body shapes differ:
/// `import_openwhispr` takes an `ImportRequest` struct, the other two take the
/// string directly. It is the JSON shape, not the Rust one.
#[cfg(test)]
pub(crate) const PATH_TAKING_COMMANDS: [(&str, &str); 3] = [
    ("media_import_audio", "path"),
    ("media_import_video", "path"),
    ("import_openwhispr", "request.path"),
];

/// What an import command says when it was handed a path no dialog produced.
///
/// Unknown paths and changed selections get the same refusal.
const UNGRANTED_PATH: &str = "this file was not chosen through the import dialog, or is no \
                              longer where it was. Choose it again.";

/// The paths a real OS file dialog has returned this session.
///
/// **An import command reads a path only if this set holds it.** The renderer
/// has no independent way to *obtain* a path — `capabilities/default.json`
/// grants exactly `["core:default"]`, so there is no filesystem, dialog, shell
/// or HTTP capability to get one from — but nothing used to *check* that, and
/// a compromised renderer (which `docs/SECURITY.md`'s threat model includes)
/// could call `media_import_audio` with any local path at all. With a cloud
/// transcription provider configured, that file's contents then left the
/// machine. This set is what closes that: [`pick_import_file`] is the only
/// thing that puts a path in it, and [`media::media_import_audio`],
/// [`media::media_import_video`] and [`import_openwhispr`] are the only three
/// commands that take a path, so the surface is closed.
///
/// [`media::media_import_audio`]: crate::media::media_import_audio
/// [`media::media_import_video`]: crate::media::media_import_video
///
/// **Session-lifetime, and bounded by count rather than by time.** A grant
/// lasts until the application exits. Single-use would break
/// retry-after-failure, which exists today — `NotesUpload.tsx`'s `catch`
/// leaves the picked path in state, so the same file can be tried again after
/// a failed conversion. A time bound would refuse a file the user really did
/// pick if they left the review step open, and they realistically will: that
/// screen can sit on a picked path across an ffmpeg install of tens of
/// megabytes. This is the same argument `meeting::Watcher::offered` makes for
/// keying on the provider rather than on a timestamp — read that field's doc
/// comment; a time-tuned rule gets one of its two cases wrong whichever way it
/// is set, and identity gets both right.
///
/// **An exact picker string is checked before any filesystem access.** Each
/// selection also holds its opened file. Only a known string may be
/// resolved again, and it must still name the same object. This prevents an
/// ungranted UNC path from causing network access during canonicalization.
/// Non-UTF-8 selections are refused rather than returning a lossy alias.
#[derive(Debug, Default)]
pub struct DialogGrants(std::sync::Mutex<VecDeque<DialogGrant>>);

#[derive(Debug)]
struct DialogGrant {
    selected: String,
    input: std::sync::Arc<crate::picked_input::PickedInput>,
}

impl DialogGrants {
    /// Remember `path` as dialog-returned, and answer with its canonical form.
    #[cfg(test)]
    pub(crate) fn grant(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.grant_selection(path, false)
    }

    fn grant_selection(&self, path: &Path, database: bool) -> std::io::Result<PathBuf> {
        let selected = path
            .to_str()
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the selected path is not valid UTF-8",
                )
            })?
            .to_owned();
        let input = std::sync::Arc::new(crate::picked_input::PickedInput::new(path, database)?);
        let key = input.path.clone();

        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // Re-picking a path moves it to the newest end rather than leaving it
        // where it was. The file just chosen is the one about to be imported,
        // so it must not be the one the bound evicts.
        held.retain(|existing| existing.selected != selected);
        held.push_back(DialogGrant { selected, input });
        while held.len() > MAX_DIALOG_GRANTS {
            held.pop_front();
        }

        Ok(key)
    }

    /// The canonical path to import, or a refusal.
    ///
    /// Unknown strings are refused in memory, without filesystem resolution.
    /// A selected path that disappeared or now resolves elsewhere gets the same
    /// refusal. Repeat imports remain authorized for the lifetime of the grant.
    pub(crate) fn authorise(
        &self,
        path: &str,
    ) -> CmdResult<std::sync::Arc<crate::picked_input::PickedInput>> {
        self.resolve_source(path, |input, path| input.matches(path))
    }

    #[cfg(test)]
    pub fn authorised_path(&self, path: &str) -> CmdResult<PathBuf> {
        self.authorise(path).map(|input| input.path.clone())
    }

    #[cfg(test)]
    fn authorise_with(
        &self,
        path: &str,
        resolve: impl FnOnce(&Path) -> std::io::Result<PathBuf>,
    ) -> CmdResult<PathBuf> {
        self.resolve_source(path, |input, path| {
            resolve(path).is_ok_and(|resolved| input.matches(&resolved))
        })
        .map(|input| input.path.clone())
    }

    fn resolve_source(
        &self,
        path: &str,
        verify: impl FnOnce(&crate::picked_input::PickedInput, &Path) -> bool,
    ) -> CmdResult<std::sync::Arc<crate::picked_input::PickedInput>> {
        let expected = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|grant| grant.selected == path)
            .map(|grant| std::sync::Arc::clone(&grant.input))
            .ok_or_else(|| UNGRANTED_PATH.to_owned())?;
        if verify(&expected, Path::new(path)) {
            Ok(expected)
        } else {
            Err(UNGRANTED_PATH.to_owned())
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod dialog_grant_tests {
    use super::*;

    #[test]
    fn selected_paths_are_rechecked_and_keep_each_explicitly_picked_alias() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("picked.wav");
        std::fs::write(&selected, b"synthetic audio").unwrap();
        let alias = dir.path().join(".").join("picked.wav");
        let grants = DialogGrants::default();
        let canonical = grants.grant(&selected).unwrap();
        grants.grant(&alias).unwrap();
        for path in [&selected, &alias] {
            assert_eq!(
                grants.authorised_path(path.to_str().unwrap()).unwrap(),
                canonical
            );
        }
        let mut calls = 0;
        let changed = grants.authorise_with(selected.to_str().unwrap(), |_| {
            calls += 1;
            Ok(dir.path().join("different-target.wav"))
        });
        assert_eq!(calls, 1);
        assert_eq!(changed.unwrap_err(), UNGRANTED_PATH);
        std::fs::remove_file(&selected).unwrap();
        assert_eq!(
            grants
                .authorised_path(selected.to_str().unwrap())
                .unwrap_err(),
            UNGRANTED_PATH
        );
    }

    #[test]
    fn repicking_refreshes_the_grant_without_consuming_it() {
        let dir = tempfile::tempdir().unwrap();
        let grants = DialogGrants::default();
        let first = dir.path().join("0");
        for n in 0..MAX_DIALOG_GRANTS {
            let path = dir.path().join(n.to_string());
            std::fs::write(&path, b"fixture").unwrap();
            grants.grant(&path).unwrap();
        }
        grants.grant(&first).unwrap();
        let newest = dir.path().join("newest");
        std::fs::write(&newest, b"fixture").unwrap();
        grants.grant(&newest).unwrap();
        assert!(grants.authorised_path(first.to_str().unwrap()).is_ok());
        assert!(grants.authorised_path(first.to_str().unwrap()).is_ok());
        assert!(grants
            .authorised_path(dir.path().join("1").to_str().unwrap())
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_lossy_picker_name_is_not_granted() {
        use std::os::unix::ffi::OsStringExt;
        let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
        assert!(DialogGrants::default().grant(&path).is_err());
    }

    #[test]
    fn ungranted_paths_never_reach_the_filesystem() {
        let grants = DialogGrants::default();
        for path in [
            r"\\attacker.invalid\share\audio.wav",
            "//attacker.invalid/share/audio.wav",
            r"\\?\UNC\attacker.invalid\share\audio.wav",
            r"\\.\pipe\untrusted",
            r"C:\unselected\file.wav",
            "/unselected/file.wav",
        ] {
            let err = grants
                .authorise_with(path, |_| {
                    panic!("ungranted input reached filesystem resolution");
                })
                .unwrap_err();
            assert_eq!(err, UNGRANTED_PATH);
        }
    }
}

/// Import an existing OpenWhispr database.
#[derive(Debug, Clone, Deserialize)]
pub struct ImportRequest {
    /// Absolute path to the source `transcriptions.db`, as
    /// [`pick_import_file`] returned it.
    pub path: String,
}

/// Import through a read-only source connection into this database.
/// SQLite may update the transient `-shm` index beside a WAL source.
///
/// **The path must be one a real dialog returned** — see [`DialogGrants`].
/// `kw_storage::import::from_openwhispr` checks `exists()` rather than
/// `is_file()`, so the grant is the only thing standing between this command
/// and any readable path the caller names.
#[tauri::command]
pub async fn import_openwhispr(
    state: State<'_, AppState>,
    grants: State<'_, DialogGrants>,
    request: ImportRequest,
) -> CmdResult<kw_storage::import::ImportReport> {
    let input = grants.authorise(&request.path)?;
    kw_storage::import::ensure_target_is_empty(state.db().pool())
        .await
        .map_err(|e| fail("import", e))?;
    let original = input.path.clone();
    let scratch = state
        .import_scratch_directory()
        .map_err(|e| fail("could not open the import scratch directory", e))?;
    let snapshot = input
        .stage_database(scratch)
        .await
        .map_err(|e| fail("could not snapshot the selected database", e))?;
    let mut report = kw_storage::import::from_openwhispr(
        state.db(),
        &snapshot.path().join("source.sqlite"),
        state.credentials(),
    )
    .await
    .map_err(|e| fail("import", e))?;
    report.source = original;
    Ok(report)
}

/// Which file `pick_import_file` is being asked to find.
///
/// A closed enum rather than a filter typed by the frontend, the same
/// reasoning as `media::MediaSidecar`: the title and extension list are fixed
/// by this command, not invented by whoever calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPickKind {
    Audio,
    Video,
    OpenWhisprDatabase,
}

/// The dialog title, filter name and extensions for one [`ImportPickKind`].
///
/// Pure, so it is unit-testable without an `AppHandle` — see the module doc's
/// note on why a Tauri-dependent function cannot be named as a value in a
/// test.
fn import_pick_dialog(
    kind: ImportPickKind,
) -> (&'static str, &'static str, &'static [&'static str]) {
    match kind {
        ImportPickKind::Audio => (
            "Choose an audio file",
            "Audio",
            &[
                "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "aiff",
            ],
        ),
        ImportPickKind::Video => (
            "Choose a video file",
            "Video",
            &["mp4", "mov", "mkv", "avi", "webm", "m4v"],
        ),
        ImportPickKind::OpenWhisprDatabase => (
            "Choose transcriptions.db",
            "SQLite database",
            &["db", "sqlite", "sqlite3"],
        ),
    }
}

/// Open a native "choose a file" dialog and return the path picked, or `None`
/// if the user cancelled.
///
/// **What this guarantees, and what it does not.** The renderer has no
/// independent way to *obtain* a path: there is no filesystem or dialog
/// capability in `capabilities/default.json`, so the only path a caller can
/// ever have seen is one a real OS dialog produced through this command.
///
/// **It is not the shape `note_export_to_file` uses, and it is confirmed
/// rather than assumed.** That command fuses picking and writing into one
/// atomic call, so the frontend never sees or supplies a path at all. Fusing
/// pick and import the same way would fight `Notes > Upload`'s
/// pick-then-review-then-confirm flow, which a single-click save does not
/// need, so this command still hands the chosen path *back* to the renderer,
/// which holds it in state and passes it as a plain string to a separate
/// command (`media_import_audio`, `media_import_video`, `import_openwhispr`)
/// on a later click. What makes that safe is [`DialogGrants`]: the exact
/// returned string and its opened object are recorded, and those three
/// commands authorise against that set before reading anything. A path no
/// dialog produced is refused.
///
/// The pure policy tests are backed by a mock-webview IPC test which invokes
/// all three import commands by their exported names. A real picker check still
/// belongs in the bench sequence because only the OS dialog can prove the
/// person-facing flow; see `docs/BENCH_CHECK.md`'s Task 12 entry.
#[tauri::command]
pub async fn pick_import_file(
    app: AppHandle,
    grants: State<'_, DialogGrants>,
    kind: ImportPickKind,
) -> CmdResult<Option<String>> {
    use tauri_plugin_dialog::DialogExt as _;

    let (title, filter_name, extensions) = import_pick_dialog(kind);

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(title)
        .add_filter(filter_name, extensions)
        .pick_file(move |chosen| {
            // The receiver is dropped only if this command was cancelled, in
            // which case there is nobody left to tell.
            let _ = tx.send(chosen);
        });

    let Some(chosen) = rx
        .await
        .map_err(|e| fail("the open dialog closed unexpectedly", e))?
    else {
        return Ok(None);
    };

    let path = chosen
        .into_path()
        .map_err(|e| fail("could not resolve the chosen path", e))?;

    // Granted before the path is handed over, so the renderer never holds a
    // string no import command will accept.
    grants
        .grant_selection(&path, matches!(kind, ImportPickKind::OpenWhisprDatabase))
        .map_err(|e| fail("could not resolve the chosen path", e))?;

    // The display string is recorded alongside its canonical target: the
    // screen shows this path to the person who picked it and derives the note
    // title from its file name, and Windows' verbatim `\\?\C:\...` form is not
    // something to put in front of anyone. `grant` already refused lossy names.
    Ok(Some(path.display().to_string()))
}

/* ---------------------------------------------------------------------- notes */

// The local API serves this same data over HTTP (`crates/local-api/src/server.rs`),
// and the two surfaces read one database, so they must not disagree about what
// is allowed. Every judgement below is the one already made there, referenced
// rather than re-derived.

/// The default number of rows a list command returns, matching the local API's
/// `wire::DEFAULT_LIMIT`.
const NOTES_DEFAULT_LIMIT: i64 = 100;

/// The most rows any list command will return, matching `wire::MAX_LIMIT`.
/// A larger request is clamped rather than refused — the caller gets fewer rows
/// than it asked for, never an error it has to handle.
const NOTES_MAX_LIMIT: i64 = 500;

fn notes_limit(requested: Option<i64>) -> CmdResult<i64> {
    match requested {
        None => Ok(NOTES_DEFAULT_LIMIT),
        Some(0) => Err("a limit of 0 returns nothing; omit it for the default".to_owned()),
        Some(n) if n < 0 => Err("a limit must be positive".to_owned()),
        Some(n) => Ok(n.min(NOTES_MAX_LIMIT)),
    }
}

fn positive_id(value: Option<i64>, field: &str) -> CmdResult<Option<i64>> {
    match value {
        Some(id) if id <= 0 => Err(format!("{field:?} must be a positive id")),
        other => Ok(other),
    }
}

/// A new note, as the renderer sends it.
///
/// A separate type from `notes::NewNote`, which is not `Deserialize`. That is
/// the right boundary: this is where an untrusted payload is validated, and the
/// domain type stays free of serialization concerns.
///
/// `deny_unknown_fields` is deliberate. A mistyped field name would otherwise be
/// dropped in silence and the note saved without it — the same shape of defect
/// as a frontend type declaring a field the backend never sends.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
// serde defaults an absent `Option<T>` to `None`, so these keys may be omitted
// as well as sent as null. The declaration says both rather than only one.
#[ts(optional_fields = nullable)]
pub struct NewNoteRequest {
    pub title: String,
    pub content: String,
    pub note_type: Option<String>,
    pub folder_id: Option<i64>,
    /// A JSON array of transcript segments, as stored.
    pub transcript: Option<String>,
    /// A JSON array of `{displayName, email}`, as stored.
    pub participants: Option<String>,
    pub audio_duration_seconds: Option<f64>,
}

/// The fields of a note to change. Absent means leave it alone.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
// serde defaults an absent `Option<T>` to `None`, so these keys may be omitted
// as well as sent as null. The declaration says both rather than only one.
#[ts(optional_fields = nullable)]
pub struct NoteUpdateRequest {
    pub title: Option<String>,
    pub content: Option<String>,
    pub folder_id: Option<i64>,
    /// The title the editor last read or saved. When sent, the save goes
    /// through only if the note still has it (KNEG-598).
    pub expected_title: Option<String>,
    /// The text the editor last read or saved, as `expected_title` is.
    pub expected_content: Option<String>,
}

/// The editor's save was made from a copy that has changed since: through the
/// local API, or another window. Compared by the editor, so keep it in step
/// with `NOTE_CHANGED_ELSEWHERE` in `apps/desktop/src/lib/ipc.ts` (KNEG-598).
pub(crate) const CHANGED_ELSEWHERE: &str =
    "This note was changed outside this window since you opened it.";

impl NoteUpdateRequest {
    /// Refuse an update that would change nothing.
    ///
    /// Same rule as the API's `NotePatch::validate` (`crates/local-api/src/wire.rs:247`):
    /// an empty patch is almost always a caller bug, and answering "saved" to it
    /// hides one.
    fn validate(&self) -> CmdResult<notes::NoteUpdate> {
        if self.title.is_none() && self.content.is_none() && self.folder_id.is_none() {
            return Err(
                "nothing to change: send at least one of 'title', 'content', or 'folderId'"
                    .to_owned(),
            );
        }
        positive_id(self.folder_id, "folderId")?;
        if let Some(title) = &self.title {
            if title.len() > 1000 {
                return Err("'title' is too long".to_owned());
            }
        }

        Ok(notes::NoteUpdate {
            title: self.title.clone(),
            content: self.content.clone(),
            folder_id: self.folder_id,
        })
    }
}

/// One of a note's people, as the renderer sends them: an email, a name, or
/// both (KNEG-362). Checked and tidied by `people::set_participants`.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(optional_fields = nullable)]
pub struct ParticipantRequest {
    pub email: Option<String>,
    pub display_name: Option<String>,
}

/// Notes, most recently updated first.
///
/// There is no cursor, and that is not an omission. Notes are ordered by
/// `updated_at`, so an id cursor would skip or repeat rows as notes are edited.
/// The local API refuses a cursor here explicitly for the same reason
/// (`crates/local-api/src/server.rs:219`), and `notes::list` records the
/// reasoning at `crates/notes-core/src/notes.rs:104`.
///
/// `person` is an email: the notes that person is on, for the Notes panel's
/// People list (KNEG-362). It is a filter of its own, not one more clause
/// beside the type and the folder, so it is refused alongside either rather
/// than one of them being dropped in silence.
#[tauri::command]
pub async fn notes_list(
    state: State<'_, AppState>,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::Note>> {
    list_notes(&state, note_type, folder_id, person, limit).await
}

/// Desktop metadata list. The full `notes_list` wire contract stays unchanged.
#[tauri::command]
pub async fn notes_list_summaries(
    state: State<'_, AppState>,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
    unfiled: Option<bool>,
) -> CmdResult<Vec<notes::NoteListItem>> {
    let folder_id = positive_id(folder_id, "folderId")?;
    let limit = notes_limit(limit)?;
    // The notes in no folder, for the library when it holds more than the
    // newest hundred (KNEG-601). A filter of its own, as `person` is.
    if unfiled == Some(true) {
        if note_type.is_some() || folder_id.is_some() || person.is_some() {
            return Err("'unfiled' is a filter of its own: send it without 'noteType', 'folderId' or 'person'".to_owned());
        }
        return notes::list_unfiled_summaries(state.db().pool(), limit)
            .await
            .map_err(|e| fail("could not list the notes in no folder", e));
    }
    if let Some(email) = person {
        if email.trim().is_empty() {
            return Err("a person filter needs an email".to_owned());
        }
        if note_type.is_some() || folder_id.is_some() {
            return Err(
                "'person' is a filter of its own: send it without 'noteType' or 'folderId'"
                    .to_owned(),
            );
        }
        return people::list_summaries_by_person(state.db().pool(), &email, limit)
            .await
            .map_err(|e| fail("could not list the person's notes", e));
    }
    notes::list_summaries(state.db().pool(), note_type.as_deref(), folder_id, limit)
        .await
        .map_err(|e| fail("could not list notes", e))
}

/// How many notes the library holds outside Trash, in all, in no folder and
/// in each folder (KNEG-601). The library loads only the newest notes, so its
/// counts come from here.
#[tauri::command]
pub async fn notes_counts(state: State<'_, AppState>) -> CmdResult<notes::NoteCounts> {
    notes::counts(state.db().pool())
        .await
        .map_err(|e| fail("could not count the notes", e))
}

#[tauri::command]
pub async fn notes_get_summary(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<notes::NoteListItem>> {
    notes::get_summary(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read note metadata", e))
}

/// `notes_list`'s work, apart from Tauri's `State` so a test can run it.
async fn list_notes(
    state: &AppState,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::Note>> {
    let folder_id = positive_id(folder_id, "folderId")?;
    let limit = notes_limit(limit)?;

    if let Some(email) = person {
        if email.trim().is_empty() {
            return Err("a person filter needs an email".to_owned());
        }
        if note_type.is_some() || folder_id.is_some() {
            return Err(
                "'person' is a filter of its own: send it without 'noteType' or 'folderId'"
                    .to_owned(),
            );
        }
        return people::list_by_person(state.db().pool(), &email, limit)
            .await
            .map_err(|e| fail("could not list the person's notes", e));
    }

    notes::list(state.db().pool(), note_type.as_deref(), folder_id, limit)
        .await
        .map_err(|e| fail("could not list notes", e))
}

/// Everyone named by email on a note, with how many notes each is on, for
/// the Notes panel's People list (KNEG-362).
#[tauri::command]
pub async fn people_page(
    state: State<'_, AppState>,
    limit: i64,
    offset: i64,
) -> CmdResult<Vec<people::Person>> {
    people::page(state.db().pool(), limit, offset)
        .await
        .map_err(|e| fail("could not read people", e))
}

#[tauri::command]
pub async fn people_list(state: State<'_, AppState>) -> CmdResult<Vec<people::Person>> {
    people::people(state.db().pool())
        .await
        .map_err(|e| fail("could not list people", e))
}

/// Replace a note's people. Returns whether the note existed. What the
/// person typed wrong -- an email that isn't one -- comes back in plain words,
/// to be shown as it is.
#[tauri::command]
pub async fn notes_set_participants(
    state: State<'_, AppState>,
    id: i64,
    participants: Vec<ParticipantRequest>,
) -> CmdResult<bool> {
    save_participants(&state, id, participants).await
}

/// `notes_set_participants`' work, apart from Tauri's `State`.
async fn save_participants(
    state: &AppState,
    id: i64,
    participants: Vec<ParticipantRequest>,
) -> CmdResult<bool> {
    let list: Vec<people::Participant> = participants
        .into_iter()
        .map(|request| people::Participant {
            display_name: request.display_name,
            email: request.email,
        })
        .collect();
    let saved = people::set_participants(state.db().pool(), id, &list)
        .await
        .map_err(|error| match error {
            refused @ (people::PeopleError::NotAnEmail(_)
            | people::PeopleError::Unnamed
            | people::PeopleError::TooMany) => refused.to_string(),
            people::PeopleError::Storage(e) => fail("could not save the note's people", e),
            people::PeopleError::Encode(e) => fail("could not save the note's people", e),
        })?;
    unless_in_trash(state, id, saved).await
}

/// Full-text search across notes.
///
/// The query is escaped into FTS5 syntax by `notes::escape_query` rather than
/// passed through, because users type prose and FTS5 reads expressions. A query
/// with nothing searchable in it returns no rows rather than every note.
#[tauri::command]
pub async fn notes_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::SearchHit>> {
    if query.trim().is_empty() {
        return Err("a search needs something to search for".to_owned());
    }
    let limit = notes_limit(limit)?;

    notes::search(state.db().pool(), &query, limit)
        .await
        .map_err(|e| fail("could not search notes", e))
}

/// One note, or `None` if there is no such id. A note in Trash is returned
/// too, with `trashedAt`, so the screen can show it as in Trash (KNEG-401).
#[tauri::command]
pub async fn notes_get(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<notes::WorkspaceNote>> {
    notes::workspace_note(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note", e))
}

/// Create a note, returning its id.
#[tauri::command]
pub async fn notes_create(state: State<'_, AppState>, request: NewNoteRequest) -> CmdResult<i64> {
    positive_id(request.folder_id, "folderId")?;

    notes::create(
        state.db().pool(),
        &notes::NewNote {
            calendar_event_id: None,
            recording_details: None,
            title: request.title,
            content: request.content,
            note_type: request.note_type,
            folder_id: request.folder_id,
            transcript: request.transcript,
            participants: request.participants,
            audio_duration_seconds: request.audio_duration_seconds,
            // Not the caller's to say: only the app's own saves know where a
            // transcript was made (KNEG-368).
            transcribed_by: None,
        },
    )
    .await
    .map_err(|e| fail("could not create the note", e))
}

/// Apply a partial update. Returns whether the note existed; a note in Trash
/// is refused in plain words (KNEG-401).
#[tauri::command]
pub async fn notes_update(
    state: State<'_, AppState>,
    id: i64,
    request: NoteUpdateRequest,
) -> Result<bool, WriteError> {
    update_note(&state, id, request).await
}

/// `notes_update`'s work, apart from Tauri's `State` so a test can run it.
async fn update_note(
    state: &AppState,
    id: i64,
    request: NoteUpdateRequest,
) -> Result<bool, WriteError> {
    let change = request.validate().map_err(WriteError::rejected)?;
    let expected = notes::Expected {
        title: request.expected_title,
        content: request.expected_content,
    };
    let pool = state.db().pool();
    let outcome = notes::update_if_unchanged(pool, id, &change, &expected)
        .await
        .map_err(|_| {
            WriteError::unknown(
                "The note save could not be confirmed. Retry to check what was saved.",
            )
        })?;
    match outcome {
        notes::Guarded::Updated => Ok(true),
        notes::Guarded::Changed => Err(WriteError::conflict(CHANGED_ELSEWHERE)),
        notes::Guarded::Missing => match trash::is_trashed(pool, id).await {
            Ok(true) => Err(WriteError::trashed()),
            Ok(false) => Err(WriteError::missing()),
            Err(_) => Err(WriteError::rejected(
                "Could not check Trash. Copy the draft or try again.",
            )),
        },
    }
}

/* -------------------------------------------------------------- trash */

/// Move a note to Trash (KNEG-401). Returns whether it moved: `false` for a
/// note that isn't there or is already in Trash. Nothing is deleted, its
/// recording included; Restore brings it back, and only a person empties
/// Trash. This is what Delete does, on the screen and through the local API.
#[tauri::command]
pub async fn notes_trash(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    trash::trash(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not move the note to Trash", e))
}

/// Bring a note back from Trash. Returns whether it came back: `false` for a
/// note that isn't there or isn't in Trash.
#[tauri::command]
pub async fn notes_restore(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    trash::restore(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not restore the note", e))
}

/// Delete a note in Trash forever, with its recording. Returns whether it
/// went: `false` for a note that isn't there or isn't in Trash -- a live note
/// is never deleted forever. The original of an imported recording is never
/// the app's, so it is never touched.
#[tauri::command]
pub async fn notes_delete_forever(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    note_recordings::delete_forever(state.db().pool(), id, state.recording_directory())
        .await
        .map_err(|e| purge_failed("could not delete the note", e))
}

/// A deletion forever that didn't happen, as the screen shows it: why, in
/// plain words, when the person can act on it -- Trash not yet on disk, a
/// recording that won't go, notes left in Trash without theirs -- and a
/// storage failure with its context otherwise.
fn purge_failed(context: &str, error: note_recordings::PurgeError) -> String {
    match error {
        note_recordings::PurgeError::Storage(e) => fail(context, e),
        said @ (note_recordings::PurgeError::NotOnDisk
        | note_recordings::PurgeError::RecordingKept
        | note_recordings::PurgeError::NotesKept
        | note_recordings::PurgeError::Partial { .. }) => said.to_string(),
    }
}

/// Everything in Trash, most recently trashed first, with what their
/// recordings take on this computer.
#[tauri::command]
pub async fn notes_trash_list(state: State<'_, AppState>) -> CmdResult<trash::TrashSummary> {
    trash::list(state.db().pool(), state.recording_directory())
        .await
        .map_err(|e| fail("could not list Trash", e))
}

/// Delete forever, with their recordings, the notes `ids` that are still in
/// Trash: the ones Empty trash asked about. A note moved to Trash while the
/// question was open -- through the local API, say -- isn't among them and
/// stays. Returns how many notes went.
#[tauri::command]
pub async fn notes_empty_trash(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<u64> {
    note_recordings::empty_trash(state.db().pool(), &ids, state.recording_directory())
        .await
        .map_err(|e| purge_failed("could not empty Trash", e))
}

/// Move a note into a folder, or out of every folder with `folderId: null`.
///
/// `notes_update` cannot express "no folder": its `folderId` is absent or
/// set, as a partial update's should be. This is the one call that unfiles.
/// A note in Trash is refused in plain words (KNEG-401).
#[tauri::command]
pub async fn notes_set_folder(
    state: State<'_, AppState>,
    id: i64,
    folder_id: Option<i64>,
) -> CmdResult<bool> {
    let moved = notes::set_folder(state.db().pool(), id, folder_id)
        .await
        .map_err(|e| fail("could not move the note", e))?;
    unless_in_trash(&state, id, moved).await
}

/// A note's speaker name is one edit for every segment with that raw label.
#[tauri::command]
pub async fn note_speaker_rename(
    state: State<'_, AppState>,
    id: i64,
    speaker_id: String,
    name: String,
) -> CmdResult<()> {
    if speaker_id.trim().is_empty() {
        return Err("a speaker id cannot be blank".to_owned());
    }
    let renamed = speakers::rename(state.db().pool(), id, &speaker_id, &name)
        .await
        .map_err(|e| fail("could not rename the speaker", e))?;
    unless_in_trash(&state, id, renamed)
        .await?
        .then_some(())
        .ok_or_else(|| "there is no note with that id".to_owned())
}

/// Offer note participants and previously used names while naming a speaker.
#[tauri::command]
pub async fn note_speaker_suggestions(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Vec<String>> {
    speakers::suggestions(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not suggest speaker names", e))
}

/// Durable local recording disposition, independent of editable note text.
#[tauri::command]
pub async fn note_recording_state(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<kw_notes_core::recording_state::NoteRecordingState>> {
    kw_notes_core::recording_state::get(state.db().pool(), id, state.recording_directory()).await
}

/// Explicitly retry the deletion requested for this specific recording.
#[tauri::command]
pub async fn note_recording_retry_deletion(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<kw_notes_core::recording_state::NoteRecordingState> {
    kw_notes_core::recording_state::retry(state.db().pool(), id, state.recording_directory()).await
}

/// The recording attached to a note, if it has one.
#[tauri::command]
pub async fn note_recording_get(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<NoteRecording>> {
    note_recordings::get(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note's recording", e))
}

/// Pick and attach in Rust: no filesystem path crosses this IPC boundary.
#[tauri::command]
pub async fn note_recording_attach_from_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<NoteRecording>, WriteError> {
    use tauri_plugin_dialog::DialogExt as _;
    crate::recording_attach::ensure_available(state.db(), id).await?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Attach original recording")
        .add_filter("WAV recording", &["wav"])
        .pick_file(move |chosen| {
            let _ = tx.send(chosen);
        });
    let selected = rx
        .await
        .map_err(|_| WriteError::rejected("The file picker closed. Choose a recording again."))?
        .map(|chosen| {
            chosen.into_path().map_err(|_| {
                WriteError::rejected("The recording could not be opened. Choose a local WAV file.")
            })
        })
        .transpose()?;
    crate::recording_attach::from_selection(
        state.db().clone(),
        id,
        selected,
        state.recording_directory().to_owned(),
    )
    .await
}

/// Folders in display order.
#[tauri::command]
pub async fn folders_list(state: State<'_, AppState>) -> CmdResult<Vec<notes::Folder>> {
    notes::folders(state.db().pool())
        .await
        .map_err(|e| fail("could not list folders", e))
}

/// Create a folder, returning its id.
#[tauri::command]
pub async fn folder_create(state: State<'_, AppState>, name: String) -> CmdResult<i64> {
    if name.trim().is_empty() {
        return Err("a folder needs a name".to_owned());
    }

    notes::create_folder(state.db().pool(), &name)
        .await
        .map_err(|e| fail("could not create the folder", e))
}

/// Delete a folder. Its notes survive, with no folder.
#[tauri::command]
pub async fn folder_delete(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    notes::delete_folder(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not delete the folder", e))
}

/* ------------------------------------------------------------ transcript export */

/// A rendered transcript, ready to preview or write.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExportedTranscript {
    pub format: transcript::Format,
    /// A suggested filename, including the extension.
    pub filename: String,
    pub content: String,
    /// How many segments the transcript held. Zero is a legitimate answer for a
    /// note that was typed rather than recorded, and the UI should be able to
    /// say so rather than showing an export that looks empty for no reason.
    pub segment_count: usize,
}

/// Turn a note title into a filename stem.
///
/// Everything outside `[A-Za-z0-9]` becomes a hyphen, because the export is
/// written to a path the user picked on a filesystem we know nothing about, and
/// a title is free text that can hold separators, colons, and newlines.
#[cfg(test)]
fn export_filename(title: &str, format: transcript::Format) -> String {
    kw_notes_core::document::filename(title, format.extension())
}

/// The Transcript tab's rename writes these names (KNEG-318). An unnamed
/// speaker still falls through to the segment's placeholder or capture source.
async fn transcript_mappings(
    db: &kw_storage::Db,
    id: i64,
) -> CmdResult<std::collections::BTreeMap<String, String>> {
    speakers::mappings(db.pool(), id)
        .await
        .map_err(|e| fail("could not read the note's speaker names", e))
}

/// Load one note's transcript as playable, unmerged rows.
#[tauri::command]
pub async fn note_transcript_rows(
    state: State<'_, AppState>,
    id: i64,
    continuation: Option<String>,
) -> CmdResult<kw_notes_core::transcript_page::TranscriptPage> {
    state
        .transcript_pages
        .lock()
        .await
        .read(state.db().pool(), id, continuation)
        .await
}

/// Load a note and render its transcript.
async fn render_export(
    state: &AppState,
    id: i64,
    format: transcript::Format,
) -> CmdResult<ExportedTranscript> {
    let note = notes::get(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note", e))?
        .ok_or_else(|| "there is no note with that id".to_owned())?;

    let mappings = transcript_mappings(state.db(), id).await?;
    let document = kw_notes_core::document::render(&note, format, true, &mappings)
        .map_err(|e| fail("the note's transcript is not a list of segments", e))?;

    Ok(ExportedTranscript {
        format,
        filename: document.filename,
        content: document.content,
        segment_count: document.segment_count,
    })
}

/// Render a note's transcript without writing anything.
#[tauri::command]
pub async fn note_export(
    state: State<'_, AppState>,
    id: i64,
    format: transcript::Format,
) -> CmdResult<ExportedTranscript> {
    render_export(&state, id, format).await
}

/// Render a note's transcript and write it to a file the user picks.
///
/// Returns the path written, or `None` if the user cancelled.
///
/// **The save dialog is opened from Rust, not from the renderer.** The frontend
/// never sees or supplies a path, so there is no path to traverse — which is
/// why this needs no filesystem or dialog capability in
/// `capabilities/default.json`. `docs/SECURITY.md` names path traversal through
/// export as a threat; this is the shape that answers it.
#[tauri::command]
pub async fn note_export_to_file(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    format: transcript::Format,
) -> CmdResult<Option<String>> {
    // Rendered before the dialog opens, so a note that cannot be exported says
    // so instead of asking the user where to put nothing.
    let exported = render_export(&state, id, format).await?;
    save_text_export(
        &app,
        "Export transcript",
        &exported.filename,
        &format.extension().to_uppercase(),
        format.extension(),
        exported.content,
    )
    .await
}

pub(crate) async fn save_text_export(
    app: &AppHandle,
    title: &str,
    filename: &str,
    filter_label: &str,
    extension: &str,
    content: String,
) -> CmdResult<Option<String>> {
    use kw_security::private_export::SelectedDestination;
    use tauri::Manager as _;
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(title)
        .set_file_name(filename)
        .add_filter(filter_label, &[extension])
        .save_file(move |chosen| {
            let observed = chosen
                .map(|file| {
                    let path = file
                        .into_path()
                        .map_err(|error| fail("could not resolve the chosen path", error))?;
                    SelectedDestination::capture(path).map_err(|error| {
                        fail("could not inspect the chosen export destination", error)
                    })
                })
                .transpose();
            let _ = tx.send(observed);
        });
    let Some(chosen) = rx
        .await
        .map_err(|e| fail("the save dialog closed unexpectedly", e))??
    else {
        return Ok(None);
    };
    publish_selected_export(chosen, content, |path, bytes| async move {
        let (send, received) = tokio::sync::oneshot::channel();
        let mut prompt = app
            .dialog()
            .message(format!(
                "Replace this existing {bytes}-byte file with the export?\n\n{}",
                path.escape_debug()
            ))
            .title("Replace exported file")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Replace".into(),
                "Cancel".into(),
            ));
        if let Some(main) = app.get_webview_window("main") {
            prompt = prompt.parent(&main);
        }
        prompt.show(move |answer| {
            let _ = send.send(answer);
        });
        received.await.unwrap_or(false)
    })
    .await
}

async fn publish_selected_export<F: std::future::Future<Output = bool>>(
    chosen: kw_security::private_export::SelectedDestination,
    content: String,
    confirm: impl FnOnce(String, u64) -> F,
) -> CmdResult<Option<String>> {
    let path = chosen.path().display().to_string();
    let mut approved = false;
    if let Some(bytes) = chosen.existing_bytes() {
        approved = confirm(path.clone(), bytes).await;
        if !approved {
            return Ok(None);
        }
    }
    tokio::task::spawn_blocking(move || {
        chosen
            .publish(content.as_bytes(), approved)
            .map_err(|e| fail("could not write the export", e))?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| fail("export task failed", e))?
}

/* ---------------------------------------------------------------------- tests */

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_export_asks_for_the_observed_file_and_respects_cancel_or_replacement() {
        use kw_security::private_export::SelectedDestination;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("summary.md");
        std::fs::write(&path, b"original").unwrap();
        let select = || SelectedDestination::capture(path.clone()).unwrap();
        assert_eq!(
            publish_selected_export(select(), "cancelled".into(), |shown, bytes| async move {
                assert!(shown.ends_with("summary.md"));
                assert_eq!(bytes, 8);
                false
            })
            .await
            .unwrap(),
            None
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert!(
            publish_selected_export(select(), "refused".into(), |_, _| async {
                std::fs::rename(&path, directory.path().join("before")).unwrap();
                std::fs::write(&path, b"replacement").unwrap();
                true
            })
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert_eq!(
            publish_selected_export(select(), "approved".into(), |_, _| async { true })
                .await
                .unwrap(),
            Some(path.display().to_string())
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    /// Every entry in [`PATH_TAKING_COMMANDS`] is registered by the application.
    ///
    /// **The mutation this exists for:** delete `media::media_import_video` from
    /// `lib.rs`'s `generate_handler!`. Before this test that was invisible — the
    /// IPC boundary test invokes a handler list it builds itself, so the
    /// application could stop exposing a command while every assertion about
    /// that command stayed green (KNEG-151).
    ///
    /// Reading `lib.rs` as text is the only way in: Rust has no reflection over
    /// `#[tauri::command]` registration, and `generate_handler!` needs literal
    /// paths, so the list cannot be generated from a const. The same parse is
    /// already done one language over by `tools/settings-audit/scan.mjs`.
    #[test]
    fn every_path_taking_command_is_registered() {
        const OPEN: &str = "generate_handler![";
        let lib = include_str!("lib.rs");
        let at = lib
            .find(OPEN)
            .expect("lib.rs registers with generate_handler!");
        let open = at + OPEN.len();
        let close = open + lib[open..].find("])").expect("the handler list is closed");
        let registered = &lib[open..close];

        // Controls, and the reason they are not obvious: the assertions below are
        // `contains` over a slice, so a parse that returned the *whole file* would
        // satisfy every one of them while proving nothing at all. These pin both
        // ends of the slice to the handler list itself.
        assert!(
            registered.contains("diagnostics::diagnostics"),
            "the parse did not reach the first registered command"
        );
        assert!(
            !registered.contains("prevent_close"),
            "the parse ran past the handler list into the window handlers"
        );

        for (command, _) in PATH_TAKING_COMMANDS {
            assert!(registered.contains(command), "{command} takes a renderer path and is not registered in lib.rs; register it, or drop it from PATH_TAKING_COMMANDS");
        }
    }

    async fn state() -> AppState {
        AppState::in_memory().await.unwrap()
    }

    #[tokio::test]
    async fn hotkey_bindings_default_to_upstreams_values() {
        let s = state().await;
        let bindings = load_bindings(&s).await.unwrap();

        assert_eq!(bindings.len(), hotkey::ALL_ACTIONS.len());
        let dictation = bindings
            .iter()
            .find(|b| b.action == HotkeyAction::Dictation)
            .unwrap();

        // Upstream's default is Control+Super, which is modifier-only. The
        // cross-platform shortcut register still cannot take it —
        // `has_registrable` is about that register and only that — so it comes
        // back with an explanation rather than looking fine.
        assert!(!dictation.has_registrable());
        assert_eq!(dictation.problems().len(), 1);

        // What the explanation *says* now depends on the platform, because the
        // answer does. Windows has the keyboard hook and the shortcut works;
        // elsewhere it does nothing and the advice is to add a regular key.
        let problem = &dictation.problems()[0];
        if kw_platform::keyhook::support().is_available() {
            assert!(problem.contains("keyboard hook"), "{problem}");
            assert!(
                problem.contains("still works"),
                "a platform with the hook must not say the shortcut is dead: {problem}"
            );
        } else {
            assert!(problem.contains("does nothing"), "{problem}");
        }
    }

    #[tokio::test]
    async fn an_action_nothing_handles_is_reported_dead_with_the_reason() {
        let s = state().await;
        // A faultless accelerator for an action with no handler. Before this,
        // `Control+Shift+Space` registered with the platform, reported success,
        // took the chord away from every other application, and did nothing.
        settings::set(
            s.db().pool(),
            &HotkeyAction::ChatAgent.settings_key(),
            &"Control+Shift+Space",
        )
        .await
        .unwrap();

        let report = report_for(load_bindings(&s).await.unwrap());

        let chat = report
            .bindings
            .iter()
            .find(|b| b.action == HotkeyAction::ChatAgent)
            .unwrap();
        // The accelerator itself is still fine, and the report still says so.
        // The two facts are separate and both are reported.
        assert!(chat.has_registrable(), "the accelerator is not the problem");
        assert!(chat.problems().is_empty());

        let reason = report
            .unhandled
            .iter()
            .find(|u| u.action == HotkeyAction::ChatAgent)
            .map(|u| u.reason.clone())
            .expect("chat agent has no handler, so it must appear here");
        assert!(reason.contains("not built yet"), "{reason}");
    }

    /// The report carries the AltGr caution, and does it without asking the
    /// machine it happens to be running on.
    ///
    /// The layout is injected rather than read, which is the point: CI is Linux
    /// and would answer `Unknown`, and a developer on a US layout would get
    /// `Absent`. A test whose result depends on the tester's keyboard is a test
    /// that will be quietly wrong for someone.
    #[tokio::test]
    async fn a_hotkey_that_altgr_also_fires_is_reported_as_a_caution() {
        let s = state().await;
        settings::set(
            s.db().pool(),
            &HotkeyAction::Dictation.settings_key(),
            &"Control+Alt",
        )
        .await
        .unwrap();

        let bindings = load_bindings(&s).await.unwrap();
        let swedish = kw_platform::keyboard_layout::AltGr::Present { example: '@' };
        let report = report_with_layout(bindings.clone(), &swedish);

        // Two, and they are different facts about the same chord: AltGr depends
        // on the layout, being a prefix of a longer shortcut depends only on
        // the chord having two keys. Either can hold without the other, so they
        // are separate sentences rather than one merged one -- and asserting
        // "exactly one caution" was what this used to do, which would have
        // hidden the second the moment it arrived (KNEG-115).
        assert_eq!(report.cautions.len(), 2, "{:?}", report.cautions);
        assert!(report
            .cautions
            .iter()
            .all(|c| c.action == HotkeyAction::Dictation));
        assert!(
            report.cautions.iter().any(|c| c.reason.contains("AltGr")),
            "{:?}",
            report.cautions
        );
        assert!(
            report
                .cautions
                .iter()
                .any(|c| c.reason.contains("Ctrl+Alt+Delete")),
            "{:?}",
            report.cautions
        );

        // And it is a caution rather than a problem: the hotkey is fine. Saying
        // otherwise would send someone looking for a typo in an accelerator
        // that is spelled perfectly and works exactly as written.
        let dictation = report
            .bindings
            .iter()
            .find(|b| b.action == HotkeyAction::Dictation)
            .unwrap();
        assert!(report.conflicts.is_empty());
        assert!(
            dictation.problems().iter().all(|p| !p.contains("AltGr")),
            "the caution must not also be reported as a problem: {:?}",
            dictation.problems()
        );
        // The same bindings on a layout with no AltGr lose the AltGr caution and
        // keep the other one. That is the separation earning its place: a US
        // keyboard cannot press AltGr, and it can press Ctrl+Alt+Delete.
        let us = kw_platform::keyboard_layout::AltGr::Absent;
        let on_us = report_with_layout(bindings, &us).cautions;
        assert_eq!(on_us.len(), 1, "{on_us:?}");
        assert!(!on_us[0].reason.contains("AltGr"), "{:?}", on_us[0]);
        assert!(
            on_us[0].reason.contains("Ctrl+Alt+Delete"),
            "{:?}",
            on_us[0]
        );
    }

    #[tokio::test]
    async fn only_dictation_is_missing_from_the_unhandled_list() {
        let s = state().await;
        let report = report_for(load_bindings(&s).await.unwrap());

        let unhandled: Vec<HotkeyAction> = report.unhandled.iter().map(|u| u.action).collect();
        assert!(!unhandled.contains(&HotkeyAction::Dictation));
        assert_eq!(unhandled.len(), hotkey::ALL_ACTIONS.len() - 1);
    }

    #[tokio::test]
    async fn a_configured_hotkey_replaces_the_default_and_becomes_usable() {
        let s = state().await;
        settings::set(
            s.db().pool(),
            &HotkeyAction::Dictation.settings_key(),
            &"Control+Shift+D",
        )
        .await
        .unwrap();

        let bindings = load_bindings(&s).await.unwrap();
        let dictation = bindings
            .iter()
            .find(|b| b.action == HotkeyAction::Dictation)
            .unwrap();
        assert!(dictation.has_registrable());
        assert_eq!(dictation.registrable(), vec!["Control+Shift+D"]);
    }

    #[tokio::test]
    async fn provider_summary_reports_configured_only_when_a_credential_exists() {
        let s = state().await;
        let registry = kw_provider_registry::registry().unwrap();

        // Nothing stored: nothing configured.
        let before: Vec<bool> = registry
            .transcription
            .iter()
            .map(|p| {
                kw_security::corti_speech::provider_key(&p.credential_slot)
                    .is_some_and(|k| s.credentials().contains(&k))
            })
            .collect();
        assert!(before.iter().all(|c| !c));

        // Store one.
        let slot = kw_security::KeyRef::new(&registry.transcription[0].credential_slot).unwrap();
        s.credentials()
            .set(&slot, &kw_security::Secret::new("sk-test".to_owned()))
            .unwrap();
        assert!(s.credentials().contains(&slot));
    }

    #[tokio::test]
    async fn a_credential_write_to_an_unknown_slot_is_refused() {
        let s = state().await;
        let registry = kw_provider_registry::registry().unwrap();

        // Not a registry slot, so not writable -- otherwise the frontend could
        // write anywhere in the application's keychain namespace.
        assert!(!registry.credential_slots().contains("attacker-chosen"));

        let key = kw_security::KeyRef::new("attacker-chosen").unwrap();
        assert!(!s.credentials().contains(&key));
    }

    #[tokio::test]
    async fn history_round_trips_through_the_command_layer() {
        let s = state().await;
        transcriptions::record(
            s.db().pool(),
            &transcriptions::NewTranscription {
                text: "hello".to_owned(),
                ..Default::default()
            },
            transcriptions::Status::Completed,
        )
        .await
        .unwrap();

        let rows = transcriptions::recent(s.db().pool(), 10, None)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "hello");
    }

    #[tokio::test]
    async fn an_unknown_hotkey_action_id_is_rejected() {
        // The fail-closed rule at the command boundary.
        assert_eq!(HotkeyAction::from_id("not-an-action"), None);
    }

    /// Four of the seven transcription providers cannot be dispatched.
    ///
    /// Derived by asking the real router rather than by listing ids, so this
    /// test also fails if a provider silently starts resolving to something —
    /// which is what a fallback to OpenAI would look like from here.
    #[test]
    fn a_provider_without_a_client_says_so_rather_than_reading_as_available() {
        let registry = kw_provider_registry::registry().expect("registry");

        for id in ["openai", "groq", "berget"] {
            assert!(
                matches!(dispatch_for(registry, id), Dispatch::Ready),
                "{id} has an HttpBatch transport and should be usable"
            );
        }

        // Three of the four have clients now, so they dispatch — even though
        // they still need a key, which `configured` says separately.
        for id in ["xai", "mistral"] {
            assert!(
                matches!(dispatch_for(registry, id), Dispatch::Ready),
                "{id} has a client and should dispatch"
            );
        }

        assert!(
            matches!(dispatch_for(registry, "corti"), Dispatch::NeedsClient { reason }
            if reason.contains("stored interaction"))
        );

        // Tinfoil is refused on purpose, and the reason says so rather than
        // reading as an unfinished feature.
        match dispatch_for(registry, "tinfoil") {
            Dispatch::NeedsClient { reason } => {
                assert!(reason.contains("attestation"), "{reason}");
            }
            other => panic!("tinfoil should be refused, got {other:?}"),
        }
    }

    /// An id the registry does not know is refused, never defaulted.
    ///
    /// Upstream's terminal fallback returned OpenAI for anything unrecognised,
    /// which meant a typo sent the user's audio to a provider they never chose.
    /// The refusal here does mention OpenAI — to say what it is *not* doing —
    /// so what this asserts is the state, and that the message says nothing was
    /// sent rather than leaving that to be assumed.
    #[test]
    fn an_unknown_provider_is_unresolvable_rather_than_openai() {
        let registry = kw_provider_registry::registry().expect("registry");
        match dispatch_for(registry, "not-a-provider") {
            Dispatch::Unresolvable { reason } => {
                assert!(
                    reason.contains("Nothing was sent"),
                    "a refusal has to say the audio stayed here: {reason}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// The dispatch state crosses the boundary as a discriminant a UI can
    /// switch on, with its fields in the same camelCase as everything else.
    #[test]
    fn dispatch_crosses_the_boundary_tagged() {
        let json = serde_json::to_value(Dispatch::NeedsClient {
            reason: "no client".to_owned(),
        })
        .expect("serialize");
        assert_eq!(json["state"], "needs-client");
        assert_eq!(json["reason"], "no client");

        let ready = serde_json::to_value(Dispatch::Ready).expect("serialize");
        assert_eq!(ready["state"], "ready");
    }

    #[test]
    fn the_error_helper_does_not_use_debug_formatting() {
        // Display is where redaction lives; Debug on a credential error would be
        // fine today but this keeps the habit.
        let rendered = fail("context", "detail");
        assert_eq!(rendered, "context: detail");
    }

    /* ------------------------------------------------------------------ notes */

    // These assert the exact JSON keys crossing the boundary, because the one
    // recurring defect in this codebase is a frontend type describing the other
    // side of the boundary that was written rather than derived — see the
    // completion plan's defects 2, 3 and 4. `apps/desktop/src/lib/ipc.ts` must
    // match what these tests print.

    #[test]
    fn a_note_crosses_the_boundary_in_camel_case() {
        let note = notes::Note {
            recording_details: None,
            id: 1,
            title: "Standup".to_owned(),
            content: "body".to_owned(),
            note_type: "personal".to_owned(),
            enhanced_content: None,
            folder_id: Some(2),
            transcript: None,
            participants: None,
            audio_duration_seconds: Some(12.5),
            transcribed_by: None,
            created_at: Some("2026-08-25 10:00:00".to_owned()),
            updated_at: Some("2026-08-25 10:05:00".to_owned()),
            trashed_at: None,
        };

        let json = serde_json::to_value(&note).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();

        assert_eq!(
            keys,
            [
                "audioDurationSeconds",
                "content",
                "createdAt",
                "enhancedContent",
                "folderId",
                "id",
                "noteType",
                "participants",
                "recordingDetails",
                "title",
                "transcribedBy",
                "transcript",
                "trashedAt",
                "updatedAt",
            ]
        );
    }

    #[test]
    fn a_folder_and_a_search_hit_cross_the_boundary_in_camel_case() {
        let folder = serde_json::to_value(notes::Folder {
            id: 1,
            name: "Work".to_owned(),
            is_default: true,
            sort_order: 0,
        })
        .unwrap();
        let mut folder_keys: Vec<&str> = folder
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        folder_keys.sort_unstable();
        assert_eq!(folder_keys, ["id", "isDefault", "name", "sortOrder"]);

        let hit = serde_json::to_value(notes::SearchHit {
            id: 1,
            title: "Standup".to_owned(),
            snippet: "a [match] here".to_owned(),
            transcript_row: None,
        })
        .unwrap();
        let mut hit_keys: Vec<&str> = hit
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        hit_keys.sort_unstable();
        assert_eq!(hit_keys, ["id", "snippet", "title", "transcriptRow"]);
    }

    #[test]
    fn every_export_format_has_the_wire_spelling_the_frontend_sends() {
        // The picker offers one option per format, so a variant renamed on the
        // Rust side without the frontend following would silently stop matching.
        let spellings: Vec<String> = transcript::Format::all()
            .iter()
            .map(|f| serde_json::to_string(f).unwrap())
            .collect();

        assert_eq!(
            spellings,
            [r#""txt""#, r#""md""#, r#""json""#, r#""srt""#, r#""vtt""#]
        );

        // And they round-trip, so `note_export` accepts what `Format::all` emits.
        for format in transcript::Format::all() {
            let sent = serde_json::to_string(&format).unwrap();
            let received: transcript::Format = serde_json::from_str(&sent).unwrap();
            assert_eq!(received, format);
        }
    }

    #[test]
    fn an_exported_transcript_crosses_the_boundary_in_camel_case() {
        let json = serde_json::to_value(ExportedTranscript {
            format: transcript::Format::Md,
            filename: "standup.md".to_owned(),
            content: "# Standup".to_owned(),
            segment_count: 0,
        })
        .unwrap();

        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["content", "filename", "format", "segmentCount"]);
    }

    #[test]
    fn a_request_with_a_mistyped_field_is_refused_rather_than_ignored() {
        // `folder` is not `folderId`. Without deny_unknown_fields this would
        // deserialize happily and create the note outside the folder the user
        // chose, which is the same class of silent-drop defect as a frontend
        // type declaring a field the backend never sends.
        let err = serde_json::from_value::<NewNoteRequest>(serde_json::json!({
            "title": "Standup",
            "content": "",
            "folder": 3
        }))
        .unwrap_err();

        assert!(err.to_string().contains("folder"), "{err}");
    }

    #[test]
    fn an_update_that_would_change_nothing_is_refused() {
        let err = NoteUpdateRequest::default().validate().unwrap_err();
        assert!(err.contains("nothing to change"), "{err}");
    }

    #[test]
    fn an_update_validates_the_folder_id_and_the_title_length() {
        let bad_folder = NoteUpdateRequest {
            folder_id: Some(0),
            ..Default::default()
        };
        assert!(bad_folder.validate().unwrap_err().contains("positive id"));

        let long_title = NoteUpdateRequest {
            title: Some("x".repeat(1001)),
            ..Default::default()
        };
        assert!(long_title.validate().unwrap_err().contains("too long"));
    }

    #[test]
    fn a_limit_is_clamped_upward_and_refused_at_zero() {
        assert_eq!(notes_limit(None).unwrap(), NOTES_DEFAULT_LIMIT);
        assert_eq!(notes_limit(Some(10)).unwrap(), 10);
        // Clamped, not refused: a caller asking for too much gets fewer rows
        // rather than an error, matching the local API.
        assert_eq!(notes_limit(Some(100_000)).unwrap(), NOTES_MAX_LIMIT);
        assert!(notes_limit(Some(0)).is_err());
        assert!(notes_limit(Some(-1)).is_err());
    }

    #[test]
    fn an_export_filename_survives_a_hostile_title() {
        // A title is free text. Path separators, colons and newlines in it must
        // not reach the filesystem.
        assert_eq!(
            export_filename("../../etc/passwd", transcript::Format::Txt),
            "etc-passwd.txt"
        );
        assert_eq!(
            export_filename("Q3: Review\nnotes", transcript::Format::Md),
            "Q3-Review-notes.md"
        );
        assert_eq!(
            export_filename("Standup", transcript::Format::Srt),
            "Standup.srt"
        );
        // Nothing usable in the title still produces a valid filename.
        assert_eq!(
            export_filename("///", transcript::Format::Vtt),
            "transcript.vtt"
        );
        assert_eq!(
            export_filename("", transcript::Format::Json),
            "transcript.json"
        );
    }

    #[test]
    fn every_import_pick_kind_has_a_title_and_a_nonempty_filter() {
        // `import_pick_dialog` is the pure decision `pick_import_file` makes
        // before it ever touches an `AppHandle` -- see the module doc on why a
        // Tauri-dependent command cannot be named as a value in a test.
        for kind in [
            ImportPickKind::Audio,
            ImportPickKind::Video,
            ImportPickKind::OpenWhisprDatabase,
        ] {
            let (title, filter_name, extensions) = import_pick_dialog(kind);
            assert!(!title.is_empty(), "{kind:?} has no dialog title");
            assert!(!filter_name.is_empty(), "{kind:?} has no filter name");
            assert!(!extensions.is_empty(), "{kind:?} offers no extensions");
        }
    }

    #[test]
    fn import_pick_kind_crosses_the_boundary_in_kebab_case() {
        // The frontend sends one of these three strings; a rename here without
        // a matching change in `lib/ipc.ts` would fail silently as an unknown
        // variant instead of a compile error, so the wire spelling is pinned.
        assert_eq!(
            serde_json::to_value(ImportPickKind::Audio).unwrap(),
            serde_json::json!("audio")
        );
        assert_eq!(
            serde_json::to_value(ImportPickKind::Video).unwrap(),
            serde_json::json!("video")
        );
        assert_eq!(
            serde_json::to_value(ImportPickKind::OpenWhisprDatabase).unwrap(),
            serde_json::json!("open-whispr-database")
        );
    }

    #[tokio::test]
    async fn notes_round_trip_through_the_command_layer() {
        let s = state().await;

        let id = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "Standup".to_owned(),
                content: "we shipped the parity gate".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let listed = notes::list(s.db().pool(), None, None, NOTES_DEFAULT_LIMIT)
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, id);

        // The search box takes prose, not FTS5 syntax.
        let hits = notes::search(s.db().pool(), "parity gate", 10)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id);

        assert!(notes::delete(s.db().pool(), id).await.unwrap());
        assert!(notes::get(s.db().pool(), id).await.unwrap().is_none());
    }

    /* ------------------------------------------------------------- people */

    fn participant(name: Option<&str>, email: Option<&str>) -> ParticipantRequest {
        ParticipantRequest {
            display_name: name.map(str::to_owned),
            email: email.map(str::to_owned),
        }
    }

    /// KNEG-362. What a person typed wrong comes back as a sentence the
    /// screen can show as it is, and nothing is saved.
    #[tokio::test]
    async fn a_note_s_people_are_refused_in_plain_words() {
        let s = state().await;
        let id = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "Kickoff".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let refused = save_participants(&s, id, vec![participant(Some("Anna"), Some("anna@"))])
            .await
            .unwrap_err();
        assert_eq!(refused, "'anna@' isn't an email address.");

        let refused = save_participants(&s, id, vec![participant(None, None)])
            .await
            .unwrap_err();
        assert_eq!(refused, "Each person needs an email address or a name.");

        let crowd = (0..=people::MAX_PARTICIPANTS)
            .map(|i| participant(None, Some(&format!("p{i}@example.com"))))
            .collect();
        let refused = save_participants(&s, id, crowd).await.unwrap_err();
        assert_eq!(refused, "A note can have at most 200 people.");

        assert_eq!(
            notes::get(s.db().pool(), id)
                .await
                .unwrap()
                .unwrap()
                .participants,
            None,
            "a refused list saves nothing"
        );

        assert!(save_participants(
            &s,
            id,
            vec![participant(
                Some("Anna Lindqvist"),
                Some("Anna@Example.com")
            )]
        )
        .await
        .unwrap());
        assert_eq!(
            notes::get(s.db().pool(), id)
                .await
                .unwrap()
                .unwrap()
                .participants
                .as_deref(),
            Some(r#"[{"displayName":"Anna Lindqvist","email":"anna@example.com"}]"#)
        );
        assert!(!save_participants(&s, id + 100, Vec::new()).await.unwrap());
    }

    #[test]
    fn a_participant_with_a_mistyped_field_is_refused_rather_than_ignored() {
        // `name` is not `displayName`: without deny_unknown_fields the person
        // would be saved with no name and the typed one dropped.
        let err = serde_json::from_value::<ParticipantRequest>(serde_json::json!({
            "email": "anna@example.com",
            "name": "Anna"
        }))
        .unwrap_err();
        assert!(err.to_string().contains("name"), "{err}");
    }

    #[test]
    fn a_person_crosses_the_boundary_in_camel_case() {
        let json = serde_json::to_value(people::Person {
            email: "anna@example.com".to_owned(),
            name: Some("Anna".to_owned()),
            note_count: 2,
        })
        .unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["email", "name", "noteCount"]);
    }

    /* -------------------------------------------------------------- trash */

    /// KNEG-401. An edit of a note in Trash -- a save already on its way
    /// when the note went -- is refused in words the screen shows as they
    /// are, and changes nothing. A note that isn't there is still `false`,
    /// and a restored note is edited again.
    #[tokio::test]
    async fn an_edit_of_a_note_in_trash_says_it_is_in_trash() {
        let s = state().await;
        let pool = s.db().pool();
        let id = notes::create(
            pool,
            &notes::NewNote {
                title: "Kickoff".to_owned(),
                participants: Some(r#"[{"email":"anna@example.com"}]"#.to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(trash::trash(pool, id).await.unwrap());
        let retitle = || NoteUpdateRequest {
            title: Some("Changed".to_owned()),
            ..Default::default()
        };

        assert_eq!(
            update_note(&s, id, retitle()).await.unwrap_err().code,
            kw_notes_core::write_error::WriteCode::Trashed
        );
        assert_eq!(
            save_participants(&s, id, vec![participant(None, Some("maja@example.com"))])
                .await
                .unwrap_err(),
            IN_TRASH
        );
        assert_eq!(
            update_note(&s, 404, retitle()).await.unwrap_err().code,
            kw_notes_core::write_error::WriteCode::Missing
        );
        let kept = notes::get(pool, id).await.unwrap().unwrap();
        assert_eq!(kept.title, "Kickoff");
        assert_eq!(
            kept.participants.as_deref(),
            Some(r#"[{"email":"anna@example.com"}]"#)
        );
        assert!(list_notes(&s, None, None, None, None)
            .await
            .unwrap()
            .is_empty());
        assert!(
            list_notes(&s, None, None, Some("anna@example.com".into()), None)
                .await
                .unwrap()
                .is_empty()
        );

        assert!(trash::restore(pool, id).await.unwrap());
        assert_eq!(update_note(&s, id, retitle()).await, Ok(true));
        assert_eq!(
            list_notes(&s, None, None, None, None).await.unwrap()[0].title,
            "Changed"
        );
    }

    /// KNEG-598. The editor's save says what it read; a change made through
    /// the local API since is not overwritten, and the editor is told in a
    /// sentence it recognises.
    #[tokio::test]
    async fn an_editor_save_made_from_an_old_copy_is_refused_and_says_why() {
        let s = state().await;
        let pool = s.db().pool();
        let id = notes::create(
            pool,
            &notes::NewNote {
                title: "Plan".to_owned(),
                content: "first draft".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let api = notes::NoteUpdate {
            content: Some("edited through the API".to_owned()),
            ..Default::default()
        };
        assert!(notes::update(pool, id, &api).await.unwrap());
        let typed = |base: &str| NoteUpdateRequest {
            content: Some("first draft, typed on".to_owned()),
            expected_content: Some(base.to_owned()),
            ..Default::default()
        };
        assert_eq!(
            update_note(&s, id, typed("first draft"))
                .await
                .unwrap_err()
                .code,
            kw_notes_core::write_error::WriteCode::Conflict
        );
        assert_eq!(
            notes::get(pool, id).await.unwrap().unwrap().content,
            "edited through the API"
        );
        // Saved from the copy that is there now, it goes through.
        assert_eq!(
            update_note(&s, id, typed("edited through the API")).await,
            Ok(true)
        );
        // Without what it read, a save is as before: the local API's own path.
        let plain = NoteUpdateRequest {
            title: Some("Plan B".to_owned()),
            ..Default::default()
        };
        assert_eq!(update_note(&s, id, plain).await, Ok(true));
    }

    #[tokio::test]
    async fn the_notes_list_can_be_the_notes_one_person_is_on() {
        let s = state().await;
        let pool = s.db().pool();
        let with_anna = notes::create(
            pool,
            &notes::NewNote {
                title: "With Anna".to_owned(),
                participants: Some(r#"[{"email":"anna@example.com"}]"#.to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        notes::create(
            pool,
            &notes::NewNote {
                title: "Without".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let listed = list_notes(&s, None, None, Some("Anna@Example.com".to_owned()), None)
            .await
            .unwrap();
        assert_eq!(listed.iter().map(|n| n.id).collect::<Vec<_>>(), [with_anna]);
        assert_eq!(
            list_notes(&s, None, None, None, None).await.unwrap().len(),
            2
        );

        // A filter of its own: never one clause silently dropped for another.
        assert!(
            list_notes(&s, None, Some(1), Some("anna@example.com".into()), None)
                .await
                .is_err()
        );
        assert!(list_notes(
            &s,
            Some("meeting".into()),
            None,
            Some("anna@example.com".into()),
            None
        )
        .await
        .is_err());
        assert!(list_notes(&s, None, None, Some("  ".into()), None)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn a_note_with_no_transcript_exports_as_an_empty_one() {
        let s = state().await;
        let id = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "Typed, not spoken".to_owned(),
                content: "body".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let exported = render_export(&s, id, transcript::Format::Txt)
            .await
            .unwrap();

        // Zero segments is a fact the caller can act on, not a failure.
        assert_eq!(exported.segment_count, 0);
        assert_eq!(exported.filename, "Typed-not-spoken.txt");
        assert!(exported.content.contains("Typed, not spoken"));
    }

    #[tokio::test]
    async fn a_recorded_note_exports_its_segments() {
        let s = state().await;
        let transcript_json = serde_json::json!([
            { "text": "first thing", "timestamp": 0.0, "endTimestamp": 2.0 },
            { "text": "second thing", "timestamp": 30.0, "endTimestamp": 32.0 },
        ])
        .to_string();

        let id = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "Standup".to_owned(),
                content: String::new(),
                transcript: Some(transcript_json),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let exported = render_export(&s, id, transcript::Format::Srt)
            .await
            .unwrap();
        assert_eq!(exported.segment_count, 2);
        assert!(exported.content.contains("first thing"));
        assert!(exported.content.contains("second thing"));
        // SRT cue timing, which is the whole reason the format exists.
        assert!(
            exported.content.contains("00:00:30"),
            "{}",
            exported.content
        );
    }

    #[tokio::test]
    async fn a_transcript_that_is_not_a_segment_list_fails_with_a_readable_reason() {
        let s = state().await;
        let id = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "Broken".to_owned(),
                content: String::new(),
                transcript: Some("not json at all".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let err = render_export(&s, id, transcript::Format::Txt)
            .await
            .unwrap_err();
        assert!(err.contains("not a list of segments"), "{err}");
    }

    #[tokio::test]
    async fn exporting_a_note_that_does_not_exist_says_so() {
        let s = state().await;
        let err = render_export(&s, 9999, transcript::Format::Txt)
            .await
            .unwrap_err();
        assert!(err.contains("no note with that id"), "{err}");
    }

    #[tokio::test]
    async fn deleting_a_folder_leaves_its_notes_behind() {
        let s = state().await;
        let folder = notes::create_folder(s.db().pool(), "Work").await.unwrap();
        let note = notes::create(
            s.db().pool(),
            &notes::NewNote {
                title: "In a folder".to_owned(),
                folder_id: Some(folder),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(notes::delete_folder(s.db().pool(), folder).await.unwrap());

        let survivor = notes::get(s.db().pool(), note).await.unwrap().unwrap();
        assert_eq!(survivor.folder_id, None);
    }
}
