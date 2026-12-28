use super::*;

/// A runtime whose sidecar directory is empty and belongs to this test.
///
/// Returned with the `TempDir` alive, because dropping it deletes the
/// directory and every assertion about "nothing is installed" would then be
/// true for the wrong reason.
async fn runtime() -> (MediaImportRuntime, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let rt = MediaImportRuntime::rooted(
        NetworkPolicy::new().unwrap(),
        Arc::new(kw_security::MemoryCredentialStore::new()),
        Arc::new(RwLock::new(None)),
        Arc::new(RwLock::new(None)),
        // No sherpa model selected: these tests are about import, not about
        // which local engine an import lands on.
        Arc::new(RwLock::new(None)),
        // Nor about reviving one. No port is recorded above, so nothing
        // here should ever ask.
        Arc::new(crate::local_model::RefusesToRevive),
        crate::local_model::SpeechTools::new(None, root.path(), Some(root.path().join("scratch"))),
        crate::local_model::ServerUsers::default(),
        Db::open_in_memory().await.unwrap(),
        root.path().to_path_buf(),
    )
    .unwrap();
    (rt, root)
}

#[test]
fn an_import_asks_for_timings_and_finds_its_speech_first_when_it_can() {
    let finder: Arc<dyn kw_transcription_core::speech::FindSpeech> =
        Arc::new(kw_transcription_core::speech::SpeechFinder::new(
            "vad.exe".into(),
            "silero.bin".into(),
            kw_audio_core::vad::VadConfig::default(),
            "scratch".into(),
        ));
    let server = whisper_for_import(NetworkPolicy::new().unwrap(), 8178, None, Some(finder));
    assert!(server.asks_for_timings());
    assert!(server.finds_speech_first());
    // Without the tools, whole, as before -- never a failed import.
    let whole = whisper_for_import(NetworkPolicy::new().unwrap(), 8178, None, None);
    assert!(whole.asks_for_timings());
    assert!(!whole.finds_speech_first());
}

