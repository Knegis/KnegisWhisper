//! Non-blocking, bounded handoff from the recorder to live transcription.
//! File writes precede admission. Only a provider with explicit sample positioning
//! can resume across a gap. Socket clocks are relative to the connection.

use crate::{
    AudioChunk, AudioSource, MeetingError, MeetingTranscript, MeetingTranscriptionProvider,
};
use kw_audio_core::{wav, LiveClock};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::time::timeout;

const MAX_BYTES: usize = 1_024_000;
const BLOCKS: usize = 64;
const STUCK: Duration = Duration::from_secs(15);
const DRAIN: Duration = Duration::from_secs(5);
/// A short, non-sensitive classification for the recording indicator.
/// Provider diagnostics are never used as instructions to the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ts_rs::TS, thiserror::Error)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionInterruption {
    #[error("Live transcription fell behind. Captions stopped to keep recording times accurate.")]
    Overflow,
    #[error("Some audio could not be written. Captions stopped because their timing may no longer match the recording.")]
    Write,
    #[error("The transcriber did not resume in time.")]
    ResumeTimeout,
    #[error("The transcriber stopped accepting audio.")]
    SendTimeout,
}

#[derive(Debug, Default)]
struct Counters {
    peak: AtomicUsize,
    scratch: AtomicUsize,
    gaps: AtomicU32,
    first_rejected: OnceLock<[u64; 2]>,
    languages: crate::language::Timeline,
    language_changed: tokio::sync::Notify,
}

/// Measurements contain counters and sample offsets only. A clone does not keep
/// the recorder, channel or audio alive.
#[derive(Clone, Debug)]
pub struct Stats {
    bytes: Arc<Semaphore>,
    counters: Arc<Counters>,
}

impl Stats {
    pub async fn language_changed(&self) {
        self.counters.language_changed.notified().await;
    }

    #[must_use]
    pub fn buffered_bytes(&self) -> usize {
        MAX_BYTES - self.bytes.available_permits()
    }

