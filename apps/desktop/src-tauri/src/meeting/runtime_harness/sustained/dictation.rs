//! A synthetic microphone, engine and target use the real dictation state
//! machine, WAV encoder, speech gate and file-backed delivery staging.
use super::{within, Arc, Db, Ordering, SECOND};
use kw_app_core::dictation::{
    Capture, Cleanup, Dictation, DictationError, Inserter, InsertionFailure, InsertionResult,
    Outcome, Recorder, SessionState, StateSink, Transcribed, Transcriber,
};
use kw_transcription_core::Transport;
use std::sync::atomic::{AtomicBool, AtomicUsize};

#[derive(Default)]
struct Fixture {
    active: AtomicBool,
    refuse: AtomicBool,
    inserted: AtomicUsize,
}

#[async_trait::async_trait]
impl Recorder for Fixture {
    async fn start(&self) -> Result<(), DictationError> {
        assert!(!self.active.swap(true, Ordering::SeqCst));
        Ok(())
    }
    async fn cancel(&self) {
        assert!(self.active.swap(false, Ordering::SeqCst));
    }
    async fn finish(&self) -> Result<Capture, DictationError> {
        assert!(self.active.swap(false, Ordering::SeqCst));
        let samples = vec![0.2; SECOND];
        let mut gate = kw_audio_core::SpeechGate::new();
        for window in samples.chunks(320) {
            gate.observe_samples(window);
        }
        Ok(Capture {
            wav: kw_audio_core::wav::encode_wav(&samples, 16_000),
            duration_ms: 1000,
            gate: gate.decide(),
            truncated: false,
        })
    }
}
const TEXT: &str = "Fictional package delivery";
#[async_trait::async_trait]
impl Transcriber for Fixture {
    async fn transcribe(
        &self,
        route: &Transport,
        wav: Vec<u8>,
    ) -> Result<Transcribed, DictationError> {
        assert!(matches!(route, Transport::Local { .. }));
        assert_eq!(hound::WavReader::new(&wav[..]).unwrap().duration(), 16_000);
        Ok(Transcribed {
            text: TEXT.into(),
            provider: "local".into(),
            model: Some("synthetic".into()),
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
        assert_eq!(text, TEXT);
        if self.refuse.load(Ordering::SeqCst) {
            return Err(DictationError::Insertion(InsertionFailure::Destination));
        }
        self.inserted.fetch_add(1, Ordering::SeqCst);
        Ok(InsertionResult {
            clipboard_restored: true,
        })
    }
}
impl StateSink for Fixture {
    fn state_changed(&self, _: SessionState) {}
}

pub(super) async fn exercise(db: &Db, cycles: usize) {
    let before = kw_storage::transcriptions::count(db.pool()).await.unwrap();
    let fixture = Arc::new(Fixture::default());
    let driver = Dictation::new(
        fixture.clone(),
        fixture.clone(),
        fixture.clone(),
        fixture.clone(),
        Arc::new(crate::dictation::DbHistory::new(db.clone())),
        fixture.clone(),
    );
    let (mut cancelled, mut refused) = (0, 0);
    for i in 0..cycles {
        let start = within(driver.start_recording_on(Transport::Local {
            languages: Vec::new(),
        }))
        .await
        .unwrap();
        if i % 7 == 0 {
            assert!(matches!(
                within(driver.cancel_recording(Some(start))).await,
                Outcome::Cancelled
            ));
            cancelled += 1;
        } else {
            fixture.refuse.store(i % 11 == 0, Ordering::SeqCst);
            let result = within(driver.finish_at_recorded_destination(start)).await;
            if i % 11 == 0 {
                assert!(
                    matches!(
                        result,
                        Outcome::Failed {
                            history_id: Some(_),
                            ..
                        }
                    ),
                    "{result:?}"
                );
                refused += 1;
            } else {
                assert!(
                    matches!(
                        result,
                        Outcome::Inserted {
                            history_id: Some(_),
                            ..
                        }
                    ),
                    "{result:?}"
                );
            }
        }
        assert!(!fixture.active.load(Ordering::SeqCst));
        assert_eq!(driver.state(), SessionState::Idle);
        assert!(driver.pending_paste(None).is_none());
    }
    let delivered = fixture.inserted.load(Ordering::SeqCst);
    assert_eq!(cancelled + refused + delivered, cycles);
    assert_eq!(
        kw_storage::transcriptions::count(db.pool()).await.unwrap() - before,
        i64::try_from(delivered + refused).unwrap()
    );
    drop(driver);
    assert_eq!(Arc::strong_count(&fixture), 1);
    super::report(
        serde_json::json!({"phase":"dictation","cycles":cycles,"inserted":delivered,"cancelled":cancelled,"refused":refused}),
    );
}
