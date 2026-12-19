//! Typed meeting notes live in memory and beside the WAV for crash durability.
//!
//! An interrupted meeting's `.notes.md` sidecar can be recovered from the
//! Meetings page with its orphan WAV. It is session data, not a settings key.
//! So is the `.meeting.json` beside it, the name and folder chosen before
//! Start (KNEG-365) and whether the recording is deleted once saved (KNEG-409).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{Runtime, State, WebviewWindow};

use super::MeetingPlan;

/// The notes typed in the meeting panel while a meeting runs.
#[derive(Debug, Default)]
pub struct NotesDraft {
    inner: Mutex<Inner>,
    writes: tokio::sync::Mutex<()>,
    // Only failed or still-unconfirmed copies. Never put this in an event or log.
    pending: Mutex<std::collections::VecDeque<(String, String)>>,
}

#[derive(Debug, Default)]
struct Inner {
    open: bool,
    session: String,
    revision: u64,
    saved: u64,
    markdown: String,
    sidecar: Option<PathBuf>,
}

impl NotesDraft {
    /// Start a fresh session and remove an obsolete sidecar for its WAV name.
    #[cfg(test)]
    pub fn begin(&self, recording: &Path) {
        remove_sidecar(recording);
        self.open_fresh(recording);
    }

    pub(super) fn open_fresh(&self, recording: &Path) {
        let sidecar = sidecar_path(recording);
        if let Ok(mut inner) = self.inner.lock() {
            inner.open = true;
            inner.session = super::calendar_link::session_id(recording).unwrap_or_default();
            inner.revision = 0;
            inner.saved = 0;
            inner.markdown.clear();
            inner.sidecar = Some(sidecar);
        }
    }

    /// A slow disk must never hold up the current draft or the recorder.
    pub(super) fn stage(
        &self,
        session: &str,
        revision: u64,
        markdown: String,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|e| e.to_string())?;
        if !inner.open || inner.session != session {
            return Err("This meeting has ended".into());
        }
        if revision < inner.revision || (revision == inner.revision && inner.markdown != markdown) {
            return Err("A newer edit is already in this meeting".into());
        }
        inner.revision = revision;
        inner.markdown = markdown;
        Ok(())
    }

    #[cfg(test)]
    pub async fn update(&self, markdown: String) -> Result<(), String> {
        let (session, revision) = {
            let inner = self.inner.lock().map_err(|e| e.to_string())?;
            (inner.session.clone(), inner.revision + 1)
        };
        self.stage(&session, revision, markdown)?;
        self.persist(&session, revision, true).await
    }

    async fn persist(&self, session: &str, revision: u64, open: bool) -> Result<(), String> {
        let _guard = self.writes.lock().await;
        let current = |inner: &Inner| {
            inner.session == session && inner.open == open && inner.revision == revision
        };
        let (path, text) = {
            let inner = self.inner.lock().map_err(|e| e.to_string())?;
            if !current(&inner) || inner.saved == revision {
                return Ok(());
            }
            (
                inner
                    .sidecar
                    .clone()
                    .ok_or("Meeting notes path unavailable")?,
                inner.markdown.clone(),
            )
        };
        // A cancelled or superseded write can only leave an uncommitted temp file.
        let temp = tokio::task::spawn_blocking(move || prepare_sidecar(&path, text.as_bytes()))
            .await
            .map_err(|e| e.to_string())??;
        let mut inner = self.inner.lock().map_err(|e| e.to_string())?;
        if current(&inner) {
            temp.persist(
                inner
                    .sidecar
                    .as_ref()
                    .ok_or("Meeting notes path unavailable")?,
            )
            .map_err(|e| e.to_string())?;
            inner.saved = revision;
        }
        Ok(())
    }

    /// Read the current session text, or an empty string when closed.
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.inner
            .lock()
            .ok()
            .filter(|inner| inner.open)
            .map(|inner| inner.markdown.clone())
            .unwrap_or_default()
    }

    pub fn take(&self) -> String {
        match self.inner.lock() {
            Ok(mut inner) if inner.open => {
                inner.open = false;
                if inner.saved != inner.revision && !inner.markdown.trim().is_empty() {
                    if let Ok(mut pending) = self.pending.lock() {
                        pending.push_back((inner.session.clone(), inner.markdown.clone()));
                    }
                }
                inner.markdown.clone()
            }
            _ => String::new(),
        }
    }

    /// Writing a discard receipt may fail (for example on a full disk).
    /// Keep the exact revision and resume the editor in that case.
    pub(super) fn resume(&self, path: &Path) {
        if let Ok(mut inner) = self.inner.lock() {
            if inner.sidecar.as_deref() == Some(sidecar_path(path).as_path()) {
                inner.open = true;
                self.settled(path);
            }
        }
    }

    pub(super) fn pending(&self, dismiss: Option<&str>) -> Option<(String, String)> {
        let mut pending = self.pending.lock().ok()?;
        pending.retain(|(session, _)| Some(session.as_str()) != dismiss);
        pending.front().cloned()
    }

    pub(super) fn settled(&self, path: &Path) {
        let session = super::calendar_link::session_id(path);
        self.pending(session.as_deref());
    }

    /// The WAV and SQLite save must still finish if a sidecar write stalls.
    pub(super) async fn flush(&self) -> bool {
        let (session, revision) = match self.inner.lock() {
            Ok(inner) if !inner.open => (inner.session.clone(), inner.revision),
            _ => return false,
        };
        let write = self.persist(&session, revision, false);
        let saved = matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), write).await,
            Ok(Ok(()))
        );
        if saved {
            self.pending(Some(&session));
        } else {
            tracing::warn!(
                "Meeting draft backup unavailable. Keeping the last edit in memory until saved."
            );
        }
        if let Ok(mut inner) = self.inner.lock() {
            if !inner.open && inner.session == session {
                inner.markdown.clear();
            }
        }
        saved
    }

    #[cfg(all(test, feature = "tauri-test"))]
    pub(super) async fn hold_writes(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.writes.lock().await
    }
}

