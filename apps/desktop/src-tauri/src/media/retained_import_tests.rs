use super::*;
fn transcript(timed: bool) -> kw_transcription_core::Transcript {
    kw_transcription_core::Transcript {
        text: "hello".to_owned(),
        provider: "fixture".to_owned(),
        timing_mismatch: false,
        model: None,
        segments: if timed {
            vec![kw_transcription_core::local::TimedSegment {
                text: "hello".to_owned(),
                start: 0.0,
                end: 1.0,
                words: Vec::new(),
            }]
        } else {
            vec![]
        },
    }
}
fn fixture(dir: &Path) -> PathBuf {
    let path = dir.join("original möte.wav");
    std::fs::write(
        &path,
        include_bytes!(
            "../../../../../crates/transcription-core/tests/fixtures/speech-16k-mono.wav"
        ),
    )
    .unwrap();
    path
}
#[cfg(all(windows, feature = "tauri-test"))]
#[tokio::test]
#[ignore = "uses installed ffmpeg/Whisper with local fixtures; opt in explicitly"]
async fn native_audio_video_import_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let original = fixture(dir.path());
    let original_bytes = std::fs::read(&original).unwrap();
    let policy = NetworkPolicy::new().unwrap();
    let catalog = Catalog::shipped().unwrap();
    let (spec, asset) = catalog.resolve("whisper").unwrap();
    let sidecar_root = kw_storage::paths::sidecar_dir().path;
    let installation = kw_sidecar::locate(
        "whisper",
        asset,
        &SearchPath {
            bundled: None,
            downloaded: sidecar_root.clone(),
        },
        &RealFs,
    );
    let port = kw_sidecar::port::allocate(
        kw_sidecar::PortRange {
            first: 18000,
            last: 19000,
        },
        &kw_sidecar::BindProbe,
    )
    .unwrap();
    let model = kw_storage::paths::model_cache_dir()
        .unwrap()
        .path
        .join("ggml-base.bin");
    let launch = kw_sidecar::process::Launch {
        executable: installation.executable().unwrap().to_owned(),
        args: vec![
            "--model".to_owned(),
            model.display().to_string(),
            "--host".to_owned(),
            "127.0.0.1".to_owned(),
            "--port".to_owned(),
            port.to_string(),
        ],
        port,
    };
    let pids = kw_sidecar::PidStore::new(dir.path());
    let server = kw_sidecar::process::start(
        spec,
        &launch,
        &pids,
        &kw_sidecar::HttpHealth::new(policy.clone(), "/health"),
        kw_sidecar::process::StartTimings::default(),
    )
    .await
    .unwrap();
    let recording_directory = dir.path().join("recordings");
    let video = dir.path().join("video with spaces.mkv");
    let result = async move {
        let db = Db::open_in_memory().await.unwrap();
        kw_storage::settings::set(
            db.pool(),
            crate::dictation::ROUTE_SETTINGS_KEY,
            &kw_transcription_core::RouteSettings {
                use_local_whisper: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let mut runtime = MediaImportRuntime::rooted(
            policy,
            Arc::new(kw_security::MemoryCredentialStore::new()),
            Arc::new(RwLock::new(Some(port))),
            Arc::new(RwLock::new(Some("base".to_owned()))),
            Arc::new(RwLock::new(None)),
            Arc::new(crate::local_model::RefusesToRevive),
            crate::local_model::SpeechTools::new(
                None,
                &sidecar_root,
                Some(sidecar_root.join("scratch")),
            ),
            crate::local_model::ServerUsers::default(),
            db.clone(),
            sidecar_root,
        )
        .unwrap();
        runtime.recording_directory = recording_directory;
        let ffmpeg = runtime.locate_executable(MediaSidecar::Ffmpeg).unwrap();
        let args = vec!["-y", "-i"]
            .into_iter()
            .map(str::to_owned)
            .chain([original.display().to_string()])
            .chain(
                [
                    "-f",
                    "lavfi",
                    "-i",
                    "color=size=64x64:rate=1",
                    "-shortest",
                    "-c:v",
                    "ffv1",
                    "-c:a",
                    "pcm_s16le",
                ]
                .into_iter()
                .map(str::to_owned),
            )
            .chain([video.display().to_string()])
            .collect::<Vec<_>>();
        assert!(run_sidecar_process(&ffmpeg, &args).await.unwrap().success);
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        for (path, kind) in [
            (&original, MediaImportSource::Audio),
            (&video, MediaImportSource::Video),
        ] {
            let grants = crate::commands::DialogGrants::default();
            grants.grant(path).unwrap();
            let selected = grants.authorise(path.to_str().unwrap()).unwrap();
            let result = runtime
                .import_picked(app.handle(), selected, kind, None)
                .await
                .unwrap();
            assert!(!result.text.is_empty());
            let snapshot = runtime.jobs.snapshot().unwrap();
            assert_eq!(snapshot.stage, crate::media_job::ImportStage::Succeeded);
            assert_eq!(snapshot.result.unwrap().note_id, result.note_id);
            assert_eq!(snapshot.provider.as_deref(), Some("local"));
            let copy = runtime
                .recording_directory
                .join(&result.recording.storage_key);
            assert!(copy.exists());
            let request = tauri::http::Request::builder()
                .header("Range", "bytes=0-43")
                .body(vec![])
                .unwrap();
            assert_eq!(
                crate::recordings::response_for(&request, &copy).status(),
                206
            );
            assert!(kw_notes_core::trash::trash(db.pool(), result.note_id)
                .await
                .unwrap());
            assert!(kw_notes_core::recordings::delete_forever(
                db.pool(),
                result.note_id,
                &runtime.recording_directory,
            )
            .await
            .unwrap());
            assert!(!copy.exists());
            assert!(path.exists());
            println!(
                "Imported {:?}: note {}, {} bytes retained; playback range and cleanup passed",
                result.source, result.note_id, result.retained_bytes
            );
        }
        assert_eq!(std::fs::read(original).unwrap(), original_bytes);
    };
    // Stop the owned child even when the fixture assertions fail.
    let outcome = tokio::spawn(result).await;
    server.stop(&pids).await.unwrap();
    outcome.unwrap();
}

#[tokio::test]
async fn missing_timed_text_cannot_replace_the_import_or_its_recording() {
    for already_checked in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let db = Db::open_in_memory().await.unwrap();
        let mut reply = transcript(!already_checked);
        reply.text = "hello. Do not send.".to_owned();
        reply.timing_mismatch = already_checked;
        let result = save_import(
            &db,
            reply,
            MediaImportSource::Audio,
            &original,
            &original,
            &dir.path().join("recordings"),
        )
        .await
        .unwrap();
        let note = kw_notes_core::notes::get(db.pool(), result.note_id)
            .await
            .unwrap()
            .unwrap();
        let rows = kw_notes_core::transcript::parse_stored(note.transcript.as_deref()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().unwrap().text, result.text);
        assert!(result.text.contains("Do not send."));
        assert!(result.segments.is_empty());
        assert_eq!(
            note.recording_details.as_deref(),
            Some(crate::transcript_words::TIMING_MISMATCH)
        );
        assert!(kw_notes_core::recordings::get(db.pool(), result.note_id)
            .await
            .unwrap()
            .is_some());
    }
}