#[cfg(feature = "tauri-test")]
#[tokio::test]
async fn failed_import_exposes_error_and_releases_app_wide_slot() {
    let (runtime, root) = runtime().await;
    let app = tauri::test::mock_builder()
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let missing = root.path().join("missing.wav");
    let lease = runtime.jobs.begin().unwrap();
    assert!(runtime
        .import_local_file(app.handle(), &missing, MediaImportSource::Audio)
        .await
        .unwrap_err()
        .to_string()
        .contains("Another media import"));
    drop(lease);
    let first_id = runtime.jobs.snapshot().unwrap().operation_id;
    assert!(runtime
        .import_local_file(app.handle(), &missing, MediaImportSource::Audio)
        .await
        .is_err());
    let failed = runtime.jobs.snapshot().unwrap();
    assert_ne!(failed.operation_id, first_id);
    assert_eq!(failed.stage, crate::media_job::ImportStage::Failed);
    assert!(failed.error.is_some());
    assert!(runtime.jobs.begin().is_ok());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

/* ------------------------------------------------------- url validation */

#[test]
fn an_ordinary_https_url_is_accepted() {
    assert!(validate_import_url("https://cdn.example.com/clip.mp4").is_ok());
}

#[test]
fn plaintext_is_refused() {
    let err = validate_import_url("http://example.com/clip.mp4").unwrap_err();
    assert!(matches!(err, MediaImportError::UrlRefused { .. }));
}

#[test]
fn a_blocked_vendor_host_is_refused() {
    // domain-scanner:allow-next-line a negative test must name the host it asserts is blocked
    let err = validate_import_url("https://api.openwhispr.com/x.mp4").unwrap_err();
    match err {
        MediaImportError::UrlRefused { reason } => assert!(reason.contains("blocked")),
        other => panic!("{other}"),
    }
}

#[test]
fn a_private_or_link_local_host_is_refused_even_over_https() {
    // The gap this function closes beyond `kw_network_policy::validate`:
    // that function alone permits any host over https, private or not.
    for url in [
        "https://169.254.169.254/latest/meta-data/",
        "https://127.0.0.1/x.mp4",
        "https://192.168.1.5/video.mp4",
        "https://localhost/x.mp4",
        "https://internal-box/x.mp4",
    ] {
        let err = validate_import_url(url).unwrap_err();
        assert!(
            matches!(err, MediaImportError::UrlRefused { .. }),
            "{url} should be refused"
        );
    }
}

#[test]
fn an_ordinary_public_host_is_not_mistaken_for_a_private_one() {
    for url in [
        "https://www.youtube.com/watch?v=abc",
        "https://cdn.example.com/a/b/c.mp4",
    ] {
        assert!(validate_import_url(url).is_ok(), "{url} should be accepted");
    }
}

#[test]
fn no_refusal_message_contains_a_query_string() {
    // The reason the source is reported as a host, never a full url: a
    // query string can carry a token.
    let err = validate_import_url("https://192.168.1.5/x?token=secret-value").unwrap_err();
    assert!(!err.to_string().contains("secret-value"));
}

/* --------------------------------------------------------------- ffmpeg */

#[test]
fn the_ffmpeg_conversion_targets_the_shared_sample_rate() {
    let args = ffmpeg_convert_args(
        Path::new("in.mp4"),
        Path::new("out.wav"),
        MAX_CONVERTED_BYTES,
    );
    assert!(args.contains(&kw_audio_core::wav::TARGET_SAMPLE_RATE.to_string()));
    assert!(args.contains(&"-vn".to_owned()), "video is always dropped");
    assert!(args.contains(&"1".to_owned()), "mono");
    assert!(args.iter().any(|a| a == "in.mp4"));
    assert!(args.iter().any(|a| a == "out.wav"));
}

#[test]
fn every_ffmpeg_input_is_held_to_local_files_and_known_containers() {
    // Dialog imports as well as uploads: both whitelists are input
    // options, so both must come before `-i`.
    for args in [ffmpeg_convert_args(
        Path::new("in.mp4"),
        Path::new("out.wav"),
        MAX_CONVERTED_BYTES,
    )] {
        let input = args.iter().position(|a| a == "-i").unwrap();
        let value = |flag: &str| {
            let at = args.iter().position(|a| a == flag).unwrap();
            assert!(at < input, "{flag} must precede -i");
            args[at + 1].clone()
        };
        assert_eq!(value("-protocol_whitelist"), "file,pipe");
        let formats = value("-format_whitelist");
        for demuxer in ["mov", "ogg", "asf", "aiff"] {
            assert!(formats.split(',').any(|f| f == demuxer), "{demuxer}");
        }
        assert!(!formats.contains("hls") && !formats.contains("dash"));
        assert_eq!(args.last().map(String::as_str), Some("out.wav"));
    }
}

#[test]
fn every_media_conversion_is_size_capped() {
    let reserve = 64 * 1024 * 1024;
    assert!(conversion_limit(reserve).is_err());
    assert_eq!(conversion_limit(reserve + 1024).unwrap(), 1024);
    let limit = conversion_limit(u64::MAX).unwrap();
    let uploaded = ffmpeg_convert_args(Path::new("in.mp4"), Path::new("out.wav"), limit);
    let fs = uploaded.iter().position(|a| a == "-fs").unwrap();
    assert_eq!(uploaded[fs + 1], MAX_CONVERTED_BYTES.to_string());
    assert_eq!(
        fs + 2,
        uploaded.len() - 1,
        "-fs sits right before the output"
    );
}

/* --------------------------------------------------------------- yt-dlp */

#[test]
fn the_ytdlp_arguments_carry_the_url_as_one_argv_entry() {
    // No shell is involved, so nothing in the url needs escaping -- this
    // is the property that makes that true: the url is the last element,
    // untouched.
    let args = ytdlp_download_args(
        "https://example.com/x?y=1&z=2",
        Path::new("/tmp/scratch/downloaded.%(ext)s"),
    );
    assert_eq!(
        args.last().map(String::as_str),
        Some("https://example.com/x?y=1&z=2")
    );
    assert!(args.contains(&"--no-playlist".to_owned()));
    assert!(args.contains(&"--max-filesize".to_owned()));
    assert!(args.contains(&YT_DLP_MAX_FILESIZE.to_owned()));
}

/* ------------------------------------------------------------ wav bytes */

#[test]
fn duration_is_computed_from_the_converted_wav_length() {
    let one_second = WAV_HEADER_LEN + (kw_audio_core::wav::TARGET_SAMPLE_RATE as usize) * 2;
    assert_eq!(wav_duration_ms(one_second), 1000);
    assert_eq!(wav_duration_ms(WAV_HEADER_LEN), 0);
    assert_eq!(wav_duration_ms(0), 0, "a header-less length must not panic");
}

#[test]
fn tail_bytes_keeps_only_the_end() {
    let data = b"0123456789";
    assert_eq!(tail_bytes(data, 4), b"6789");
    assert_eq!(
        tail_bytes(data, 100),
        data,
        "shorter than the cap is untouched"
    );
    assert_eq!(tail_bytes(data, 0), b"");
}

/* --------------------------------------------------- picking a download */

#[test]
fn exactly_one_matching_file_is_found() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("downloaded.webm"), b"x").unwrap();
    std::fs::write(dir.path().join("unrelated.txt"), b"y").unwrap();

    let found = pick_downloaded_file(dir.path(), "downloaded").unwrap();
    assert_eq!(
        found.file_name().and_then(|n| n.to_str()),
        Some("downloaded.webm")
    );
}

