//! Adapter from authenticated automation to the same managed desktop runtimes.
use kw_local_api::{ApiError, ErrorCode};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};
use tauri::Manager as _;

static EXIT_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether exit cleanup has begun. New recordings must not start while it
/// waits, but an open dictation can still be ended. Cleanup shares a ten-second
/// limit; it cannot promise that a dictation will finish before the process exits.
pub(crate) fn exiting() -> bool {
    EXIT_STARTED.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn on_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    if let tauri::RunEvent::ExitRequested { api, .. } = event {
        if EXIT_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        api.prevent_exit();
        #[cfg(target_os = "linux")]
        app.state::<Arc<crate::shortcuts::Hooks>>().stop_portal();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let cleanup = async {
                let media = app.state::<Arc<crate::media::MediaImportRuntime>>();
                let meetings = app.state::<Arc<crate::meeting::MeetingRuntime>>();
                let api = app.state::<Arc<crate::local_api::LocalApiRuntime>>();
                // An exit can arrive before setup has managed the session.
                let dictation = app.try_state::<Arc<crate::dictation::DictationRuntime>>();
                // Not `cancel`, which is the person's own Discard and deletes
                // the recording. An exit is nobody's decision to discard.
                let _ = tokio::join!(
                    api.stop(),
                    media.shutdown(),
                    meetings.end_for_exit(),
                    async {
                        if let Some(dictation) = dictation {
                            dictation.settle_for_exit().await;
                        }
                    }
                );
            };
            if tokio::time::timeout(std::time::Duration::from_secs(10), cleanup)
                .await
                .is_err()
            {
                tracing::warn!(
                    "shutdown timed out; unfinished imports will be marked interrupted at restart; a dictation still being transcribed or inserted will be lost"
                );
            }
            app.exit(0);
        });
    }
}

pub struct DesktopRuntime {
    app: tauri::AppHandle,
    recording: tokio::sync::Mutex<()>,
}
impl DesktopRuntime {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self {
            app,
            recording: tokio::sync::Mutex::new(()),
        }
    }
}
fn value<T: serde::Serialize>(input: T) -> Result<Value, ApiError> {
    serde_json::to_value(input).map_err(|_| ApiError::internal())
}
fn unavailable(_: String) -> ApiError {
    ApiError::new(
        ErrorCode::Unavailable,
        "operation unavailable; check the desktop provider and device settings",
    )
}
/// What is in `directory`, or nothing when it can't be read.
fn entries(directory: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    std::fs::read_dir(directory)
        .inspect_err(|error| {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "could not look for temporary files an earlier run left");
            }
        })
        .into_iter()
        .flatten()
        .flatten()
}

/// Remove a file an earlier run left. Startup calls this, so a file another
/// program holds is logged and left for the next start: it used to keep the
/// application from opening at all (KNEG-713).
fn remove_left(entry: &std::fs::DirEntry) {
    if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
        return;
    }
    if let Err(error) = std::fs::remove_file(entry.path()) {
        tracing::warn!(%error, "could not remove a temporary file an earlier run left");
    }
}

/// Only remove generated upload files, never recursively follow a supplied path.
pub fn clean_uploads(directory: &Path) {
    for entry in entries(directory) {
        if entry
            .path()
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
        {
            remove_left(&entry);
        }
    }
}

/// Recover decoded scratch audio after a process crash, using durable job IDs
/// as ownership evidence. Never recurse into an unknown directory or symlink.
pub async fn clean_job_scratch(db: &kw_storage::Db, directory: &Path) {
    for job in entries(directory) {
        let id = job.file_name().to_string_lossy().into_owned();
        if !job.file_type().is_ok_and(|kind| kind.is_dir())
            || uuid::Uuid::parse_str(&id).is_err()
            || !matches!(kw_storage::jobs::get(db.pool(), &id).await, Ok(Some(_)))
        {
            continue;
        }
        for file in entries(&job.path()) {
            let name = file.file_name();
            // The copy of a picked file keeps that file's extension.
            if name == "converted.wav"
                || Path::new(&name).file_stem() == Some(crate::picked_input::STAGED.as_ref())
            {
                remove_left(&file);
            }
        }
        // Empty-directory removal deliberately preserves unexpected contents.
        let _ = std::fs::remove_dir(job.path());
    }
}

