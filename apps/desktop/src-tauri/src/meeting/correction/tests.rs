#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::{audio, supports};
use kw_network_policy::NetworkPolicy;
use kw_notes_core::{correction as jobs, notes};
use kw_sidecar::{pid::PidStore, port, process, Catalog, HttpHealth, Launch, StartTimings};
use kw_transcription_core::local::{build_args, ServerOptions, WhisperServer, HEALTH_PATH};
use std::time::Duration;

#[cfg(all(windows, debug_assertions, feature = "tauri-test"))]
mod bench;

fn clip(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/meeting-speech")
        .join(format!("{name}.wav"))
        .canonicalize()
        .expect("run tools/ci/meeting-speech.ps1 first")
}

/// Uses only the installed executable and model, with an independent port,
/// process record, database and fictional speech. No downloads or app state.
async fn start(root: &std::path::Path) -> (kw_sidecar::Running, WhisperServer) {
    let catalog = Catalog::shipped().unwrap();
    let (spec, asset) = catalog.resolve("whisper").unwrap();
    let sidecars = kw_storage::paths::sidecar_dir().path;
    let install = kw_sidecar::locate(
        "whisper",
        asset,
        &kw_sidecar::SearchPath {
            bundled: None,
            downloaded: sidecars,
        },
        &kw_sidecar::RealFs,
    );
    let executable = install
        .executable()
        .expect("install the local Whisper runtime first")
        .to_path_buf();
    let model = kw_storage::paths::model_cache_dir()
        .unwrap()
        .path
        .join("ggml-base.bin");
    assert!(model.is_file(), "install the multilingual Base model first");
    let policy = NetworkPolicy::new().unwrap();
    let chosen = port::allocate(spec.port_range().unwrap(), &port::BindProbe).unwrap();
    let running = process::start(
        spec,
        &Launch {
            executable,
            port: chosen,
            args: build_args(&ServerOptions {
                model_path: model.display().to_string(),
                port: chosen,
                language: None,
                threads: Some(4),
                gpu_device: None,
            }),
        },
        &PidStore::new(root),
        &HttpHealth::new(policy.clone(), HEALTH_PATH),
        StartTimings {
            timeout: Duration::from_secs(90),
            poll_interval: Duration::from_millis(100),
            ..StartTimings::default()
        },
    )
    .await
    .unwrap();
    (
        running,
        WhisperServer::new(policy, chosen, Some("base".into())),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "uses the installed Whisper server, Base model and fictional Windows speech fixtures"]
async fn installed_swedish_correction() {
    let root = tempfile::tempdir().unwrap();
    let source = clip("swedish");
    let (running, engine) = start(root.path()).await;
    let engine = engine.timed();
    let wrong = audio::recognize(audio::open(&source).unwrap(), &engine, "en").await;
    let right = audio::recognize(audio::open(&source).unwrap(), &engine, "sv").await;
    running.stop(&PidStore::new(root.path())).await.unwrap();
    let (wrong, before) = wrong.unwrap();
    let (right, hash) = right.unwrap();
    assert_eq!(before, hash);
    let words = |rows: &[kw_notes_core::Segment]| {
        rows.iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    println!("Synthetic audio, English setting: {}", words(&wrong));
    println!("Synthetic audio, Swedish setting: {}", words(&right));
    assert_ne!(words(&wrong), words(&right));
    assert!(words(&right).contains("fredag"));
    let wav = hound::WavReader::open(&source).unwrap();
    let duration = f64::from(wav.duration()) / f64::from(wav.spec().sample_rate);
    assert!(right.iter().all(
        |row| row.timestamp.is_some_and(|t| (0.0..duration).contains(&t))
            && row.end_timestamp.is_some_and(|t| t <= duration)
    ));
    let db = kw_storage::Db::open(&root.path().join("synthetic.db"))
        .await
        .unwrap();
    let pool = db.pool();
    let original = serde_json::to_string(&wrong).unwrap();
    sqlx::query("INSERT INTO notes(id,title,content,note_type,transcript) VALUES(1,'Synthetic','Private','meeting',?)")
        .bind(&original).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO note_recordings(note_id,storage_key,duration_seconds) VALUES(1,'swedish.wav',?)")
        .bind(duration).execute(pool).await.unwrap();
    let attached = jobs::source(pool, 1).await.unwrap();
    let op = jobs::begin(pool, 1, &attached, "sv", "base", None)
        .await
        .unwrap();
    assert!(jobs::complete(pool, &op, &hash, &right).await.unwrap());
    assert_eq!(
        notes::get(pool, 1).await.unwrap().unwrap().transcript,
        Some(original)
    );
    assert!(!jobs::review(pool, 1, &op, 0).await.unwrap().rows.is_empty());
    jobs::accept(pool, 1, &op, &attached, &hash, true)
        .await
        .unwrap();
    let row = notes::get(pool, 1).await.unwrap().unwrap();
    assert_eq!(row.content, "Private");
    assert_eq!(row.transcript, Some(serde_json::to_string(&right).unwrap()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "uses the installed Whisper server, Base model and fictional Windows speech fixtures"]
async fn installed_live_language_round_trip() {
    let root = tempfile::tempdir().unwrap();
    let (running, engine) = start(root.path()).await;
    let path = root.path().join("meeting.wav");
    let result = tokio::spawn(async move { exercise_live_and_final(engine, &path).await }).await;
    running.stop(&PidStore::new(root.path())).await.unwrap();
    result.unwrap();
}

async fn exercise_live_and_final(engine: WhisperServer, path: &std::path::Path) {
    use kw_audio_core::wav;
    use kw_meeting_core::{
        feed, local::LocalWindowProvider, MeetingProviderConfig, MeetingTranscriptionProvider,
    };
    use tokio::time::timeout;
    let mut provider = LocalWindowProvider::new(std::sync::Arc::new(engine.clone()));
    let initial = Some("sv".to_owned());
    provider
        .connect(MeetingProviderConfig {
            provider: "local".into(),
            language: initial.clone(),
            model: None,
            keyterms: Vec::new(),
            key_ref: None,
            sample_rate: 16_000,
        })
        .await
        .unwrap();
    let (mut tx, rx) = feed::channel(true);
    let line = rx.languages(initial);
    let stats = rx.stats();
    let receipt = tokio::spawn(async move { rx.deliver(&mut provider, 16_000).await });
    let mut mixed = Vec::new();
    let mut boundaries = vec![0];
    for (name, next) in [
        ("swedish", Some("en")),
        ("english", Some("sv")),
        ("swedish-return", None),
    ] {
        let reader = hound::WavReader::open(clip(name)).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        let samples: Vec<_> = reader
            .into_samples::<i16>()
            .map(|s| f32::from(s.unwrap()) / 32768.0)
            .collect();
        mixed.extend_from_slice(&samples);
        if let Some(code) = next {
            line.request(line.snapshot().revision, code).unwrap();
            assert_ne!(line.snapshot().current, code);
        }
        tx.offer(samples, Vec::new());
        if let Some(code) = next {
            timeout(Duration::from_secs(60), stats.language_changed())
                .await
                .unwrap();
            assert_eq!(line.snapshot().current, code);
            assert_eq!(line.snapshot().since, mixed.len() as u64);
            boundaries.push(mixed.len());
        }
    }
    timeout(Duration::from_secs(60), async {
        while stats.buffered_bytes() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    drop(tx);
    let live = receipt.await.unwrap().unwrap();
    assert_eq!(live.gaps, 0);
    assert_eq!(stats.gaps(), 0);
    assert_eq!(line.history().len(), 3);
    std::fs::write(path, wav::encode_wav(&mixed, 16_000)).unwrap();
    let result = audio::recognize_plan(
        audio::open(path).unwrap(),
        &engine.timed(),
        &line.history(),
        crate::meeting::notes::running_segments(&live),
    )
    .await
    .unwrap();
    assert!(result.incomplete.is_none());
    let rows = result.segments;
    boundaries.push(mixed.len());
    for (times, word) in boundaries.windows(2).zip(["fredag", "monday", "vecka"]) {
        let range = f64::from(u32::try_from(*times.first().unwrap()).unwrap()) / 16_000.0
            ..f64::from(u32::try_from(*times.last().unwrap()).unwrap()) / 16_000.0;
        let running = live
            .events
            .iter()
            .filter(|e| range.contains(&e.timestamp))
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        let saved = rows
            .iter()
            .filter(|r| r.timestamp.is_some_and(|t| range.contains(&t)))
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        println!("Synthetic {range:?}, live {running}, saved {saved}");
        assert!(running.contains(word));
        assert!(saved.contains(word));
    }
}

#[test]
fn swedish_specialist_cannot_be_used_to_claim_english_recognition() {
    assert!(supports("kb-whisper-base", "sv"));
    assert!(!supports("kb-whisper-base", "en"));
    assert!(supports("base", "en"));
    assert!(supports("base", "sv"));
    assert!(!supports("base", ""));
    assert!(!supports("base", "sv,en"));
}