/// `x.wav` becomes `x.notes.md` beside the recording.
pub fn sidecar_path(recording: &Path) -> PathBuf {
    recording.with_extension("notes.md")
}

/// `x.wav` becomes `x.meeting.json`: the meeting's plan, its name and folder
/// (KNEG-365) and its delete choice (KNEG-409), beside the recording for the
/// same reason the notes are.
pub fn plan_path(recording: &Path) -> PathBuf {
    recording.with_extension("meeting.json")
}

/// Write the meeting's plan beside its recording: to a temporary file, then
/// renamed over the plan, so a crash mid-write never leaves half of one.
pub fn write_plan(recording: &Path, plan: &MeetingPlan) -> Result<(), String> {
    let target = plan_path(recording);
    let json = serde_json::to_vec(plan).map_err(|e| e.to_string())?;
    write_private_sidecar(&target, &json)
}

use kw_notes_core::recordings::companions::{
    remove_if_present, remove_sidecar_files, sidecar_temp_prefix,
};

fn write_private_sidecar(target: &Path, bytes: &[u8]) -> Result<(), String> {
    prepare_sidecar(target, bytes)?
        .persist(target)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn prepare_sidecar(
    target: &Path,
    bytes: &[u8],
) -> Result<tempfile::NamedTempFile, String> {
    use std::io::Write;
    let parent = target.parent().ok_or("Meeting sidecar has no directory")?;
    let prefix = sidecar_temp_prefix(target).map_err(|e| e.to_string())?;
    let mut file = tempfile::Builder::new()
        .prefix(&prefix)
        .rand_bytes(12)
        .tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    Ok(file)
}

/// The plan beside `recording`, or `None` when there is none to read: a
/// recording made before plans existed, a plan whose write failed, or one
/// that is not a regular file or not a plan, which is also logged.
pub fn read_plan(recording: &Path) -> Option<MeetingPlan> {
    let path = plan_path(recording);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            tracing::warn!(path = %path.display(), "the meeting plan is not a regular file; ignoring it");
            return None;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not inspect the meeting plan");
            return None;
        }
    }
    let read = std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()));
    match read {
        Ok(plan) => Some(plan),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not read the meeting plan; ignoring it");
            None
        }
    }
}