#[async_trait::async_trait]
impl kw_local_api::runtime::Runtime for DesktopRuntime {
    async fn transcribe(&self, upload: kw_local_api::runtime::Upload) -> Result<Value, ApiError> {
        self.app
            .state::<Arc<crate::media::MediaImportRuntime>>()
            .inner()
            .submit_upload(self.app.clone(), upload)
            .await
    }
    async fn cancel(&self, id: &str) -> Result<Value, ApiError> {
        self.app
            .state::<Arc<crate::media::MediaImportRuntime>>()
            .cancel_job(id)
            .await
    }
    async fn recording_start(
        &self,
        provider: &str,
        system_audio: bool,
        guard: Option<std::sync::Arc<kw_local_api::discovery::AccessGuard>>,
    ) -> Result<Value, ApiError> {
        if exiting() {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "the app is shutting down",
            ));
        }
        let _operation = self
            .recording
            .try_lock()
            .map_err(|_| ApiError::new(ErrorCode::Conflict, "recording operation in progress"))?;
        let runtime = self.app.state::<Arc<crate::meeting::MeetingRuntime>>();
        let status = value(runtime.status().await)?;
        if status
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|s| s != "idle")
        {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "a meeting is already active",
            ));
        }
        value(
            runtime
                // The API has no title or folder input; resolve its calendar
                // snapshot automatically, exactly as the desktop Start does.
                .start_authorized(
                    provider,
                    system_audio,
                    crate::meeting::MeetingPlan::default(),
                    crate::meeting::CalendarLinkChoice::Auto,
                    None,
                    guard,
                )
                .await
                .map_err(|error| {
                    // Not about a device, and nothing private in it.
                    if error == crate::meeting::NO_ROOM {
                        ApiError::new(ErrorCode::Unavailable, error)
                    } else {
                        unavailable(error)
                    }
                })?,
        )
    }
    async fn recording_stop(&self) -> Result<Value, ApiError> {
        let _operation = self
            .recording
            .try_lock()
            .map_err(|_| ApiError::new(ErrorCode::Conflict, "recording operation in progress"))?;
        value(
            self.app
                .state::<Arc<crate::meeting::MeetingRuntime>>()
                .stop()
                .await
                .map_err(|_| {
                    ApiError::new(
                        ErrorCode::Conflict,
                        "meeting could not be stopped; inspect desktop status",
                    )
                })?,
        )
    }
    async fn status(&self) -> Result<Value, ApiError> {
        let route = crate::dictation::dictation_route(self.app.state())
            .await
            .map_err(unavailable)?;
        let media = self.app.state::<Arc<crate::media::MediaImportRuntime>>();
        let snapshot = media.snapshot();
        // Expose metadata only, not snapshot.result (which includes transcript text).
        let job = if let Some(s) = snapshot {
            kw_storage::jobs::get(
                self.app.state::<crate::state::AppState>().db().pool(),
                &s.operation_id,
            )
            .await
            .map_err(|_| ApiError::internal())?
        } else {
            None
        };
        let meeting = meeting_status_for_api(value(
            self.app
                .state::<Arc<crate::meeting::MeetingRuntime>>()
                .status()
                .await,
        )?);
        Ok(json!({
            "dictation": self.app.state::<Arc<crate::dictation::DictationRuntime>>().state(),
            "meeting": meeting,
            "route": route,
            "import_job": job,
        }))
    }
    async fn models(&self) -> Result<Value, ApiError> {
        Ok(json!({
            "providers": crate::commands::providers(self.app.state()).map_err(unavailable)?,
            "whisper": crate::local_model::local_model_status(self.app.state()).await.map_err(unavailable)?,
            "sherpa": crate::local_asr::sherpa_status(self.app.state(), self.app.state()).await.map_err(unavailable)?,
            "meeting_providers": crate::meeting::meeting_providers(self.app.state()).await.map_err(unavailable)?,
            "connectivity_verified": false,
        }))
    }
}

