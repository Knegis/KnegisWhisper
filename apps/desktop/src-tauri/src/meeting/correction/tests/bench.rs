//! Benchmark local first use using the test WAV, an actual model server and
//! the production transcription and delivery path up to a synthetic target.
use super::{start, PidStore};
use crate::benchmark::peak_working_set;
use kw_app_core::dictation::{
    Capture, Cleanup, Dictation, DictationError, Inserter, InsertionResult, Outcome, Recorder,
    SessionState, StateSink,
};
use sha2::{Digest, Sha256};
use std::sync::{Arc, RwLock};
use std::time::Instant;

struct Fixture {
    wav: Vec<u8>,
    duration_ms: u64,
    gate: kw_audio_core::GateDecision,
}

#[async_trait::async_trait]
impl Recorder for Fixture {
    async fn start(&self) -> Result<(), DictationError> {
        Ok(())
    }
    async fn cancel(&self) {}
    async fn finish(&self) -> Result<Capture, DictationError> {
        Ok(Capture {
            wav: self.wav.clone(),
            duration_ms: self.duration_ms,
            gate: self.gate.clone(),
            truncated: false,
            microphone_lost: false,
        })
    }
}
#[async_trait::async_trait]
impl Cleanup for Fixture {
    async fn clean(&self, text: &str) -> String {
        text.into()
    }
}
#[async_trait::async_trait]
impl Inserter for Fixture {
    async fn insert(&self, text: &str) -> Result<InsertionResult, DictationError> {
        assert!(!text.trim().is_empty());
        Ok(InsertionResult {
            clipboard_restored: true,
        })
    }
}
impl StateSink for Fixture {
    fn state_changed(&self, _: SessionState) {}
}

fn digest(path: &std::path::Path) -> String {
    let mut sha = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).unwrap(), &mut sha).unwrap();
    format!("{:x}", sha.finalize())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires installed Whisper and multilingual Base. No downloads or microphone"]
async fn first_dictation() {
    let root = tempfile::tempdir().unwrap();
    let wav = include_bytes!(
        "../../../../../../../crates/transcription-core/tests/fixtures/speech-16k-mono.wav"
    )
    .to_vec();
    let reader = hound::WavReader::new(&wav[..]).unwrap();
    assert_eq!(reader.spec().sample_rate, 16000);
    assert_eq!(reader.spec().channels, 1);
    let duration_ms = u64::from(reader.duration()) / 16;
    let samples: Vec<_> = reader
        .into_samples::<i16>()
        .map(|n| f32::from(n.unwrap()) / 32768.0)
        .collect();
    let mut gate = kw_audio_core::SpeechGate::new();
    for frame in samples.chunks(320) {
        gate.observe_samples(frame);
    }
    let fixture = Arc::new(Fixture {
        wav,
        duration_ms,
        gate: gate.decide(),
    });
    let db = kw_storage::Db::open(&root.path().join("dictation.db"))
        .await
        .unwrap();
    let languages = vec!["en".to_owned()];
    crate::local_model::setup::remember(&db, "base", Some(&languages))
        .await
        .unwrap();
    let route = crate::dictation::resolve_saved_route(&db).await.unwrap();
    assert!(matches!(
        route,
        kw_transcription_core::Transport::Local { .. }
    ));
    let begin = Instant::now();
    let (running, _) = start(root.path()).await;
    let model_load = begin.elapsed();
    let transcriber = crate::dictation::RouteTranscriber::new(
        kw_network_policy::NetworkPolicy::new().unwrap(),
        Arc::new(kw_security::MemoryCredentialStore::default()),
        Arc::new(RwLock::new(Some(running.port()))),
        Arc::new(RwLock::new(Some("base".into()))),
        Arc::new(RwLock::new(None)),
        Arc::new(crate::local_model::RefusesToRevive),
        crate::local_model::ServerUsers::default(),
    )
    .with_db(db.clone());
    let driver = Dictation::new(
        fixture.clone(),
        Arc::new(transcriber),
        fixture.clone(),
        fixture.clone(),
        Arc::new(crate::dictation::DbHistory::new(db.clone())),
        fixture.clone(),
    );
    let id = driver.start_recording_on(route).await.unwrap();
    let finish = Instant::now();
    let outcome = driver.finish_at_recorded_destination(id).await;
    let delivery = finish.elapsed();
    let total = begin.elapsed();
    let memory = peak_working_set(Some(running.pid()));
    let exe = running.executable().to_owned();
    running.stop(&PidStore::new(root.path())).await.unwrap();
    assert!(
        matches!(
            outcome,
            Outcome::Inserted {
                history_id: Some(_),
                ..
            }
        ),
        "{outcome:?}"
    );
    assert_eq!(
        kw_storage::transcriptions::count(db.pool()).await.unwrap(),
        1
    );
    db.close().await;
    let model = kw_storage::paths::model_cache_dir()
        .unwrap()
        .path
        .join("ggml-base.bin");
    println!(
        "KW_BENCH {}",
        serde_json::json!({
            "firstDictationUs":total.as_micros(), "modelLoadUs":model_load.as_micros(),
            "deliveryUs":delivery.as_micros(), "modelPeakBytes":memory, "audioMs":duration_ms,
            "runtime":digest(&exe), "model":digest(&model),
        })
    );
}