/// `x.wav` becomes `x.unfinished`: an empty file that is there from Start
/// until the meeting ends in any way the application saw -- saved, nothing
/// transcribed, failed, discarded.
///
/// A recording with no note is offered for recovery whatever left it so, and
/// most are left on purpose: a quiet room keeps its recording. This is what
/// tells those from a meeting the application never finished, because it
/// crashed or was closed, so only that one is raised from every screen.
pub fn unfinished_path(recording: &Path) -> PathBuf {
    recording.with_extension("unfinished")
}

/// Mark `recording` as a meeting still running. A failure costs only the
/// notice: the recording is offered under Interrupted either way.
pub fn mark_unfinished(recording: &Path) {
    let mut options = std::fs::File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Err(error) = options
        .write(true)
        .create_new(true)
        .open(unfinished_path(recording))
    {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            return;
        }
        tracing::warn!(%error, "could not mark the meeting as running");
    }
}

/// The meeting ended where the application could see it.
pub fn clear_unfinished(recording: &Path) {
    remove_quietly(&unfinished_path(recording), "running-meeting marker");
}

/// Whether `recording` is of a meeting the application never saw end.
pub fn is_unfinished(recording: &Path) -> bool {
    std::fs::symlink_metadata(unfinished_path(recording)).is_ok_and(|metadata| metadata.is_file())
}

/// Remove the typed notes' sidecar once the notes are safely saved or have
/// nothing in them. The plan stays: see [`remove_sidecars`].
pub fn remove_sidecar(recording: &Path) {
    if let Err(error) = try_remove_sidecar(recording) {
        tracing::warn!(%error, "could not remove meeting notes");
    }
}

/// Remove the typed notes, allowing deletion to stop if they remain on disk.
pub fn try_remove_sidecar(recording: &Path) -> std::io::Result<()> {
    remove_sidecar_files(&sidecar_path(recording))
}

/// Remove both sidecars, the notes and the plan, once the recording no longer
/// needs them: it belongs to a saved note, or it was deleted. Where the
/// recording is left with no note -- offered for recovery -- only
/// [`remove_sidecar`] runs, so the recovered note still gets its name, folder
/// and delete choice.
pub fn remove_sidecars(recording: &Path) {
    remove_sidecar(recording);
    remove_plan(recording);
    clear_unfinished(recording);
}

/// Remove the plan alone: the recording it describes is gone, but the typed
/// notes beside it could not be saved and stay on disk.
pub fn remove_plan(recording: &Path) {
    if let Err(error) = try_remove_plan(recording) {
        tracing::warn!(%error, "could not remove meeting plan");
    }
}

/// Remove the plan, allowing deletion to stop if its meeting details remain.
pub fn try_remove_plan(recording: &Path) -> std::io::Result<()> {
    remove_sidecar_files(&recording.with_extension("languages.json"))?;
    remove_sidecar_files(&plan_path(recording))
}

/// Persist the user's choice before stopping the recorder. Recovery retries the
/// deletion after a crash and never offers a marked recording for transcription.
#[cfg(test)]
pub(super) fn mark_discard(recording: &Path) -> std::io::Result<()> {
    let marker = recording.with_extension("discarding");
    let parent = recording
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing recording directory"))?;
    let file = tempfile::NamedTempFile::new_in(parent)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(marker)
        .map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn discard_pending(recording: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(recording.with_extension("discarding")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn remove_discarded_audio(recording: &Path) -> std::io::Result<()> {
    remove_if_present(recording)?;
    remove_if_present(&recording.with_extension("discarding"))
}

fn remove_quietly(path: &Path, what: &str) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, path = %path.display(), "could not remove the {what}");
        }
    }
}