/// Calendar linking extends desktop IPC, not the local API's response schema.
/// Its status used to forward all meeting fields, so explicitly leave the new
/// session controls and event snapshot out rather than silently extending it.
fn meeting_status_for_api(mut status: Value) -> Value {
    if let Some(object) = status.as_object_mut() {
        for key in ["sessionId", "calendarNotice", "calendarChoices"] {
            object.remove(key);
        }
        if let Some(plan) = object.get_mut("plan").and_then(Value::as_object_mut) {
            plan.remove("calendar");
        }
    }
    status
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    #[allow(clippy::indexing_slicing)]
    fn api_meeting_status_preserves_its_shape_without_calendar_controls_or_snapshot() {
        let before = serde_json::json!({
            "state": "recording", "provider": "local",
            "plan": {"title": "Meeting", "folderId": null, "deleteRecording": false, "liveProviderId": "local"}
        });
        let mut desktop = before.clone();
        desktop["sessionId"] = serde_json::json!("20261111-120000-fixture");
        desktop["calendarNotice"] = serde_json::json!(null);
        desktop["calendarChoices"] = serde_json::json!([]);
        desktop["plan"]["calendar"] = serde_json::json!({"eventId": "fixture", "participants": []});
        assert_eq!(super::meeting_status_for_api(desktop), before);
        let idle = serde_json::json!({"state": "idle", "plan": null});
        assert_eq!(super::meeting_status_for_api(idle.clone()), idle);
    }

    /// KNEG-713: one file held by another program kept the app from starting.
    #[cfg(windows)]
    #[tokio::test]
    #[allow(clippy::indexing_slicing)]
    async fn a_file_another_program_holds_is_left_and_the_rest_still_goes() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let hold = |path: &std::path::Path| {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap()
        };
        let directory = tempfile::tempdir().unwrap();
        let uploads = directory.path().join("api-uploads");
        std::fs::create_dir(&uploads).unwrap();
        let files: Vec<_> = (0..3)
            .map(|_| uploads.join(format!("{}.wav", uuid::Uuid::new_v4())))
            .collect();
        for file in &files {
            std::fs::write(file, b"fixture").unwrap();
        }
        std::fs::write(uploads.join("theirs.wav"), b"keep").unwrap();
        let held = hold(&files[1]);
        super::clean_uploads(&uploads);
        assert_eq!(files.iter().filter(|file| file.exists()).count(), 1);
        drop(held);
        super::clean_uploads(&uploads);
        assert!(files.iter().all(|file| !file.exists()));
        assert!(uploads.join("theirs.wav").exists());

        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let import = directory.path().join("import");
        let jobs: Vec<_> = (0..2).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        for id in &jobs {
            kw_storage::jobs::create(db.pool(), id).await.unwrap();
            std::fs::create_dir_all(import.join(id)).unwrap();
            std::fs::write(import.join(id).join("converted.wav"), b"fixture").unwrap();
        }
        let held = hold(&import.join(&jobs[0]).join("converted.wav"));
        super::clean_job_scratch(&db, &import).await;
        assert!(import.join(&jobs[0]).exists() && !import.join(&jobs[1]).exists());
        drop(held);
        // A folder that isn't there is nothing to clean.
        super::clean_uploads(&directory.path().join("none"));
    }

    #[tokio::test]
    async fn crash_cleanup_removes_only_audio_owned_by_a_durable_job() {
        let directory = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let known = uuid::Uuid::new_v4().to_string();
        let unknown = uuid::Uuid::new_v4().to_string();
        kw_storage::jobs::create(db.pool(), &known).await.unwrap();
        for id in [&known, &unknown] {
            std::fs::create_dir(directory.path().join(id)).unwrap();
            std::fs::write(directory.path().join(id).join("converted.wav"), b"fixture").unwrap();
            std::fs::write(
                directory.path().join(id).join("picked-input.m4a"),
                b"fixture",
            )
            .unwrap();
        }
        super::clean_job_scratch(&db, directory.path()).await;
        assert!(!directory.path().join(&known).exists());
        assert!(directory
            .path()
            .join(&unknown)
            .join("converted.wav")
            .exists());
    }
}
