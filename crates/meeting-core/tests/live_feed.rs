//! Exercise the real feed, including wall-clock deadlines without sleeping.
#![allow(clippy::unwrap_used)] // Test-only fixtures and expected outcomes.
use kw_audio_core::wav;
use kw_meeting_core::{
    capabilities, feed, AudioChunk, AudioSource, MeetingError, MeetingProviderCapabilities,
    MeetingProviderConfig, MeetingTranscript, MeetingTranscriptionProvider,
};
use std::time::Duration;

#[derive(Default)]
struct Probe {
    resumes: Vec<(AudioSource, f64)>,
    pulses: Vec<(AudioSource, usize, i16)>,
    send_time: u64,
    resume_time: u64,
    finish_time: u64,
    budget: u64,
}

#[async_trait::async_trait]
impl MeetingTranscriptionProvider for Probe {
    async fn connect(&mut self, _: MeetingProviderConfig) -> Result<(), MeetingError> {
        Ok(())
    }
    async fn send_audio(&mut self, chunk: AudioChunk) -> Result<(), MeetingError> {
        tokio::time::sleep(Duration::from_secs(self.send_time)).await;
        self.pulses.push((
            chunk.source,
            chunk.pcm.len() / 2,
            i16::from_le_bytes(*chunk.pcm.first_chunk().unwrap()),
        ));
        Ok(())
    }
    async fn source_resumes(
        &mut self,
        source: AudioSource,
        seconds: f64,
    ) -> Result<(), MeetingError> {
        tokio::time::sleep(Duration::from_secs(self.resume_time)).await;
        self.resumes.push((source, seconds));
        Ok(())
    }
    async fn pause(&mut self) -> Result<(), MeetingError> {
        Ok(())
    }
    async fn resume(&mut self) -> Result<(), MeetingError> {
        Ok(())
    }
    async fn finish(&mut self) -> Result<MeetingTranscript, MeetingError> {
        tokio::time::sleep(Duration::from_secs(self.finish_time)).await;
        Ok(MeetingTranscript::default())
    }
    fn finish_budget(&self) -> Duration {
        Duration::from_secs(self.budget.max(10))
    }
    fn take_retained(&mut self) -> MeetingTranscript {
        MeetingTranscript::default()
    }
    async fn cancel(&mut self) -> Result<(), MeetingError> {
        Ok(())
    }
    fn capabilities(&self) -> &'static MeetingProviderCapabilities {
        capabilities("local").unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn oversized_vectors_and_a_lost_tail_count_once_per_stretch_and_silence_moves_only_one_track()
{
    let (mut tx, rx) = feed::channel(true);
    let stats = rx.stats();
    tx.offer(vec![0.5; 16_000], vec![-0.5; 16_000]);
    let mut huge = Vec::with_capacity(256_001);
    huge.resize(16_000, 0.1);
    tx.offer(huge, vec![0.1; 16_000]);
    tx.offer(vec![0.1; 270_000], vec![0.1; 270_000]);
    assert_eq!(stats.gaps(), 1);
    assert_eq!(stats.first_rejected(), Some([16_000, 16_000]));
    tx.offer(vec![0.25; 16_000], vec![]);
    tx.offer(vec![0.25; 16_000], vec![-0.25; 16_000]);
    tx.offer(vec![0.1; 290_000], vec![]);
    assert_eq!(stats.gaps(), 2);
    drop(tx);
    let mut probe = Probe::default();
    rx.deliver(&mut probe, 48_000).await.unwrap();
    assert_eq!(
        probe.resumes,
        [(AudioSource::Mic, 18.875), (AudioSource::System, 19.875)]
    );
    assert_eq!(probe.pulses.len(), 5);
    assert_eq!(
        probe.pulses.last(),
        Some(&(AudioSource::System, 48_000, -8191))
    );
    assert_eq!(stats.peak_scratch_bytes(), 288_000);
    assert_eq!(stats.buffered_bytes(), 0);
}

#[tokio::test(start_paused = true)]
async fn writing_loss_cuts_even_a_resumable_feed_before_misaligned_audio_can_be_sent() {
    let (mut tx, rx) = feed::channel(true);
    let stats = rx.stats();
    tx.offer(vec![0.5; 16_000], vec![]);
    tx.write_failed();
    tx.offer(vec![0.25; 16_000], vec![]);
    let mut probe = Probe::default();
    let err = rx.deliver(&mut probe, 16_000).await.unwrap_err();
    assert!(err.to_string().contains("written"));
    assert!(probe.pulses.is_empty());
    assert_eq!(stats.first_rejected(), Some([16_000, 0]));
    assert_eq!(stats.gaps(), 1);
    assert_eq!(stats.buffered_bytes(), 0);
}

#[tokio::test(start_paused = true)]
async fn tiny_blocks_hit_the_slot_cap_even_when_there_are_pcm_bytes_left() {
    let (mut tx, rx) = feed::channel(false);
    let stats = rx.stats();
    for _ in 0..100 {
        tx.offer(vec![0.1], vec![]);
    }
    assert_eq!(stats.first_rejected(), Some([64, 0]));
    assert_eq!(stats.gaps(), 1);
    assert!(rx.deliver(&mut Probe::default(), 24_000).await.is_err());
    assert_eq!(stats.buffered_bytes(), 0);
}

#[tokio::test(start_paused = true)]
async fn blocked_send_and_resume_expire_after_fifteen_seconds_while_recording() {
    for resume in [false, true] {
        let (mut tx, rx) = feed::channel(true);
        tx.offer(vec![0.5; 16_000], vec![]);
        tx.offer(vec![0.5; 16_000], vec![-0.1; 16_000]);
        let mut probe = Probe {
            send_time: if resume { 0 } else { 60 },
            resume_time: 60,
            ..Probe::default()
        };
        let start = tokio::time::Instant::now();
        let err = rx
            .deliver(&mut probe, wav::TARGET_SAMPLE_RATE)
            .await
            .unwrap_err();
        assert_eq!(start.elapsed().as_secs(), 15);
        assert!(err
            .to_string()
            .contains(if resume { "resume" } else { "accepting" }));
        drop(tx);
    }
}

#[tokio::test(start_paused = true)]
async fn stop_bounds_all_sends_together_but_leaves_the_provider_its_own_finalization_window() {
    for (send_time, finish_time, budget, seconds, ok) in [
        (3, 0, 10, 5, false),
        (0, 12, 65, 12, true),
        (0, 100, 65, 65, false),
        (0, 100, 30, 30, false),
        (0, 100, 10, 10, false),
    ] {
        let (mut tx, rx) = feed::channel(true);
        tx.offer(vec![0.1; 16_000], vec![0.2; 16_000]);
        drop(tx);
        let mut probe = Probe {
            send_time,
            finish_time,
            budget,
            ..Probe::default()
        };
        let start = tokio::time::Instant::now();
        assert_eq!(rx.deliver(&mut probe, 24_000).await.is_ok(), ok);
        assert_eq!(start.elapsed().as_secs(), seconds);
    }
}