// The WebView dispatches this fast in-memory update synchronously. A later
// Stop cannot overtake it when Tokio is busy with other commands.
#[tauri::command]
pub fn meeting_notes_stage<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, super::indicator::Panel>,
    document_id: String,
    draft: State<'_, Arc<NotesDraft>>,
    markdown: String,
    session_id: String,
    revision: u64,
) -> Result<(), String> {
    panel.check(window.label(), &document_id)?;
    draft.stage(&session_id, revision, markdown)
}

#[tauri::command]
pub async fn meeting_notes_update<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, super::indicator::Panel>,
    document_id: String,
    draft: State<'_, Arc<NotesDraft>>,
    markdown: String,
    session_id: String,
    revision: u64,
) -> Result<(), String> {
    panel.check(window.label(), &document_id)?;
    draft.stage(&session_id, revision, markdown)?;
    draft.persist(&session_id, revision, true).await
}

#[tauri::command]
pub fn meeting_pending_draft<R: Runtime>(
    window: WebviewWindow<R>,
    draft: State<'_, Arc<NotesDraft>>,
    dismiss: Option<String>,
) -> Result<Option<(String, String)>, String> {
    if window.label() != "main" {
        return Err("Only the main window can recover meeting drafts".into());
    }
    Ok(draft.pending(dismiss.as_deref()))
}

