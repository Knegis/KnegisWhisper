//! Attach an explicitly picked WAV without exposing a filesystem path over IPC.
//! The original survives; a generated copy belongs to exactly one note. Blocking
//! copy/validation runs off the webview thread, with bounded memory use.

use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};

use kw_notes_core::{notes, recordings, write_error::WriteError, NoteRecording};
use kw_storage::Db;

pub(crate) async fn ensure_available(db: &Db, id: i64) -> Result<(), WriteError> {
    let unavailable =
        |_| WriteError::rejected("Could not check the note. The original recording is unchanged.");
    let note = notes::get(db.pool(), id)
        .await
        .map_err(unavailable)?
        .ok_or_else(WriteError::missing)?;
    if note.trashed_at.is_some() {
        return Err(WriteError::trashed());
    }
    if kw_notes_core::provisional::claimed(db.pool(), id)
        .await
        .map_err(unavailable)?
    {
        return Err(WriteError::conflict("This note has a pending recording. Finish processing or recover it in Meetings before attaching another recording."));
    }
    if recordings::get(db.pool(), id)
        .await
        .map_err(unavailable)?
        .is_some()
    {
        return Err(WriteError::conflict(
            "This note already has a recording. Existing recordings are not replaced.",
        ));
    }
    Ok(())
}

pub(crate) struct PendingCopy {
    _lease: tokio::sync::OwnedRwLockReadGuard<()>,
    pub(crate) path: PathBuf,
    pub(crate) key: String,
    pub(crate) original_name: String,
    pub(crate) duration: f64,
    pub(crate) committed: bool,
}

impl Drop for PendingCopy {
    fn drop(&mut self) {
        if !self.committed {
            // path was resolved from a generated key, never supplied by IPC.
            if let Err(error) = std::fs::remove_file(&self.path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(storage_key = %self.key, error = %error, "could not remove an unattached recording copy");
                }
            }
        }
    }
}

fn wav_header<R: Read>(input: R) -> Result<hound::WavReader<R>, String> {
    let reader =
        hound::WavReader::new(input).map_err(|e| format!("Choose a valid WAV recording: {e}"))?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
        || !matches!(spec.channels, 1 | 2)
        || spec.sample_rate == 0
    {
        return Err(
            "Choose an uncompressed 16-bit PCM WAV recording with one or two channels.".to_owned(),
        );
    }
    if reader.len() == 0 || reader.len() % u32::from(spec.channels) != 0 {
        return Err("The WAV recording has no complete audio frames.".to_owned());
    }
    Ok(reader)
}

fn validate_wav(path: &Path) -> Result<f64, String> {
    let file = File::open(path).map_err(|e| format!("Could not open the recording copy: {e}"))?;
    let mut reader = wav_header(BufReader::new(file))?;
    let duration = f64::from(reader.duration()) / f64::from(reader.spec().sample_rate);
    // Parsing the header alone accepts truncated data. Read every declared
    // sample, without collecting it, before attaching the copy.
    for sample in reader.samples::<i16>() {
        sample.map_err(|e| format!("The WAV recording is damaged or truncated: {e}"))?;
    }
    Ok(duration)
}

#[cfg(windows)]
pub(crate) fn available_bytes(directory: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};
    let path: Vec<u16> = directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut bytes = 0;
    // SAFETY: path is null terminated and the output is valid for the call.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut bytes), None, None) }
        .map_err(std::io::Error::other)?;
    Ok(bytes)
}

