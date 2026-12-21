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

mod shortcuts;
pub use shortcuts::*;
mod history_commands;
pub use history_commands::*;
mod provider_commands;
pub use provider_commands::*;
mod import_dialog;
pub use import_dialog::*;
mod library;
pub use library::*;
mod exports;
pub use exports::*;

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

/// The UI displays a refusal directly and folds technical failures under Details.
#[derive(Debug, Serialize, TS)]
#[serde(tag = "code", content = "message", rename_all = "kebab-case")]
pub enum ActionError {
    Busy(String),
    Failed(String),
}

impl From<String> for ActionError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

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
mod speaker_ipc_tests;
#[cfg(all(test, feature = "tauri-test"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod workflow_ipc_tests;

/* ------------------------------------------------------------------- settings */

/// Read a setting as raw JSON.
///
/// Untyped on purpose: the frontend owns the shape of its own settings, and
/// mirroring every one of them into a Rust struct would be a second source of
/// truth to keep in step. The credential-shaped-key rule still applies, because
/// it is enforced in `kw_storage::settings`.
const HOME_TITLES_HIDDEN_KEY: &str = "privacy.hideHomeTitles";

#[tauri::command]
pub async fn home_titles_hidden(state: State<'_, AppState>) -> CmdResult<bool> {
    settings::get_strict::<bool>(state.db().pool(), HOME_TITLES_HIDDEN_KEY)
        .await
        .map(|hidden| hidden.unwrap_or_default())
        .map_err(|_| "Could not check the Home privacy setting. Titles are hidden.".to_owned())
}

#[tauri::command]
pub async fn home_set_titles_hidden(state: State<'_, AppState>, hidden: bool) -> CmdResult<()> {
    settings::set(state.db().pool(), HOME_TITLES_HIDDEN_KEY, &hidden)
        .await
        .map_err(|_| {
            "Could not save your Home privacy setting. Check Privacy before sharing your screen."
                .to_owned()
        })
}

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
    if matches!(
        key.as_str(),
        crate::processing::LOCAL_ONLY_KEY | crate::meeting::PROVIDER_KEY
    ) {
        return Err("Use Privacy or Meetings to change processing settings.".into());
    }
    if key == HOME_TITLES_HIDDEN_KEY {
        return Err("Use Home or Privacy to change title visibility.".into());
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

/* ---------------------------------------------------------------------- tests */

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;
