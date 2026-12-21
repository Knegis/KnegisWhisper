//! Small ownership boundary for the pinned sherpa 1.13.4 C API.
//! ABI: https://github.com/k2-fsa/sherpa-onnx/blob/v1.13.4/sherpa-onnx/c-api/c-api.h
use kw_meeting_core::diarization::Turn;
use kw_notes_core::known_voices::Sample;
use std::path::Path;

/// Sweep half-open sample ranges. An interruption excludes only the shared
/// samples. Track turn identities so duplicate turns for one speaker also
/// count as overlap. Adjacent turns keep their original chunk boundaries.
#[cfg(any(windows, test))]
fn exclusive_ranges(turns: &[Turn], frames: u32) -> Vec<(u32, u32, u32)> {
    let mut events = Vec::with_capacity(turns.len() * 2);
    for (id, turn) in turns.iter().enumerate() {
        let start = (turn.start_seconds * 16_000.0).round() as u32;
        let end = ((turn.end_seconds * 16_000.0).round() as u32).min(frames);
        if start < end {
            events.push((start, true, id, turn.speaker));
            events.push((end, false, id, turn.speaker));
        }
    }
    events.sort_unstable();
    let mut active = std::collections::BTreeMap::new();
    let mut previous = 0;
    let mut ranges = Vec::new();
    for (at, entering, id, speaker) in events {
        if at - previous >= 16_000 && active.len() == 1 {
            if let Some((_, &only)) = active.first_key_value() {
                ranges.push((previous, at, only));
            }
        }
        if entering {
            active.insert(id, speaker);
        } else {
            active.remove(&id);
        }
        previous = at;
    }
    ranges
}

/// Keep the middle of each exclusive span. Split evenly so a long span
/// never leaves a short, low-quality tail. Units are 16 kHz PCM frames.
#[cfg(any(windows, test))]
fn guarded_chunks(start: u32, stop: u32) -> impl Iterator<Item = (u32, u32)> {
    let length = (stop - start).saturating_sub(8_000);
    let count = if length >= 24_000 {
        length.div_ceil(160_000)
    } else {
        0
    };
    (0..count).map(move |i| {
        let boundary =
            |k: u32| start + 4_000 + (u64::from(length) * u64::from(k) / u64::from(count)) as u32;
        (boundary(i), boundary(i + 1))
    })
}

#[cfg(any(windows, test))]
fn chunk_weight(seconds: f64) -> f32 {
    (if seconds < 3.0 {
        seconds * 0.5
    } else {
        seconds
    }) as f32
}