#[cfg(unix)]
pub(crate) fn available_bytes(directory: &Path) -> std::io::Result<u64> {
    use std::os::fd::AsRawFd;
    let fd = File::open(directory)?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the descriptor is live and fstatvfs initializes stats on success.
    if unsafe { libc::fstatvfs(fd.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fstatvfs returned success, so it has filled in stats.
    let stats = unsafe { stats.assume_init() };
    // A file system without a limit, or that doesn't know it, says that its
    // whole size is zero.
    if stats.f_blocks == 0 {
        return Ok(u64::MAX);
    }
    let available = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    Ok(u64::try_from(available).unwrap_or(u64::MAX))
}

pub(crate) async fn prepare_copy(
    db: &Db,
    source: PathBuf,
    directory: PathBuf,
) -> Result<PendingCopy, String> {
    let key = recordings::ownership::reserve_copy(db.pool())
        .await
        .map_err(|_| "Could not reserve space for a recording copy.")?;
    tokio::task::spawn_blocking(move || {
        prepare_copy_with_space(&source, &directory, key, available_bytes)
    })
    .await
    .map_err(|_| "Recording copy failed. The original file is unchanged.")?
}

fn prepare_copy_with_space(
    source: &Path,
    directory: &Path,
    key: String,
    mut space: impl FnMut(&Path) -> std::io::Result<u64>,
) -> Result<PendingCopy, String> {
    let mut input = kw_security::private_directory::open_picker_input(source)
        .map_err(|e| format!("Could not open the selected recording: {e}"))?;
    let metadata = input
        .metadata()
        .map_err(|e| format!("Could not inspect the recording: {e}"))?;
    if !metadata.is_file() {
        return Err("Choose a WAV file, not a directory or device.".to_owned());
    }
    let size = metadata.len();
    if size > kw_notes_core::sharing::MAX_AUDIO {
        return Err("The selected recording exceeds the 4 GiB attachment limit.".into());
    }
    wav_header(BufReader::new(&input))?;
    input
        .rewind()
        .map_err(|e| format!("Could not rewind the selected recording: {e}"))?;
    let original_name = source
        .file_name()
        .ok_or("The selected recording has no filename.")?
        .to_string_lossy()
        .into_owned();
    kw_storage::paths::ensure_private_directory(directory)
        .map_err(|e| format!("Could not create the recordings directory: {e}"))?;
    const FREE_SPACE_RESERVE: u64 = 64 * 1024 * 1024;
    let free =
        space(directory).map_err(|e| format!("Could not check recording storage space: {e}"))?;
    if size > free.saturating_sub(FREE_SPACE_RESERVE) {
        return Err("Insufficient free space to attach this recording.".into());
    }
    let path =
        recordings::resolve(directory, &key).ok_or("Could not generate a recording filename.")?;
    let lease = recordings::ownership::reading(&path)?;
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut output = options
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| format!("Could not create the recording copy: {e}"))?;
    let mut pending = PendingCopy {
        _lease: lease,
        path,
        key,
        original_name,
        duration: 0.0,
        committed: false,
    };
    let copied = (|| {
        // Recheck while copying: another attachment or an unrelated writer can
        // consume space after the initial check. Serialize only a single chunk.
        static COPY_CHUNK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let mut remaining = size;
        while remaining > 0 {
            let _guard = COPY_CHUNK
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if remaining > space(directory)?.saturating_sub(FREE_SPACE_RESERVE) {
                return Err(std::io::Error::other(
                    "insufficient space for remaining recording data",
                ));
            }
            let chunk = remaining.min(4 * 1024 * 1024);
            if std::io::copy(&mut (&mut input).take(chunk), &mut output)? != chunk {
                return Err(std::io::Error::other(
                    "recording was shortened during attachment",
                ));
            }
            remaining -= chunk;
        }
        if input.read(&mut [0u8])? != 0 {
            return Err(std::io::Error::other(
                "recording size changed during attachment",
            ));
        }
        output.sync_all()
    })();
    // Close before validation or Drop attempts removal, including on Windows.
    drop(output);
    copied.map_err(|e| format!("Could not copy the recording; check available disk space: {e}"))?;
    pending.duration = validate_wav(&pending.path)?;
    Ok(pending)
}

/// The selection comes only from the Rust dialog. An owned task finishes the
/// copy/insert/cleanup even if the requesting view goes away while it is pending.
pub(crate) async fn from_selection(
    db: Db,
    id: i64,
    selected: Option<PathBuf>,
    directory: PathBuf,
) -> Result<Option<NoteRecording>, WriteError> {
    let Some(source) = selected else {
        return Ok(None);
    };
    tokio::spawn(async move {
        ensure_available(&db, id).await?;
        let mut pending = prepare_copy(&db, source, directory).await.map_err(WriteError::rejected)?;
        // After publication starts a cancelled future cannot tell whether SQLite
        // committed. Leave the reserved path for startup to reconcile.
        pending.committed = true;
        let result = recordings::attach_and_get(db.pool(), id, &pending.key,
            Some(pending.duration), Some(&pending.original_name)).await;
        let recording = match result {
            Ok(row) => row,
            Err(_) => {
                // Commit may have succeeded. Do not remove the file on the
                // strength of a lost acknowledgement or a failed read-back.
                match recordings::get(db.pool(), id).await {
                    Ok(Some(row)) if row.storage_key == pending.key => row,
                    Ok(_) => {
                        pending.committed = false;
                        ensure_available(&db, id).await?;
                        return Err(WriteError::rejected("Could not attach the recording. The original file is unchanged."));
                    }
                    Err(_) => {
                        return Err(WriteError::unknown("Attachment could not be confirmed. Reopen this note before trying again."));
                    }
                }
            }
        };
        Ok(Some(recording))
    }).await.map_err(|_| WriteError::unknown("Check this note for a recording before retrying attachment."))?
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// Such a folder counted as full, and no meeting could start.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_system_that_does_not_say_its_size_is_not_full() {
        assert_eq!(available_bytes(Path::new("/proc")).unwrap(), u64::MAX);
        assert_ne!(available_bytes(Path::new("/")).unwrap(), u64::MAX);
    }

    #[test]
    fn space_lost_during_attachment_removes_the_partial_copy() {
        let fixture = tempfile::tempdir().unwrap();
        let source = fixture.path().join("selected.wav");
        wav(&source, 1, 16);
        let source_size = 4 * 1024 * 1024 + 128;
        OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap()
            .set_len(source_size)
            .unwrap();
        let directory = fixture.path().join("recordings");
        let mut checks = 0;
        let result = prepare_copy_with_space(&source, &directory, "copy.wav".into(), |dir| {
            checks += 1;
            if checks < 3 {
                return Ok(u64::MAX);
            }
            let entry = std::fs::read_dir(dir)?.next().unwrap()?;
            // Windows may cache the directory entry size while a writer is open.
            assert_eq!(File::open(entry.path())?.metadata()?.len(), 4 * 1024 * 1024);
            Ok(64 * 1024 * 1024)
        });
        assert!(matches!(result, Err(ref error) if error.contains("insufficient space")));
        assert_eq!(checks, 3);
        assert_eq!(source.metadata().unwrap().len(), source_size);
        assert_eq!(std::fs::read_dir(directory).unwrap().count(), 0);
    }

    #[test]
    fn invalid_attachment_is_rejected_before_creating_a_copy_directory() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("invalid.wav");
        let recordings = dir.path().join("recordings");
        std::fs::write(&selected, b"fixture").unwrap();
        assert!(prepare_copy_with_space(
            &selected,
            &recordings,
            "copy.wav".into(),
            available_bytes
        )
        .is_err());
        assert!(!recordings.exists());
    }

    /// KNEG-401, over real IPC: Delete moves the note to Trash with its copy
    /// kept, a note in Trash refuses an attachment, and Delete forever then
    /// removes the copy -- never the original it was copied from.
    #[cfg(feature = "tauri-test")]
    // get_ipc_response blocks its caller; keep the SQL pool driver runnable.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_delete_moves_to_trash_and_delete_forever_removes_the_copy_through_real_ipc() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("original.wav");
        let root = dir.path().join("recordings");
        wav(&source, 1, 16);
        let state = crate::state::AppState::in_memory()
            .await
            .unwrap()
            .with_recording_directory(root.clone());
        let db = state.db().clone();
        let id = note(&db).await;
        let recording = from_selection(db.clone(), id, Some(source.clone()), root.clone())
            .await
            .unwrap()
            .unwrap();
        let app = tauri::test::mock_builder()
            .manage(state)
            .invoke_handler(tauri::generate_handler![
                crate::commands::notes_trash,
                crate::commands::notes_delete_forever
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let invoke = |cmd: &str| {
            tauri::test::get_ipc_response(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: cmd.to_owned(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: webview.url().unwrap(),
                    body: tauri::ipc::InvokeBody::Json(serde_json::json!({"id": id})),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.to_owned(),
                },
            )
            .unwrap()
            .deserialize::<bool>()
            .unwrap()
        };
        let copy = root.join(&recording.storage_key);

        assert!(invoke("notes_trash"));
        assert!(notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap()
            .trashed_at
            .is_some());
        assert!(copy.exists(), "in Trash, the note keeps its recording");
        assert_eq!(
            ensure_available(&db, id).await.unwrap_err().code,
            kw_notes_core::write_error::WriteCode::Trashed
        );

        assert!(invoke("notes_delete_forever"));
        assert!(notes::get(db.pool(), id).await.unwrap().is_none());
        assert!(!copy.exists());
        assert!(source.exists());
    }

    /// Start Vite with `npm run dev`, then explicitly run this ignored test.
    /// Notes and read-only diagnostics are registered: no capture, sidecars,
    /// discovery file or local HTTP server is started. Close the window to finish.
    #[cfg(all(windows, feature = "tauri-test"))]
    #[test]
    #[ignore = "interactive Windows picker and playback check; requires Vite on port 5183"]
    fn native_recording_attachment_smoke() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        let source = dir.path().join("original möte.wav");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/transcription-core/tests/fixtures/speech-16k-mono.wav");
        std::fs::copy(fixture, &source).unwrap();
        let original = std::fs::read(&source).unwrap();
        let state = tauri::async_runtime::block_on(crate::state::AppState::in_memory())
            .unwrap()
            .with_recording_directory(root.clone());
        let db = state.db().clone();
        let id = tauri::async_runtime::block_on(note(&db));
        println!(
            "SMOKE: open Notes > Older note, cancel Attach once, then attach {}",
            source.display()
        );
        println!("SMOKE: play the transcript row, close/reopen the note, then close the window.");
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows[0].title =
            "KnegisWhisper — recording smoke test".to_owned();
        let exit_code = tauri::Builder::default()
            .any_thread()
            .plugin(tauri_plugin_dialog::init())
            .manage(state)
            .register_asynchronous_uri_scheme_protocol(
                crate::recordings::SCHEME,
                crate::recordings::serve,
            )
            .invoke_handler(tauri::generate_handler![
                crate::diagnostics::diagnostics,
                crate::commands::notes_list,
                crate::commands::notes_search,
                crate::commands::notes_get,
                crate::commands::notes_update,
                crate::commands::notes_trash,
                crate::commands::notes_restore,
                crate::commands::notes_delete_forever,
                crate::commands::notes_trash_list,
                crate::commands::people_list,
                crate::commands::folders_list,
                crate::commands::note_transcript_rows,
                crate::commands::note_recording_get,
                crate::commands::note_recording_attach_from_dialog,
            ])
            .build(context)
            .unwrap()
            .run_return(|_, _| {});
        assert_eq!(exit_code, 0);
        let attached = tauri::async_runtime::block_on(recordings::get(db.pool(), id))
            .unwrap()
            .unwrap();
        assert!(root.join(&attached.storage_key).exists());
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        println!("SMOKE: attachment persisted; exactly one copy; original unchanged.");
    }

    async fn note(db: &Db) -> i64 {
        notes::create(
            db.pool(),
            &notes::NewNote {
                title: "Older note".to_owned(),
                content: "Keep this Markdown".to_owned(),
                transcript: Some(r#"[{"text":"hello","timestamp":0.0}]"#.to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    fn wav(path: &Path, channels: u16, bits_per_sample: u16) {
        let mut writer = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels,
                sample_rate: 16_000,
                bits_per_sample,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..(16_000 * u32::from(channels)) {
            writer.write_sample(100_i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    #[tokio::test]
    async fn attaches_unicode_wav_preserves_original_and_plays_through_protocol() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        let source = dir.path().join("möte med Åsa.wav");
        wav(&source, 2, 16);
        let original = std::fs::read(&source).unwrap();
        let db = Db::open_in_memory().await.unwrap();
        let id = note(&db).await;
        let before = notes::get(db.pool(), id).await.unwrap();
        let recording = from_selection(db.clone(), id, Some(source.clone()), root.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(recording.duration_seconds, Some(1.0));
        assert_eq!(
            recording.original_filename.as_deref(),
            Some("möte med Åsa.wav")
        );
        assert_eq!(
            recordings::get(db.pool(), id).await.unwrap(),
            Some(recording.clone())
        );
        assert_eq!(notes::get(db.pool(), id).await.unwrap(), before);
        let copy = recordings::resolve(&root, &recording.storage_key).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), original);
        assert_eq!(std::fs::read(&source).unwrap(), original);
        let request = tauri::http::Request::builder()
            .header("Range", "bytes=44-63")
            .body(Vec::new())
            .unwrap();
        let response = crate::recordings::response_for(&request, &copy);
        assert_eq!(response.status(), tauri::http::StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.body(), &original[44..64]);
        assert!(kw_notes_core::trash::trash(db.pool(), id).await.unwrap());
        assert!(recordings::delete_forever(db.pool(), id, &root)
            .await
            .unwrap());
        assert!(!copy.exists());
        assert_eq!(std::fs::read(source).unwrap(), original);
    }

    #[tokio::test]
    async fn cancellation_missing_notes_and_missing_sources_create_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        let db = Db::open_in_memory().await.unwrap();
        let id = note(&db).await;
        assert!(from_selection(db.clone(), id, None, root.clone())
            .await
            .unwrap()
            .is_none());
        assert!(!root.exists());
        assert!(from_selection(
            db.clone(),
            id,
            Some(dir.path().join("missing.wav")),
            root.clone()
        )
        .await
        .is_err());
        assert!(from_selection(
            db.clone(),
            id + 1,
            Some(dir.path().join("missing.wav")),
            root.clone()
        )
        .await
        .is_err());
        assert!(!root.exists());
        assert!(recordings::get(db.pool(), id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn malformed_truncated_and_unsupported_audio_are_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        std::fs::create_dir(&root).unwrap();
        let source = dir.path().join("bad.wav");
        let db = Db::open_in_memory().await.unwrap();
        let id = note(&db).await;
        for case in 0..4 {
            match case {
                0 => std::fs::write(&source, b"not a wave file").unwrap(),
                1 => {
                    wav(&source, 1, 16);
                    OpenOptions::new()
                        .write(true)
                        .open(&source)
                        .unwrap()
                        .set_len(60)
                        .unwrap();
                }
                2 => wav(&source, 1, 24),
                _ => wav(&source, 3, 16),
            }
            assert!(
                from_selection(db.clone(), id, Some(source.clone()), root.clone())
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
            assert!(recordings::get(db.pool(), id).await.unwrap().is_none());
            assert!(source.exists());
        }
    }

    #[tokio::test]
    async fn copy_and_database_failure_leave_no_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        let source = dir.path().join("source.wav");
        wav(&source, 1, 16);
        let db = Db::open_in_memory().await.unwrap();
        let id = note(&db).await;
        std::fs::write(&root, b"directory unavailable").unwrap();
        assert!(
            from_selection(db.clone(), id, Some(source.clone()), root.clone())
                .await
                .is_err()
        );
        std::fs::remove_file(&root).unwrap();
        sqlx::query("CREATE TRIGGER fail_attach BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(ABORT, 'test failure'); END")
            .execute(db.pool()).await.unwrap();
        assert!(
            from_selection(db.clone(), id, Some(source.clone()), root.clone())
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert!(recordings::get(db.pool(), id).await.unwrap().is_none());
        assert!(source.exists());
    }

    #[tokio::test]
    async fn concurrent_attachments_keep_exactly_one_copy_and_never_replace_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("recordings");
        let source = dir.path().join("source.wav");
        wav(&source, 1, 16);
        let db = Db::open_in_memory().await.unwrap();
        let id = note(&db).await;
        let (a, b) = tokio::join!(
            from_selection(db.clone(), id, Some(source.clone()), root.clone()),
            from_selection(db.clone(), id, Some(source.clone()), root.clone()),
        );
        assert_ne!(a.is_ok(), b.is_ok());
        let attached = recordings::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert!(root.join(&attached.storage_key).exists());
        assert!(from_selection(db.clone(), id, Some(source), root.clone())
            .await
            .is_err());
        assert_eq!(
            recordings::get(db.pool(), id).await.unwrap(),
            Some(attached)
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }
}