#[test]
fn no_matching_file_is_reported_rather_than_guessed_at() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("unrelated.txt"), b"y").unwrap();

    let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
    assert!(matches!(err, MediaImportError::Fetch { .. }));
}

#[test]
fn an_in_progress_download_is_never_mistaken_for_a_finished_one() {
    // A partially fetched file must not be presented as a complete
    // import, even if yt-dlp's exit code were somehow misleading.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("downloaded.mp4.part"), b"partial").unwrap();
    std::fs::write(dir.path().join("downloaded.f140.m4a.ytdl"), b"metadata").unwrap();

    let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
    assert!(matches!(err, MediaImportError::Fetch { .. }));
}

#[test]
fn more_than_one_matching_file_is_reported_rather_than_the_first_one_chosen() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("downloaded.f251.webm"), b"x").unwrap();
    std::fs::write(dir.path().join("downloaded.f140.m4a"), b"y").unwrap();

    let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
    match err {
        MediaImportError::Fetch { detail } => assert!(detail.contains('2')),
        other => panic!("{other}"),
    }
}

/* ------------------------------------------------------- sidecar lookup */

#[tokio::test]
async fn ffmpeg_and_yt_dlp_are_both_in_the_shipped_catalogue() {
    // If Task 10's pins ever moved or were renamed, this fails here rather
    // than as a confusing "not installed" from every import.
    let (rt, _root) = runtime().await;
    for sidecar in [MediaSidecar::Ffmpeg, MediaSidecar::YtDlp] {
        let name = sidecar.catalog_name();
        match rt.catalog.resolve(name) {
            Ok(_) | Err(kw_sidecar::SidecarError::NotPublished { .. }) => {}
            Err(other) => panic!("{name}: {other}"),
        }
    }
}