pub fn extract(
    library: &Path,
    model: &Path,
    wav: &Path,
    turns: &[Turn],
) -> Result<Vec<Sample>, String> {
    #[cfg(not(windows))]
    {
        let _ = (library, model, wav, turns);
        Err("Known voices currently requires Windows".into())
    }
    #[cfg(windows)]
    // All handles and symbol borrows are scoped inside this library's lifetime.
    // Only our installed pinned path is supplied; dependencies use the DLL's
    // directory and system directories, never the working directory or PATH.
    // SAFETY: The pinned C ABI uses repr(C) layouts and matching calling conventions. Input buffers outlive each synchronous call and native objects are dropped before their libraries.
    unsafe {
        use kw_notes_core::known_voices::{normalize, DIM};
        use std::{
            collections::BTreeMap,
            ffi::{c_char, c_void, CString},
        };
        type Handle = *const c_void;
        type Destroy = unsafe extern "C" fn(Handle);
        #[repr(C)]
        struct Config {
            model: *const c_char,
            threads: i32,
            debug: i32,
            provider: *const c_char,
        }
        struct Owned {
            ptr: Handle,
            destroy: Destroy,
        }
        impl Drop for Owned {
            fn drop(&mut self) {
                // SAFETY: Each successful constructor supplies a matching destructor and transfers sole ownership to this guard.
                unsafe { (self.destroy)(self.ptr) }
            }
        }

        // Preflight the matching runtime before sherpa can dereference its API.
        // Keep this library loaded until after every sherpa object is destroyed.
        let root = library.parent().ok_or("Missing runtime directory")?;
        let ort: libloading::Library = libloading::os::windows::Library::load_with_flags(
            root.join("onnxruntime.dll"),
            0x100 | 0x1000,
        )
        .map_err(|e| e.to_string())?
        .into();
        #[repr(C)]
        struct ApiBase {
            get_api: unsafe extern "system" fn(u32) -> Handle,
            version: unsafe extern "system" fn() -> *const c_char,
        }
        let get_base = ort
            .get::<unsafe extern "system" fn() -> *const ApiBase>(b"OrtGetApiBase\0")
            .map_err(|e| e.to_string())?;
        let base = get_base();
        if base.is_null() || ((*base).get_api)(27).is_null() {
            return Err(
                "The installed ONNX runtime is incompatible; repair the speaker runtime".into(),
            );
        }
        let lib: libloading::Library =
            libloading::os::windows::Library::load_with_flags(library, 0x100 | 0x1000)
                .map_err(|e| e.to_string())?
                .into();
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {
                *lib.get::<$ty>(concat!($name, "\0").as_bytes())
                    .map_err(|e| e.to_string())?
            };
        }
        let version = symbol!(
            "SherpaOnnxGetVersionStr",
            unsafe extern "C" fn() -> *const c_char
        );
        let version = version();
        if version.is_null() || std::ffi::CStr::from_ptr(version).to_bytes() != b"1.13.4" {
            return Err("Speaker runtime version does not match this build".into());
        }
        let create = symbol!(
            "SherpaOnnxCreateSpeakerEmbeddingExtractor",
            unsafe extern "C" fn(*const Config) -> Handle
        );
        let destroy = symbol!("SherpaOnnxDestroySpeakerEmbeddingExtractor", Destroy);
        let dim = symbol!(
            "SherpaOnnxSpeakerEmbeddingExtractorDim",
            unsafe extern "C" fn(Handle) -> i32
        );
        let stream = symbol!(
            "SherpaOnnxSpeakerEmbeddingExtractorCreateStream",
            unsafe extern "C" fn(Handle) -> Handle
        );
        let destroy_stream = symbol!("SherpaOnnxDestroyOnlineStream", Destroy);
        let accept = symbol!(
            "SherpaOnnxOnlineStreamAcceptWaveform",
            unsafe extern "C" fn(Handle, i32, *const f32, i32)
        );
        let finish = symbol!(
            "SherpaOnnxOnlineStreamInputFinished",
            unsafe extern "C" fn(Handle)
        );
        let ready = symbol!(
            "SherpaOnnxSpeakerEmbeddingExtractorIsReady",
            unsafe extern "C" fn(Handle, Handle) -> i32
        );
        let compute = symbol!(
            "SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding",
            unsafe extern "C" fn(Handle, Handle) -> *const f32
        );
        let free = symbol!(
            "SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding",
            unsafe extern "C" fn(*const f32)
        );
        let model =
            CString::new(model.to_str().ok_or("Invalid model path")?).map_err(|e| e.to_string())?;
        let config = Config {
            model: model.as_ptr(),
            threads: 1,
            debug: 0,
            provider: c"cpu".as_ptr(),
        };
        let ptr = create(&config);
        if ptr.is_null() {
            return Err("Could not initialise speaker extractor".into());
        }
        let extractor = Owned { ptr, destroy };
        if dim(extractor.ptr) != DIM as i32 {
            return Err("Incompatible speaker embedding dimension".into());
        }
        let mut reader = hound::WavReader::open(wav).map_err(|e| e.to_string())?;
        let spec = reader.spec();
        if spec.sample_rate != 16000
            || spec.channels != 1
            || spec.bits_per_sample != 16
            || spec.sample_format != hound::SampleFormat::Int
        {
            return Err("Known voices needs a mono 16 kHz PCM16 meeting recording".into());
        }
        let mut clusters = BTreeMap::new();
        for (start, stop, speaker) in exclusive_ranges(turns, reader.duration()) {
            for (start, end) in guarded_chunks(start, stop) {
                let count = (end - start) as usize;
                let seconds = f64::from(end - start) / 16_000.0;
                reader.seek(start).map_err(|e| e.to_string())?;
                let samples: Vec<f32> = reader
                    .samples::<i16>()
                    .take(count)
                    .map(|s| s.map(|v| f32::from(v) / 32768.0))
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.to_string())?;
                if samples.len() != count {
                    return Err("Truncated meeting recording".into());
                }
                let ptr = stream(extractor.ptr);
                if ptr.is_null() {
                    return Err("Could not allocate speaker stream".into());
                }
                let stream = Owned {
                    ptr,
                    destroy: destroy_stream,
                };
                accept(stream.ptr, 16000, samples.as_ptr(), samples.len() as i32);
                finish(stream.ptr);
                if ready(extractor.ptr, stream.ptr) != 0 {
                    let result = compute(extractor.ptr, stream.ptr);
                    if result.is_null() {
                        return Err("Speaker extraction returned no vector".into());
                    }
                    let vector = normalize(std::slice::from_raw_parts(result, DIM));
                    free(result);
                    if let Some(vector) = vector {
                        let sample = clusters.entry(speaker).or_insert_with(|| Sample {
                            speaker_id: format!("speaker_{speaker}"),
                            embedding: vec![0.0; DIM],
                            seconds: 0.0,
                            chunks: Vec::new(),
                        });
                        for (sum, value) in sample.embedding.iter_mut().zip(&vector) {
                            *sum += value * chunk_weight(seconds);
                        }
                        sample.seconds += seconds;
                        sample.chunks.push(vector);
                    }
                }
            }
        }
        Ok(clusters
            .into_values()
            .filter_map(|mut sample| {
                sample.embedding = normalize(&sample.embedding)?;
                Some(sample)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_minimum_and_weights_use_retained_duration() {
        assert_eq!(guarded_chunks(0, 31_999).count(), 0);
        assert_eq!(
            guarded_chunks(0, 32_000).collect::<Vec<_>>(),
            [(4_000, 28_000)]
        );
        assert_eq!(chunk_weight(1.5), 0.75);
        assert_eq!(chunk_weight(3.0), 3.0);
    }

    #[test]
    fn balanced_chunks_avoid_short_tails_and_guard_both_sides_of_overlap() {
        let spans = exclusive_ranges(&[turn(0, 0., 15.), turn(1, 3., 4.)], 240_000);
        let chunks: Vec<_> = spans
            .into_iter()
            .flat_map(|(a, b, _)| guarded_chunks(a, b))
            .collect();
        assert_eq!(
            chunks,
            [(4_000, 44_000), (68_000, 152_000), (152_000, 236_000)]
        );
    }

    fn turn(speaker: u32, start_seconds: f64, end_seconds: f64) -> Turn {
        Turn {
            speaker,
            start_seconds,
            end_seconds,
        }
    }

    #[test]
    fn short_interruptions_keep_both_sides_even_with_nested_overlap() {
        let turns = [turn(1, 10., 11.), turn(0, 0., 40.), turn(2, 10.5, 12.)];
        assert_eq!(
            exclusive_ranges(&turns, 640_000),
            [(0, 160_000, 0), (192_000, 640_000, 0)]
        );
    }

    #[test]
    fn duplicates_are_excluded_and_adjacent_turns_do_not_overlap() {
        let turns = [
            turn(1, 0., 2.),
            turn(1, 0., 2.),
            turn(0, 2., 3.),
            turn(1, 3., 4.1),
        ];
        assert_eq!(
            exclusive_ranges(&turns, 64_000),
            [(32_000, 48_000, 0), (48_000, 64_000, 1)]
        );
    }

    #[test]
    fn subsecond_fragments_do_not_get_stitched_across_an_interruption() {
        assert!(exclusive_ranges(&[turn(1, 0., 2.), turn(0, 0.9, 1.1)], 32_000).is_empty());
    }
}
