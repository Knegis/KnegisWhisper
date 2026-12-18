//! Read an attached recording through a single local file handle. Long
//! recordings use bounded pieces of the original PCM, with the original
//! frame clock used for every row and word in the replacement.
use super::super::notes::{unlabelled, WholePass};
use kw_audio_core::wav;
use kw_meeting_core::{language::Change, MeetingTranscript};
use kw_notes_core::{correction::Failure, Segment};
use kw_transcription_core::local::{Inference, LocalTranscriber};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, Seek},
    path::Path,
};

pub(in crate::meeting) fn open(path: &Path) -> Result<File, Failure> {
    kw_security::private_directory::open_local_input(path).map_err(|_| Failure::Recording)
}

pub(super) fn identify(mut file: File) -> Result<(File, String), Failure> {
    let mut sha = Sha256::new();
    std::io::copy(&mut file, &mut sha).map_err(|_| Failure::Recording)?;
    file.rewind().map_err(|_| Failure::Recording)?;
    Ok((file, format!("{:x}", sha.finalize())))
}

type Reader = hound::WavReader<BufReader<File>>;

struct Audio {
    reader: Reader,
    position: u32,
    limit: u32,
}

struct Piece {
    wav: Vec<u8>,
    start: f64,
    duration: f64,
}

impl Audio {
    fn new(file: File) -> Result<Self, Failure> {
        let reader = hound::WavReader::new(BufReader::new(file)).map_err(|_| Failure::Recording)?;
        let spec = reader.spec();
        if spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
            || !matches!(spec.channels, 1 | 2)
            || spec.sample_rate == 0
            || reader.duration() == 0
            || reader.len() % u32::from(spec.channels) != 0
        {
            return Err(Failure::Recording);
        }
        let limit = spec
            .sample_rate
            .saturating_mul(300)
            .min(8_000_000 / u32::from(spec.channels));
        Ok(Self {
            reader,
            position: 0,
            limit,
        })
    }

    fn next(&mut self, until: u32) -> Result<Option<Piece>, Failure> {
        let spec = self.reader.spec();
        let channels = u32::from(spec.channels);
        let remaining = self
            .reader
            .duration()
            .min(until)
            .saturating_sub(self.position);
        if remaining == 0 {
            return Ok(None);
        }
        let frames = remaining.min(self.limit);
        let count = usize::try_from(frames * channels).map_err(|_| Failure::TooLarge)?;
        let mut samples: Vec<f32> = self
            .reader
            .samples::<i16>()
            .take(count)
            .map(|s| s.map(|i| f32::from(i) / 32768.0))
            .collect::<Result<_, _>>()
            .map_err(|_| Failure::Recording)?;
        if samples.len() != count {
            return Err(Failure::Recording);
        }
        // Prefer a quiet 100 ms boundary in the last five seconds. Seek
        // back to that exact frame, so neither half skips or repeats audio.
        let mut taken = frames;
        if frames < remaining {
            let block = (spec.sample_rate / 10).max(1);
            let block_samples =
                usize::try_from(block.saturating_mul(channels)).map_err(|_| Failure::TooLarge)?;
            let skipped = samples
                .rchunks_exact(block_samples)
                .take(50)
                .enumerate()
                .min_by(|(_, a), (_, b)| peak(a).total_cmp(&peak(b)))
                .map_or(0, |(index, _)| u32::try_from(index).unwrap_or_default());
            taken = frames.saturating_sub(skipped * block);
            self.reader
                .seek(self.position + taken)
                .map_err(|_| Failure::Recording)?;
            samples.truncate(usize::try_from(taken * channels).map_err(|_| Failure::TooLarge)?);
        }
        let start = f64::from(self.position) / f64::from(spec.sample_rate);
        let duration = f64::from(taken) / f64::from(spec.sample_rate);
        self.position += taken;
        Ok(Some(Piece {
            wav: wav::prepare(&samples, spec.channels, spec.sample_rate),
            start,
            duration,
        }))
    }
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .map(|sample| sample.abs())
        .fold(0.0, f32::max)
}