#[tauri::command]
pub async fn meeting_notes_get<R: Runtime>(
    window: WebviewWindow<R>,
    panel: State<'_, super::indicator::Panel>,
    document_id: String,
    draft: State<'_, Arc<NotesDraft>>,
    session_id: String,
) -> Result<String, String> {
    panel.check(window.label(), &document_id)?;
    let inner = draft.inner.lock().map_err(|e| e.to_string())?;
    if !inner.open || inner.session != session_id {
        return Err("The meeting changed. Refresh your notes.".into());
    }
    Ok(inner.markdown.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_discard_reopens_only_the_frozen_session() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("first.wav");
        let draft = NotesDraft::default();
        draft.begin(&wav);
        draft.update("before".to_owned()).await.unwrap();
        assert_eq!(draft.take(), "before");
        draft.resume(&dir.path().join("other.wav"));
        assert!(draft.update("late".to_owned()).await.is_err());
        draft.resume(&wav);
        assert_eq!(draft.text(), "before");
        draft.update("after".to_owned()).await.unwrap();
        assert_eq!(draft.take(), "after");
    }

    #[tokio::test]
    async fn beginning_a_session_clears_text_and_removes_a_stale_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        let sidecar = sidecar_path(&wav);
        let draft = NotesDraft::default();
        draft.begin(&wav);
        draft.update("old".into()).await.unwrap();
        assert!(sidecar.exists());
        draft.begin(&wav);
        assert_eq!(draft.text(), "");
        assert!(!sidecar.exists());
    }

    #[tokio::test]
    async fn updates_require_an_open_meeting_and_are_mirrored_beside_the_wav() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        let draft = NotesDraft::default();
        assert!(draft.update("early".into()).await.is_err());
        draft.begin(&wav);
        draft.update("typed notes".into()).await.unwrap();
        assert_eq!(draft.text(), "typed notes");
        assert_eq!(
            std::fs::read_to_string(sidecar_path(&wav)).unwrap(),
            "typed notes"
        );
        assert_eq!(draft.take(), "typed notes");
        assert_eq!(draft.text(), "");
        assert!(draft.update("late".into()).await.is_err());
    }

    #[tokio::test]
    async fn failed_sidecar_keeps_the_latest_unsaved_revision_across_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("first.wav");
        let draft = NotesDraft::default();
        draft.begin(&recording);
        std::fs::create_dir(sidecar_path(&recording)).unwrap();
        assert!(draft.update("editing".into()).await.is_err());
        draft.stage("first", 3, "last".into()).unwrap();
        assert!(draft.stage("first", 2, "stale".into()).is_err());
        assert_eq!(draft.take(), "last");
        draft.flush().await;
        draft.begin(&dir.path().join("second.wav"));
        assert!(draft.stage("first", 4, "late".into()).is_err());
        assert_eq!(draft.text(), "");
        assert_eq!(
            draft.pending(Some("second")),
            Some(("first".into(), "last".into()))
        );
        assert_eq!(draft.pending(Some("first")), None);
    }

    #[test]
    fn the_sidecar_uses_a_notes_markdown_extension_beside_the_recording() {
        assert_eq!(
            sidecar_path(Path::new("x.wav")),
            PathBuf::from("x.notes.md")
        );
    }

    /// Fallible notes removal accepts an absent file but reports a directory.
    #[test]
    fn trying_to_remove_the_sidecar_reports_whether_it_was_removed() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        let sidecar = sidecar_path(&wav);
        std::fs::write(&sidecar, b"typed").unwrap();
        assert!(try_remove_sidecar(&wav).is_ok());
        assert!(!sidecar.exists());
        assert!(try_remove_sidecar(&wav).is_ok());
        std::fs::create_dir(&sidecar).unwrap();
        assert!(try_remove_sidecar(&wav).is_err());
        assert!(sidecar.is_dir());
    }

    /// Fallible plan removal accepts an absent file but reports a directory.
    #[test]
    fn trying_to_remove_the_plan_reports_whether_it_was_removed() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        let plan = plan_path(&wav);
        std::fs::write(&plan, b"{}").unwrap();
        assert!(try_remove_plan(&wav).is_ok());
        assert!(!plan.exists());
        assert!(try_remove_plan(&wav).is_ok());
        std::fs::create_dir(&plan).unwrap();
        assert!(try_remove_plan(&wav).is_err());
        assert!(plan.is_dir());
    }

    /* ------------------------------------------------------- the plan (KNEG-365) */

    #[test]
    fn the_plan_sits_beside_the_recording_as_meeting_json() {
        assert_eq!(
            plan_path(Path::new("x.wav")),
            PathBuf::from("x.meeting.json")
        );
    }

    #[test]
    fn a_plan_written_beside_the_recording_reads_back_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        let plan = MeetingPlan {
            title: Some("Board review".into()),
            folder_id: Some(3),
            delete_recording: true,
            live_provider_id: Some("openai-realtime".into()),
            calendar: None,
        };
        write_plan(&wav, &plan).unwrap();
        assert_eq!(read_plan(&wav), Some(plan));
        // Replaced, not appended to, and no temporary file left behind.
        write_plan(&wav, &MeetingPlan::default()).unwrap();
        assert_eq!(read_plan(&wav), Some(MeetingPlan::default()));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["x.meeting.json"]);
    }

    #[test]
    fn a_missing_or_unreadable_plan_is_no_plan() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        assert_eq!(read_plan(&wav), None);
        std::fs::write(plan_path(&wav), b"{ not json").unwrap();
        assert_eq!(read_plan(&wav), None);
        std::fs::write(plan_path(&wav), b"[1, 2]").unwrap();
        assert_eq!(read_plan(&wav), None);
    }

    #[test]
    fn a_plan_missing_fields_reads_with_their_defaults() {
        // A plan written before a field existed still reads. One from before
        // KNEG-409 has no delete choice, and reads as keeping the recording.
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        std::fs::write(plan_path(&wav), br#"{"title":"Standup","folderId":4}"#).unwrap();
        assert_eq!(
            read_plan(&wav),
            Some(MeetingPlan {
                title: Some("Standup".into()),
                folder_id: Some(4),
                delete_recording: false,
                live_provider_id: None,
                calendar: None,
            })
        );
        std::fs::write(plan_path(&wav), b"{}").unwrap();
        assert_eq!(read_plan(&wav), Some(MeetingPlan::default()));
    }

    #[test]
    fn removing_the_sidecars_removes_the_notes_and_the_plan() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        std::fs::write(&wav, b"audio").unwrap();
        std::fs::write(sidecar_path(&wav), b"typed").unwrap();
        write_plan(&wav, &MeetingPlan::default()).unwrap();

        remove_sidecars(&wav);
        assert!(!sidecar_path(&wav).exists());
        assert!(!plan_path(&wav).exists());
        assert!(wav.exists(), "the recording is not a sidecar");
        // Nothing to remove is not a failure.
        remove_sidecars(&wav);
    }

    #[test]
    fn removing_the_plan_leaves_the_typed_notes() {
        // Discard's notes that could not be saved stay on disk; the plan
        // beside them describes a recording that is gone.
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("x.wav");
        std::fs::write(sidecar_path(&wav), b"typed").unwrap();
        write_plan(&wav, &MeetingPlan::default()).unwrap();

        remove_plan(&wav);
        assert!(sidecar_path(&wav).exists());
        assert!(!plan_path(&wav).exists());
        remove_plan(&wav);
    }
}