#[tokio::test]
async fn a_sidecar_nobody_downloaded_reports_not_installed_with_an_explanation() {
    // The honesty requirement this exists for: a missing sidecar must
    // read as "not installed, here is how to fix it", not as a raw
    // "could not start process" error.
    let (rt, _root) = runtime().await;
    match rt.locate_executable(MediaSidecar::Ffmpeg) {
        Err(MediaImportError::SidecarNotInstalled { explain }) => {
            assert!(explain.to_lowercase().contains("ffmpeg") || explain.contains("Looked in"));
        }
        // A platform ffmpeg is not published for at all is a different,
        // equally honest outcome.
        Err(MediaImportError::SidecarUnavailable { .. }) => {}
        other => panic!("expected an honest refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn sidecar_status_never_claims_an_uninstalled_sidecar_is_installed() {
    let (rt, _root) = runtime().await;
    for sidecar in [MediaSidecar::Ffmpeg, MediaSidecar::YtDlp] {
        let status = rt.sidecar_status(sidecar);
        assert!(!status.installed, "nothing was downloaded in this test");
    }
}

/* ------------------------------------------------------ local file guard */
//
// `check_importable_file` and `DialogGrants::authorise` are the pure
// extractions of the two decisions around an import. The IPC test below
// additionally runs the exported commands through a mock Tauri webview.
//
// The two are deliberately separate questions. `authorise` answers "may
// this path be read at all", and is the guard a compromised renderer meets;
// `check_importable_file` answers "is what it names still a file", and only
// ever sees a path that already passed the first.

use crate::commands::DialogGrants;

#[cfg(feature = "tauri-test")]
fn invoke_import(
    webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
    command: &str,
    body: serde_json::Value,
) -> Result<serde_json::Value, serde_json::Value> {
    tauri::test::get_ipc_response(
        webview,
        tauri::webview::InvokeRequest {
            cmd: command.to_owned(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: webview.url().unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_owned(),
        },
    )
    .map(|response| response.deserialize::<serde_json::Value>().unwrap())
}

/// The JSON body for a command, with `path` at the dotted position
/// `PATH_TAKING_COMMANDS` records for it.
///
/// Built rather than written out because the shapes differ:
/// `import_openwhispr` wraps the path in an `ImportRequest`, the other two
/// take the string directly. Writing them out is what made the old loop a
/// second copy of the list.
#[cfg(feature = "tauri-test")]
fn body_with_path(shape: &str, path: &str) -> serde_json::Value {
    let mut value = serde_json::Value::String(path.to_owned());
    for key in shape.split('.').rev() {
        let mut map = serde_json::Map::new();
        map.insert(key.to_owned(), value);
        value = serde_json::Value::Object(map);
    }
    value
}

/// A file that exists, so `canonicalize` has something to resolve.
fn touch(dir: &std::path::Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, b"not really audio, just a file").unwrap();
    path
}

#[test]
fn a_directory_is_not_an_importable_file() {
    let dir = tempfile::tempdir().unwrap();
    let err = check_importable_file(dir.path()).unwrap_err();
    assert!(matches!(err, MediaImportError::Io { .. }));
}

#[test]
fn a_path_that_does_not_exist_is_not_an_importable_file() {
    let err = check_importable_file(std::path::Path::new("Z:/definitely/not/a/real/path.mp3"))
        .unwrap_err();
    assert!(matches!(err, MediaImportError::Io { .. }));
}

#[test]
fn an_ordinary_file_is_importable_only_when_the_dialog_returned_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = touch(dir.path(), "clip.mp3");
    let grants = DialogGrants::default();

    // Before the dialog: existing, readable, ordinary -- and refused. This
    // test used to assert the first three alone, which made it a false
    // negative once the grant became the thing that decides.
    assert!(grants.authorised_path(file.to_str().unwrap()).is_err());

    let granted = grants.grant(&file).unwrap();
    let authorised = grants.authorised_path(file.to_str().unwrap()).unwrap();
    assert_eq!(authorised, granted);
    assert_eq!(check_importable_file(&authorised).unwrap(), granted);
}

#[test]
fn a_path_the_dialog_never_returned_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let picked = touch(dir.path(), "picked.mp3");
    let never_picked = touch(dir.path(), "never-picked.mp3");

    let grants = DialogGrants::default();
    grants.grant(&picked).unwrap();

    // A sibling in the very directory the user did pick from is still not
    // the file they picked.
    assert!(grants
        .authorised_path(never_picked.to_str().unwrap())
        .is_err());
    assert!(grants.authorised_path(picked.to_str().unwrap()).is_ok());
}

#[test]
fn a_granted_path_survives_two_imports() {
    // Retry-after-failure exists today: `NotesUpload.tsx`'s `catch` leaves
    // the picked path in state, so the same file can be tried again any
    // number of times after a failed conversion. A single-use grant would
    // break that, which is why the grant lasts the session.
    let dir = tempfile::tempdir().unwrap();
    let file = touch(dir.path(), "retry.mp3");

    let grants = DialogGrants::default();
    grants.grant(&file).unwrap();

    let first = grants.authorised_path(file.to_str().unwrap()).unwrap();
    let second = grants.authorised_path(file.to_str().unwrap()).unwrap();
    assert_eq!(first, second);
}