#[tokio::test]
async fn imports_commit_audio_and_note_together_and_play_through_existing_protocol() {
    for timed in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let recordings = dir.path().join("recordings");
        let db = Db::open_in_memory().await.unwrap();
        let result = save_import(
            &db,
            transcript(timed),
            MediaImportSource::Audio,
            &original,
            &original,
            &recordings,
        )
        .await
        .unwrap();
        assert_eq!(
            result.recording.original_filename.as_deref(),
            Some("original möte.wav")
        );
        assert_eq!(
            result.retained_bytes,
            std::fs::metadata(&original).unwrap().len()
        );
        let note = kw_notes_core::notes::get(db.pool(), result.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.note_type, "import");
        assert!(note.content.is_empty(), "personal notes start empty");
        // A route nothing names is not guessed at (KNEG-368).
        assert_eq!(note.transcribed_by, None, "provider \"fixture\"");
        let segments: serde_json::Value =
            serde_json::from_str(note.transcript.as_deref().unwrap()).unwrap();
        assert_eq!(segments.as_array().unwrap().len(), 1);
        assert_eq!(result.segments.is_empty(), !timed);
        let copy = recordings.join(result.recording.storage_key);
        let request = tauri::http::Request::builder()
            .header("Range", "bytes=0-43")
            .body(vec![])
            .unwrap();
        let response = crate::recordings::response_for(&request, &copy);
        assert_eq!(response.status(), 206);
        assert_eq!(response.body().len(), 44);
        assert!(kw_notes_core::trash::trash(db.pool(), result.note_id)
            .await
            .unwrap());
        assert!(
            kw_notes_core::recordings::delete_forever(db.pool(), result.note_id, &recordings,)
                .await
                .unwrap()
        );
        assert!(!copy.exists());
        assert!(original.exists());
    }
}
#[tokio::test]
async fn an_import_says_where_it_was_transcribed() {
    // KNEG-368: from the route the transcript came back from.
    for (provider, expected) in [
        (
            "local",
            r#"{"provider":"local","name":"this computer","onThisComputer":true}"#,
        ),
        (
            "openai",
            r#"{"provider":"openai","name":"OpenAI","onThisComputer":false}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let db = Db::open_in_memory().await.unwrap();
        let result = save_import(
            &db,
            kw_transcription_core::Transcript {
                provider: provider.to_owned(),
                ..transcript(true)
            },
            MediaImportSource::Audio,
            &original,
            &original,
            &dir.path().join("recordings"),
        )
        .await
        .unwrap();
        let note = kw_notes_core::notes::get(db.pool(), result.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.transcribed_by.as_deref(), Some(expected), "{provider}");
    }
}

async fn stored(transcript: kw_transcription_core::Transcript) -> (MediaImportResult, String) {
    let dir = tempfile::tempdir().unwrap();
    let original = fixture(dir.path());
    let db = Db::open_in_memory().await.unwrap();
    let result = save_import(
        &db,
        transcript,
        MediaImportSource::Audio,
        &original,
        &original,
        &dir.path().join("recordings"),
    )
    .await
    .unwrap();
    let note = kw_notes_core::notes::get(db.pool(), result.note_id)
        .await
        .unwrap()
        .unwrap();
    (result, note.transcript.unwrap())
}

#[tokio::test]
async fn an_import_keeps_its_words_in_the_note_and_out_of_the_answer() {
    // KNEG-408. The words are for the note's rows; the screen that
    // started the import is told what it always was.
    let mut worded = transcript(true);
    worded.segments.first_mut().unwrap().words = vec![
        kw_transcription_core::local::TimedWord {
            text: "hel".to_owned(),
            start: 0.1,
            end: 0.3,
        },
        kw_transcription_core::local::TimedWord {
            text: "lo".to_owned(),
            start: 0.3,
            end: 0.6,
        },
    ];
    let (result, transcript) = stored(worded).await;
    assert_eq!(
        transcript,
        r#"[{"text":"hello","timestamp":0.0,"endTimestamp":1.0,"words":[{"text":"hel","start":0.1,"end":0.3},{"text":"lo","start":0.3,"end":0.6}]}]"#
    );
    let answer = serde_json::to_string(&result).unwrap();
    assert!(!answer.contains("words"), "{answer}");
    let rows = kw_notes_core::transcript::rows(
        &kw_notes_core::transcript::parse_stored(Some(&transcript)).unwrap(),
        &kw_notes_core::NoteMeta::default(),
        &std::collections::BTreeMap::new(),
        &kw_notes_core::SpeakerLabels::default(),
    );
    assert_eq!(rows.first().unwrap().words.len(), 2);
}

#[tokio::test]
async fn an_import_without_words_is_stored_as_before() {
    let (_, timed) = stored(transcript(true)).await;
    assert_eq!(
        timed,
        r#"[{"text":"hello","timestamp":0.0,"endTimestamp":1.0}]"#
    );
    let (_, untimed) = stored(transcript(false)).await;
    assert!(
        untimed.starts_with(r#"[{"text":"hello","timestamp":0.0,"endTimestamp":"#)
            && !untimed.contains("words"),
        "{untimed}"
    );
}

#[tokio::test]
async fn database_failure_rolls_back_note_and_removes_copy() {
    let dir = tempfile::tempdir().unwrap();
    let original = fixture(dir.path());
    let recordings = dir.path().join("recordings");
    let db = Db::open_in_memory().await.unwrap();
    sqlx::query("CREATE TRIGGER refuse_import BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'fixture failure'); END").execute(db.pool()).await.unwrap();
    assert!(save_import(
        &db,
        transcript(false),
        MediaImportSource::Video,
        &original,
        &original,
        &recordings
    )
    .await
    .is_err());
    assert_eq!(std::fs::read_dir(&recordings).unwrap().count(), 0);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notes")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(original.exists());
}
