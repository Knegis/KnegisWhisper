//! Read an attached recording through a single local file handle. Long
//! recordings use bounded pieces of the original PCM, with the original
//! frame clock used for every row and word in the replacement.
use super::super::notes::{unlabelled, WholePass};
use kw_audio_core::wav;
use kw_meeting_core::language::Change;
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

fn timed(result: Inference, start: f64, duration: f64) -> Result<(Vec<Segment>, bool), Failure> {
    let Some(pass) = WholePass::from_inference(result).map_err(|_| Failure::Processing)? else {
        return Ok((Vec::new(), false));
    };
    let (mut rows, notice) = unlabelled(&pass, false);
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
    Ok((rows, notice.is_some()))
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
    let candidate = recognize_plan(file, engine, &[change], Vec::new()).await?;
    // A replacement must not overwrite an existing note with doubtful cues.
    if candidate.timing_mismatch {
        return Err(Failure::Invalid);
    }
    Ok((candidate.segments, candidate.digest))
}

/// At Stop, a doubtful piece may use its own live captions. A user-requested
/// replacement must succeed in full before the original can ever be replaced.
pub(in crate::meeting) struct Recognition {
    pub(in crate::meeting) segments: Vec<Segment>,
    digest: String,
    pub(in crate::meeting) incomplete: Option<String>,
    pub(in crate::meeting) timing_mismatch: bool,
}

#[derive(Default)]
struct Missing {
    starts: Vec<String>,
    total: usize,
}

impl Missing {
    fn record(&mut self, start: f64) {
        self.total += 1;
        if self.starts.len() < 5 {
            self.starts
                .push(kw_notes_core::transcript::format_clock(start));
        }
    }

    fn notice(self) -> Option<String> {
        if self.total == 0 {
            return None;
        }
        let remaining = self.total.saturating_sub(self.starts.len());
        let more = if remaining == 0 {
            String::new()
        } else {
            format!(" and {remaining} more")
        };
        let times = self.starts.join(", ");
        Some(format!("Parts of the final transcription could not be verified. Live captions were kept where available. Check the audio starting at {times}{more}."))
    }
}

/// Split at the exact sample where both live sources acknowledged the switch.
/// Never apply a later language to the audio already queued before that point.
pub(in crate::meeting) async fn recognize_plan(
    file: File,
    engine: &dyn LocalTranscriber,
    changes: &[Change],
    mut captions: Vec<Segment>,
) -> Result<Recognition, Failure> {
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
    if captions
        .iter()
        .any(|row| row.timestamp.is_none_or(|t| !t.is_finite() || t < 0.0))
    {
        return Err(Failure::Invalid);
    }
    captions.sort_by(|a, b| {
        a.timestamp
            .unwrap_or_default()
            .total_cmp(&b.timestamp.unwrap_or_default())
    });
    let mut remaining = captions.as_slice();
    let mut missing = Missing::default();
    let mut timing_mismatch = false;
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
            .map_err(|_| Failure::Processing)
            .and_then(|inference| timed(inference, piece.start, piece.duration));
        let end = f64::from(audio.position) / f64::from(audio.reader.spec().sample_rate);
        let count = if audio.position == audio.reader.duration() {
            remaining.len()
        } else {
            remaining.partition_point(|row| row.timestamp.unwrap_or_default() < end)
        };
        let (earlier, rest) = remaining.split_at_checked(count).ok_or(Failure::Invalid)?;
        remaining = rest;
        let next = match result {
            Err(error) if changes.len() == 1 => return Err(error),
            Ok((rows, mismatch)) if !rows.is_empty() || earlier.is_empty() => {
                timing_mismatch |= mismatch;
                rows
            }
            _ => {
                missing.record(piece.start);
                earlier.to_vec()
            }
        };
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
    Ok(Recognition {
        segments: rows,
        digest: hash,
        incomplete: missing.notice(),
        timing_mismatch,
    })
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
                Some("de") => return Err("failed".into()),
                Some("fr") => Inference::TimingMismatch("ne pas envoyer".into()),
                Some(code) => Inference::Text(code.into()),
            })
        }
    }

    #[tokio::test]
    async fn a_doubtful_interval_keeps_its_text_but_cannot_replace_a_prior_note() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.wav");
        std::fs::write(&path, wav::encode_wav(&[0.1; 32_000], 16_000)).unwrap();
        let changes = [(0, "sv"), (16_000, "fr")].map(|(sample, code)| Change {
            sample,
            language: code.to_owned(),
        });
        let engine = Capture::default();
        let saved = recognize_plan(open(&path).unwrap(), &engine, &changes, Vec::new())
            .await
            .unwrap();
        assert!(saved.timing_mismatch);
        assert!(saved.incomplete.is_none());
        assert_eq!(saved.segments.last().unwrap().text, "ne pas envoyer");
        assert_eq!(saved.segments.last().unwrap().timestamp, Some(1.0));
        assert!(matches!(
            recognize(open(&path).unwrap(), &engine, "fr").await,
            Err(Failure::Invalid)
        ));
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
        let mut live = kw_meeting_core::MeetingTranscript::default();
        let engine = Capture::default();
        let Recognition {
            segments: rows,
            incomplete,
            ..
        } = recognize_plan(open(&path).unwrap(), &engine, &changes, Vec::new())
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
        assert!(incomplete.is_none());
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.last().unwrap().timestamp, Some(27_035.0 / 16_000.0));
        live.events.push(kw_meeting_core::TranscriptEvent {
            text: "earlier words".into(),
            is_final: true,
            timestamp: 1.0,
            source: kw_meeting_core::AudioSource::System,
            speaker: None,
        });
        let live = crate::meeting::notes::running_segments(&live);
        let saved = recognize_plan(open(&path).unwrap(), &engine, &changes, live.clone())
            .await
            .unwrap();
        assert_eq!(
            saved
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>(),
            ["sv", "earlier words", "en"]
        );
        assert_eq!(
            saved.segments.get(1).unwrap().source.as_deref(),
            Some("system")
        );
        assert!(saved.incomplete.unwrap().contains("00:00:00"));

        let mut rejected = changes.clone();
        rejected.get_mut(1).unwrap().language = "de".into();
        let recovered = recognize_plan(open(&path).unwrap(), &engine, &rejected, live)
            .await
            .unwrap();
        assert_eq!(
            recovered
                .segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>(),
            ["sv", "earlier words", "en"]
        );
        assert!(recovered.incomplete.is_some());
        // If that part has no live words either, flag it as incomplete and keep
        // the surrounding words. Never return a partial candidate for review.
        let missing = recognize_plan(open(&path).unwrap(), &engine, &rejected, Vec::new())
            .await
            .unwrap();
        assert_eq!(missing.segments.len(), 2);
        assert!(missing.incomplete.is_some());
        assert!(matches!(
            recognize(open(&path).unwrap(), &engine, "de").await,
            Err(Failure::Processing)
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