fn timed(result: Inference, start: f64, duration: f64) -> Result<Vec<Segment>, Failure> {
    let pass = match result {
        Inference::Timed { text, segments } => WholePass {
            text,
            timings: segments,
        },
        Inference::Text(text) => WholePass {
            text,
            timings: Vec::new(),
        },
        Inference::Rejected { .. } => return Err(Failure::Processing),
        Inference::Empty => return Ok(Vec::new()),
    };
    if pass.text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let (mut rows, _) = unlabelled(&pass, false);
    rows.retain(|row| !row.text.trim().is_empty());
    if rows.is_empty() {
        return Err(Failure::Invalid);
    }
    for row in &mut rows {
        let Some(local) = row
            .timestamp
            .filter(|t| t.is_finite() && *t >= 0.0 && *t < duration)
        else {
            return Err(Failure::Invalid);
        };
        let end = row.end_timestamp.unwrap_or(duration);
        if !end.is_finite() || end < local {
            return Err(Failure::Invalid);
        }
        row.timestamp = Some(start + local);
        row.end_timestamp = Some(start + end.min(duration));
        if row.words.iter().any(|w| {
            !w.start.is_finite()
                || !w.end.is_finite()
                || w.start < 0.0
                || w.end < w.start
                || w.start >= duration
        }) {
            row.words.clear();
        }
        for word in &mut row.words {
            word.start += start;
            word.end = start + word.end.min(duration);
        }
    }
    Ok(rows)
}

pub(super) async fn recognize(
    file: File,
    engine: &dyn LocalTranscriber,
    language: &str,
) -> Result<(Vec<Segment>, String), Failure> {
    let change = Change {
        sample: 0,
        language: language.to_owned(),
    };
    recognize_plan(file, engine, &[change], &MeetingTranscript::default()).await
}