    #[must_use]
    pub fn peak_bytes(&self) -> usize {
        self.counters.peak.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn peak_scratch_bytes(&self) -> usize {
        self.counters.scratch.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn gaps(&self) -> u32 {
        self.counters.gaps.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn first_rejected(&self) -> Option<[u64; 2]> {
        self.counters.first_rejected.get().copied()
    }
}

struct Block {
    change_after: Option<u32>,
    start: [u64; 2],
    tracks: [Vec<f32>; 2],
    // Charged until BOTH tracks have left the provider call, including stalls.
    _allocation: OwnedSemaphorePermit,
}

#[derive(Debug)]
pub struct Sender {
    // Drop this before the queue. A dropped signal starts the normal drain
    // budget. An explicit signal interrupts even a pending send immediately.
    cut: Option<oneshot::Sender<CaptionInterruption>>,
    queue: mpsc::Sender<Block>,
    stats: Stats,
    clock: LiveClock,
    end: [u64; 2],
    in_gap: bool,
    resumable: bool,
}

#[derive(Debug)]
pub struct Receiver {
    cut: oneshot::Receiver<CaptionInterruption>,
    queue: mpsc::Receiver<Block>,
    stats: Stats,
}

#[must_use]
pub fn channel(resumable: bool) -> (Sender, Receiver) {
    let (signal, cut) = oneshot::channel();
    let (tx, queue) = mpsc::channel(BLOCKS);
    let stats = Stats {
        bytes: Arc::new(Semaphore::new(MAX_BYTES)),
        counters: Arc::default(),
    };
    (
        Sender {
            cut: Some(signal),
            queue: tx,
            stats: stats.clone(),
            clock: LiveClock::default(),
            end: [0; 2],
            in_gap: false,
            resumable,
        },
        Receiver { cut, queue, stats },
    )
}

impl Sender {
    fn reject(&mut self, start: [u64; 2], reason: CaptionInterruption) {
        let _ = self.stats.counters.first_rejected.set(start);
        if !self.in_gap {
            self.stats.counters.gaps.fetch_add(1, Ordering::Relaxed);
            self.in_gap = true;
        }
        if !self.resumable {
            if let Some(signal) = self.cut.take() {
                let _ = signal.send(reason);
            }
        }
    }

    /// The file writer compresses time after a failed append. Even the local
    /// model cannot reliably seek to later capture positions from then on.
    pub fn write_failed(&mut self) {
        if self.cut.is_some() {
            self.resumable = false;
            self.reject(self.end, CaptionInterruption::Write);
        }
    }

    /// Takes the existing recorder buffers without cloning or waiting.
    pub fn offer(&mut self, mic: Vec<f32>, system: Vec<f32>) {
        if self.cut.is_none() || self.queue.is_closed() || (mic.is_empty() && system.is_empty()) {
            return;
        }
        let (a, b) = self.clock.tick(mic.len(), system.len());
        let start = [a.unwrap_or(self.end[0]), b.unwrap_or(self.end[1])];
        self.end = [
            start[0].saturating_add(mic.len() as u64),
            start[1].saturating_add(system.len() as u64),
        ];
        let bytes = mic
            .capacity()
            .saturating_add(system.capacity())
            .saturating_mul(size_of::<f32>());
        let Some(allocation) = u32::try_from(bytes).ok().and_then(|bytes| {
            Arc::clone(&self.stats.bytes)
                .try_acquire_many_owned(bytes)
                .ok()
        }) else {
            self.reject(start, CaptionInterruption::Overflow);
            return;
        };
        self.stats
            .counters
            .peak
            .fetch_max(self.stats.buffered_bytes(), Ordering::Relaxed);
        match self.queue.try_send(Block {
            change_after: self.stats.counters.languages.pending(),
            start,
            tracks: [mic, system],
            _allocation: allocation,
        }) {
            Ok(()) => self.in_gap = false,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.reject(start, CaptionInterruption::Overflow)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }
}

fn failed(reason: &'static str) -> MeetingError {
    MeetingError::Disconnected {
        provider: "Live transcription".into(),
        detail: reason.into(),
    }
}

async fn send_blocks(
    mut queue: mpsc::Receiver<Block>,
    stats: &Stats,
    provider: &mut dyn MeetingTranscriptionProvider,
    rate: u32,
) -> Result<(), MeetingError> {
    if !matches!(rate, 16_000 | 24_000 | 48_000) {
        return Err(failed("Unsupported live audio sample rate."));
    }
    let mut delivered = [0; 2];
    while let Some(block) = queue.recv().await {
        let [mic_end, system_end] = &mut delivered;
        for (source, samples, start, end) in [
            (AudioSource::Mic, &block.tracks[0], block.start[0], mic_end),
            (
                AudioSource::System,
                &block.tracks[1],
                block.start[1],
                system_end,
            ),
        ] {
            if samples.is_empty() {
                continue;
            }
            if start != *end {
                #[allow(clippy::cast_precision_loss)]
                let at = start as f64 / f64::from(wav::TARGET_SAMPLE_RATE);
                timeout(STUCK, provider.source_resumes(source, at))
                    .await
                    .map_err(|_| CaptionInterruption::ResumeTimeout)??;
            }
            // Only one second of scratch at a time, at most 48k * (4 + 2).
            for slice in samples.chunks(wav::TARGET_SAMPLE_RATE as usize) {
                let pcm = if rate == wav::TARGET_SAMPLE_RATE {
                    let bytes = wav::encode_pcm(slice);
                    stats
                        .counters
                        .scratch
                        .fetch_max(bytes.capacity(), Ordering::Relaxed);
                    bytes
                } else {
                    let values = wav::resample(slice, wav::TARGET_SAMPLE_RATE, rate);
                    let bytes = wav::encode_pcm(&values);
                    stats.counters.scratch.fetch_max(
                        values.capacity() * size_of::<f32>() + bytes.capacity(),
                        Ordering::Relaxed,
                    );
                    bytes
                };
                timeout(STUCK, provider.send_audio(AudioChunk { pcm, source }))
                    .await
                    .map_err(|_| CaptionInterruption::SendTimeout)??;
            }
            *end = start.saturating_add(samples.len() as u64);
        }
        if let Some(revision) = block.change_after {
            let languages = &stats.counters.languages;
            if let Some(code) = languages.requested(revision) {
                let language = (!code.is_empty()).then_some(code);
                timeout(STUCK, provider.switch_language(language))
                    .await
                    .map_err(|_| failed("The transcriber did not finish changing language."))??;
                languages.applied(revision, delivered[0].max(delivered[1]));
                stats.counters.language_changed.notify_one();
            }
        }
    }
    Ok(())
}

impl Receiver {
    #[must_use]
    pub fn languages(&self, initial: Option<String>) -> crate::language::Timeline {
        let languages = self.stats.counters.languages.clone();
        languages.initialize(initial);
        languages
    }

    #[must_use]
    pub fn stats(&self) -> Stats {
        self.stats.clone()
    }

    /// Consume the queue, then finish the provider. The caller owns the provider
    /// throughout so it can still take retained captions after any interruption.
    pub async fn deliver(
        self,
        provider: &mut dyn MeetingTranscriptionProvider,
        rate: u32,
    ) -> Result<MeetingTranscript, MeetingError> {
        {
            let sends = send_blocks(self.queue, &self.stats, provider, rate);
            tokio::pin!(sends);
            tokio::select! {
                biased;
                cut = self.cut => match cut {
                    Ok(reason) => return Err(reason.into()),
                    Err(_) => timeout(DRAIN, sends).await
                        .map_err(|_| failed("Live audio did not drain before the deadline."))??,
                },
                result = &mut sends => result?,
            }
        }
        timeout(provider.finish_budget(), provider.finish())
            .await
            .map_err(|_| failed("Live transcription did not finish in time."))?
    }
}