#[cfg(all(test, feature = "tauri-test"))]
#[allow(clippy::unwrap_used)]
mod ipc_tests {
    use super::*;
    use serde_json::json;
    use tauri::WebviewWindowBuilder;

    fn invoke(
        window: &WebviewWindow<tauri::test::MockRuntime>,
        command: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value> {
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

    #[test]
    fn notes_commands_refuse_the_main_window_at_the_ipc_boundary() {
        let draft = Arc::new(NotesDraft::default());
        let dir = tempfile::tempdir().unwrap();
        draft.begin(&dir.path().join("x.wav"));
        let app = tauri::test::mock_builder()
            .manage(Arc::clone(&draft))
            .manage(crate::meeting::indicator::Panel::default())
            .invoke_handler(tauri::generate_handler![
                crate::meeting::indicator::meeting_panel_register,
                meeting_notes_stage,
                meeting_notes_update,
                meeting_notes_get,
                meeting_pending_draft
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let main = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let meeting = WebviewWindowBuilder::new(&app, "meeting", Default::default())
            .build()
            .unwrap();
        let nonce = invoke(&meeting, "meeting_panel_register", json!({})).unwrap();
        assert!(invoke(&main, "meeting_panel_register", json!({})).is_err());
        assert!(invoke(
            &main,
            "meeting_notes_update",
            json!({"documentId":nonce,"markdown": "typed", "sessionId": "x", "revision": 1})
        )
        .is_err());
        assert!(invoke(
            &meeting,
            "meeting_notes_update",
            json!({"documentId":nonce,"markdown": "typed", "sessionId": "x", "revision": 1})
        )
        .is_ok());
        assert_eq!(draft.text(), "typed");
        assert!(invoke(
            &main,
            "meeting_notes_get",
            json!({"documentId":nonce,"sessionId":"x"})
        )
        .is_err());
        assert!(invoke(
            &meeting,
            "meeting_notes_get",
            json!({"documentId":nonce,"sessionId":"wrong"})
        )
        .is_err());
        assert!(invoke(
            &meeting,
            "meeting_notes_stage",
            json!({"documentId":"stale","sessionId":"x","revision":2,"markdown":"other"})
        )
        .is_err());
        assert!(invoke(
            &main,
            "meeting_notes_stage",
            json!({"documentId":nonce,"sessionId":"x","revision":2,"markdown":"other"})
        )
        .is_err());
        assert!(invoke(&meeting, "meeting_pending_draft", json!({})).is_err());
    }
}