/// Split at the exact sample where both live sources acknowledged the switch.
/// Never apply a later language to the audio already queued before that point.
pub(in crate::meeting) async fn recognize_plan(
    file: File,
    engine: &dyn LocalTranscriber,
    changes: &[Change],
    live: &MeetingTranscript,
) -> Result<(Vec<Segment>, String), Failure> {
    let (mut audio, hash) = tokio::task::spawn_blocking(move || {
        let (file, hash) = identify(file)?;
        Audio::new(file).map(|audio| (audio, hash))
    })
    .await
    .map_err(|_| Failure::Recording)??;
    if changes.first().is_none_or(|first| first.sample != 0)
        || (changes.len() > 1
            && (audio.reader.spec().sample_rate != wav::TARGET_SAMPLE_RATE
                || changes
                    .windows(2)
                    .any(|pair| matches!(pair,[a,b] if a.sample>=b.sample))
                || changes
                    .last()
                    .is_some_and(|last| last.sample > u64::from(audio.reader.duration()))))
    {
        return Err(Failure::Invalid);
    }
    let mut live_starts: Vec<_> = live
        .events
        .iter()
        .filter(|e| !e.text.trim().is_empty())
        .map(|e| e.timestamp)
        .collect();
    live_starts.sort_unstable_by(f64::total_cmp);
    let mut rows = Vec::new();
    let mut bytes = 0_usize;
    while audio.position < audio.reader.duration() {
        let index = changes.partition_point(|change| change.sample <= u64::from(audio.position));
        let code = &changes
            .get(index.saturating_sub(1))
            .ok_or(Failure::Invalid)?
            .language;
        let until = changes
            .get(index)
            .and_then(|next| u32::try_from(next.sample).ok())
            .unwrap_or(u32::MAX);
        let (reader, piece) = tokio::task::spawn_blocking(move || {
            let result = audio.next(until);
            (audio, result)
        })
        .await
        .map_err(|_| Failure::Recording)?;
        audio = reader;
        let piece = piece?.ok_or(Failure::Recording)?;
        let result = engine
            .transcribe(piece.wav, (!code.is_empty()).then_some(code.as_str()), None)
            .await
            .map_err(|_| Failure::Processing)?;
        let next = timed(result, piece.start, piece.duration)?;
        if next.is_empty() {
            // A successful interval must not hide a blank pass over earlier live captions.
            let index = live_starts.partition_point(|t| *t < piece.start);
            let end = f64::from(audio.position) / f64::from(audio.reader.spec().sample_rate);
            if live_starts.get(index).is_some_and(|t| *t < end) {
                return Err(Failure::Empty);
            }
        }
        bytes = bytes.saturating_add(
            serde_json::to_vec(&next)
                .map_err(|_| Failure::Invalid)?
                .len(),
        );
        if bytes > kw_notes_core::transcript_page::MAX_RAW_BYTES {
            return Err(Failure::TooLarge);
        }
        rows.extend(next);
    }
    if rows.is_empty() {
        return Err(Failure::Empty);
    }
    Ok((rows, hash))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[derive(Debug, Default)]
    struct Capture(std::sync::Mutex<Vec<(String, u32)>>);
    #[async_trait::async_trait]
    impl LocalTranscriber for Capture {
        fn model_name(&self) -> Option<String> {
            Some("base".into())
        }
        async fn transcribe(
            &self,
            wav: Vec<u8>,
            language: Option<&str>,
            _prompt: Option<&str>,
        ) -> Result<Inference, String> {
            let reader = hound::WavReader::new(wav.as_slice()).unwrap();
            self.0
                .lock()
                .unwrap()
                .push((language.unwrap_or_default().into(), reader.duration()));
            Ok(match language {
                None => Inference::Empty,
                Some(code) => Inference::Text(code.into()),
            })
        }
    }

    #[tokio::test]
    async fn final_pass_respects_subsecond_switches_and_does_not_replace_a_blank_interval() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        std::fs::write(&path, wav::encode_wav(&[0.1; 48_000], 16_000)).unwrap();
        let changes = [(0, "sv"), (12_001, ""), (27_035, "en")].map(|(sample, code)| Change {
            sample,
            language: code.to_owned(),
        });
        let mut live = MeetingTranscript::default();
        let engine = Capture::default();
        let (rows, _) = recognize_plan(open(&path).unwrap(), &engine, &changes, &live)
            .await
            .unwrap();
        assert_eq!(
            *engine.0.lock().unwrap(),
            [
                ("sv".into(), 12_001),
                ("".into(), 15_034),
                ("en".into(), 20_965)
            ]
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.last().unwrap().timestamp, Some(27_035.0 / 16_000.0));
        live.events.push(kw_meeting_core::TranscriptEvent {
            text: "earlier words".into(),
            is_final: true,
            timestamp: 1.0,
            source: kw_meeting_core::AudioSource::System,
            speaker: None,
        });
        assert!(matches!(
            recognize_plan(open(&path).unwrap(), &engine, &changes, &live).await,
            Err(Failure::Empty)
        ));
    }

    #[test]
    fn bounded_windows_cover_every_stereo_frame_including_the_quiet_seam_and_short_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        let mut samples = vec![0.4_f32; 2 * 16_000 * 13];
        samples
            .get_mut(2 * 16_000 * 4..2 * 16_000 * 5)
            .unwrap()
            .fill(0.0);
        std::fs::write(&path, wav::wrap_pcm(&wav::encode_pcm(&samples), 16_000, 2)).unwrap();
        let mut audio = Audio::new(open(&path).unwrap()).unwrap();
        audio.limit = 16_000 * 6;
        let mut total = 0.0;
        let mut output = Vec::new();
        while let Some(piece) = audio.next(u32::MAX).unwrap() {
            assert!((piece.start - total).abs() < 0.00001);
            total += piece.duration;
            let reader = hound::WavReader::new(piece.wav.as_slice()).unwrap();
            output.extend(reader.into_samples::<i16>().map(Result::unwrap));
        }
        assert!((total - 13.0).abs() < 0.00001);
        assert_eq!(output.len(), 16_000 * 13);
        assert!(output
            .iter()
            .enumerate()
            .all(|(i, s)| (*s == 0) == (16_000 * 4..16_000 * 5).contains(&i)));
    }
}