#[cfg(feature = "tauri-test")]
#[tokio::test]
async fn every_import_command_enforces_the_dialog_grant_at_the_ipc_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let never_picked = touch(dir.path(), "credentials");
    let retry = touch(dir.path(), "retry.mp3");

    let grants = DialogGrants::default();
    grants.grant(&retry).unwrap();
    let (runtime, _sidecar_root) = runtime().await;

    let app = tauri::test::mock_builder()
        .manage(crate::state::AppState::in_memory().await.unwrap())
        .manage(std::sync::Arc::new(runtime))
        .manage(grants)
        // Still this test's own list, and it has to be: `generate_handler!`
        // needs literal paths at expansion time, so it cannot be driven from
        // a const. What ties it to the application is
        // `commands::tests::every_path_taking_command_is_registered`, and what
        // ties it to the loop below is `PATH_TAKING_COMMANDS`. An entry added
        // there and not here fails on the assertion, carrying the real error.
        .invoke_handler(tauri::generate_handler![
            media_import_audio,
            media_import_video,
            crate::commands::import_openwhispr,
        ])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let foreign = tauri::test::get_ipc_response(
        &webview,
        tauri::webview::InvokeRequest {
            cmd: "media_import_audio".to_owned(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "https://example.invalid".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(serde_json::json!({"path": retry})),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_owned(),
        },
    )
    .unwrap_err();
    assert!(foreign.as_str().unwrap().contains("not allowed"));

    // Driven by the shared list rather than by a copy of it. A fourth
    // path-taking command is asserted by being added to
    // `PATH_TAKING_COMMANDS`, which is the whole point (KNEG-151); the array
    // is a fixed-length const, so this loop cannot silently become empty.
    let path = never_picked.display().to_string();
    for (command, shape) in crate::commands::PATH_TAKING_COMMANDS {
        let body = body_with_path(shape, &path);
        let error = invoke_import(&webview, command, body).unwrap_err();
        let message = error.as_str().unwrap();
        assert!(
            message.contains("not chosen through the import dialog"),
            "{command} did not enforce DialogGrants: {message}"
        );
    }

    // A failed conversion leaves NotesUpload's chosen path in renderer
    // state. The command must therefore accept the same dialog grant on a
    // retry; the empty sidecar root makes both attempts fail safely after
    // authorisation, without reading or uploading anything useful.
    let retry_body = serde_json::json!({ "path": retry.display().to_string() });
    let first = invoke_import(&webview, "media_import_audio", retry_body.clone()).unwrap_err();
    let second = invoke_import(&webview, "media_import_audio", retry_body).unwrap_err();
    assert_eq!(first, second);
    assert!(
        !first
            .as_str()
            .unwrap()
            .contains("not chosen through the import dialog"),
        "the grant was consumed by the first attempt: {first}"
    );
}

#[test]
fn the_oldest_grant_is_evicted_past_the_bound() {
    let dir = tempfile::tempdir().unwrap();
    let grants = DialogGrants::default();

    let oldest = touch(dir.path(), "oldest.mp3");
    grants.grant(&oldest).unwrap();

    // One more than the bound allows, counting the one above.
    for n in 0..crate::commands::MAX_DIALOG_GRANTS {
        let path = touch(dir.path(), &format!("later-{n}.mp3"));
        grants.grant(&path).unwrap();
    }

    assert!(
        grants.authorised_path(oldest.to_str().unwrap()).is_err(),
        "the oldest grant should have been evicted"
    );
    let newest = dir.path().join(format!(
        "later-{}.mp3",
        crate::commands::MAX_DIALOG_GRANTS - 1
    ));
    assert!(grants.authorised_path(newest.to_str().unwrap()).is_ok());
}

#[test]
fn an_ungranted_credential_file_is_refused_rather_than_read() {
    // The compromised-renderer case, in the shape
    // `an_export_filename_survives_a_hostile_title` uses for export: the
    // caller names a file it was never given and that it has no business
    // reading. Real files in a temp directory rather than `~/.aws`, so the
    // test asserts the refusal and not merely that the path is absent.
    let dir = tempfile::tempdir().unwrap();
    let credentials = touch(dir.path(), "credentials");
    let ssh_key = touch(dir.path(), "id_rsa");
    let innocuous = touch(dir.path(), "meeting.m4a");

    let grants = DialogGrants::default();
    grants.grant(&innocuous).unwrap();

    for hostile in [&credentials, &ssh_key] {
        let err = grants
            .authorised_path(hostile.to_str().unwrap())
            .unwrap_err();
        assert!(
            err.contains("not chosen through the import dialog"),
            "expected a refusal naming the dialog, got {err}"
        );
    }

    // Traversal does not launder an ungranted path either. This one
    // canonicalises perfectly well -- `subdir` exists, so it resolves to
    // the very `credentials` above -- and is refused on identity, because
    // the set holds resolved paths and not prefixes.
    std::fs::create_dir(dir.path().join("subdir")).unwrap();
    let traversal = dir.path().join("subdir").join("..").join("credentials");
    assert_eq!(
        std::fs::canonicalize(&traversal).unwrap(),
        std::fs::canonicalize(&credentials).unwrap(),
        "the traversal should reach the same file, or this asserts nothing"
    );
    assert!(grants.authorised_path(traversal.to_str().unwrap()).is_err());
}
