//! The live `local` meeting view at its window seams, against the real server
//! (KNEG-542).
//!
//! `#[ignore]`d, because it downloads about 160 MB and starts a real server:
//!
//! ```text
//! cargo test -p kw-meeting-core --test live_stitch -- --ignored --nocapture
//! ```
//!
//! # What this exists to catch
//!
//! `LocalWindowProvider` sends a five-second window every three seconds, so
//! every two seconds of speech at a seam is transcribed twice. `stitch.rs`
//! tries to keep one copy. Its unit tests pin the rules against words written by hand;
//! only the real server and finder can say what whisper returns for a word
//! the window's edge cut and how the speech bounds affect a join.
//!
//! # The recording
//!
//! `KW_STITCH_WAV` names a 16 kHz mono 16-bit WAV of continuous speech, and
//! `KW_STITCH_TEXT` optionally a file holding what is said in it. Without the
//! first, the test fixture is repeated four times with no silence between, so
//! speech crosses every seam. Nothing is committed for the first case: the
//! measurement in `stitch.rs`'s record was made on a synthesised passage that
//! is not this project's to redistribute.
//!
//! # What it prints, and what it asserts
//!
//! One pass over the whole recording, the windows as they came (what the live
//! view showed before) with what each costs with and without word times, and
//! the stitched rows with and without the real speech finder. Both must show
//! fewer words than the raw windows. With the finder, the count must be within
//! a tenth of one pass; without it, between nine tenths and twelve tenths of
//! that count.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use kw_audio_core::meeting::WindowFeed;
use kw_audio_core::vad::VadConfig;
use kw_audio_core::wav;
use kw_meeting_core::local::LocalWindowProvider;
use kw_meeting_core::{
    AudioChunk, AudioSource, MeetingProviderConfig, MeetingTranscriptionProvider, TranscriptEvent,
};
use kw_network_policy::NetworkPolicy;
use kw_sidecar::{pid::PidStore, port, process, Catalog, HttpHealth, Launch, StartTimings};
use kw_transcription_core::local::{
    build_args, Inference, LocalTranscriber, ServerOptions, WhisperServer, HEALTH_PATH,
};
use kw_transcription_core::models;
use kw_transcription_core::speech::SpeechFinder;

const SPEECH: &[u8] = include_bytes!("../../transcription-core/tests/fixtures/speech-16k-mono.wav");

/// The Silero model the desktop application bundles, as in live_windows.rs.
const VAD_MODEL: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/desktop/src-tauri/resources/ggml-silero-v5.1.2.bin"
);

const RATE: usize = 16_000;

/// The samples of a 16-bit PCM WAV, wherever its `data` chunk starts.
fn samples_of(bytes: &[u8]) -> Vec<f32> {
    let at = bytes
        .windows(4)
        .position(|chunk| chunk == b"data")
        .expect("a data chunk");
    wav::from_pcm(&bytes[at + 8..])
}

fn recording() -> Vec<f32> {
    if let Ok(path) = std::env::var("KW_STITCH_WAV") {
        return samples_of(&std::fs::read(path).expect("KW_STITCH_WAV can be read"));
    }
    let once = samples_of(SPEECH);
    once.iter().copied().cycle().take(once.len() * 4).collect()
}

fn count(text: &str) -> usize {
    text.split_whitespace().count()
}

fn text_of(inference: Inference) -> String {
    match inference {
        Inference::Text(text) | Inference::TimingMismatch(text) | Inference::Timed { text, .. } => {
            text
        }
        Inference::Empty => String::new(),
        Inference::Rejected { status, body } => panic!("rejected: {status} {body}"),
    }
}

/// The meeting as the capture would send it, one second at a time.
async fn live(
    mut provider: LocalWindowProvider,
    samples: &[f32],
) -> (Vec<TranscriptEvent>, Duration) {
    provider
        .connect(MeetingProviderConfig {
            provider: "local".to_owned(),
            model: None,
            language: Some("en".to_owned()),
            keyterms: Vec::new(),
            key_ref: None,
            sample_rate: RATE as u32,
        })
        .await
        .unwrap();
    let started = Instant::now();
    for second in samples.chunks(RATE) {
        let pcm = wav::encode_wav(second, RATE as u32)[44..].to_vec();
        provider
            .send_audio(AudioChunk {
                pcm,
                source: AudioSource::Mic,
            })
            .await
            .unwrap();
    }
    let transcript = provider.finish().await.unwrap();
    assert_eq!(transcript.gaps, 0, "a burst is not falling behind");
    (transcript.events, started.elapsed())
}

fn print(label: &str, events: &[TranscriptEvent], took: Duration) -> usize {
    let words: usize = events.iter().map(|event| count(&event.text)).sum();
    println!(
        "\n{label}: {} rows, {words} words, {:.2} s",
        events.len(),
        took.as_secs_f64()
    );
    for event in events {
        println!("  {:6.2} s  {}", event.timestamp, event.text.trim());
    }
    words
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads ~160 MB and starts a real server; run with --ignored"]
async fn the_words_two_windows_share_are_shown_once() {
    let catalog = Catalog::shipped().unwrap();
    let (spec, asset) = match catalog.resolve("whisper") {
        Ok(pair) => pair,
        Err(err) => {
            println!("skipped: {err}");
            return;
        }
    };

    let root = tempfile::tempdir().unwrap();
    let policy = NetworkPolicy::new().unwrap();
    let installed = kw_sidecar::install(&policy, spec, asset, root.path(), &mut |_| {})
        .await
        .expect("the pinned whisper-server installs");
    let registry = kw_provider_registry::registry().unwrap();
    let base = registry
        .local_asr
        .whisper
        .iter()
        .find(|m| m.id == "base")
        .unwrap();
    let model = models::install(&policy, base, &root.path().join("models"), &mut |_| {})
        .await
        .expect("the model installs");
    let chosen = port::allocate(spec.port_range().unwrap(), &port::BindProbe).unwrap();
    let running = process::start(
        spec,
        &Launch {
            executable: installed.executable.clone(),
            args: build_args(&ServerOptions {
                model_path: model.path.display().to_string(),
                port: chosen,
                language: None,
                threads: None,
                gpu_device: None,
            }),
            port: chosen,
        },
        &PidStore::new(root.path()),
        &HttpHealth::new(policy.clone(), HEALTH_PATH),
        StartTimings {
            timeout: Duration::from_secs(90),
            poll_interval: Duration::from_millis(100),
            ..StartTimings::default()
        },
    )
    .await
    .expect("whisper-server should start and answer");

    let server = || WhisperServer::new(policy.clone(), chosen, None);
    let samples = recording();
    println!("a {:.1} s recording", samples.len() as f64 / RATE as f64);
    if let Ok(path) = std::env::var("KW_STITCH_TEXT") {
        let said = std::fs::read_to_string(path).expect("KW_STITCH_TEXT can be read");
        println!("said: {} words", count(&said));
    }

    // One pass over the whole recording: what the note is made from.
    let whole = text_of(
        server()
            .transcribe(wav::encode_wav(&samples, RATE as u32), Some("en"), None)
            .await
            .expect("the whole recording is transcribed"),
    );
    println!(
        "\none pass over the whole recording: {} words\n  {whole}",
        count(&whole)
    );

    // The windows as they came: what the live view showed before, and what
    // each window costs with and without word times.
    let mut feed = WindowFeed::standard();
    feed.push(&samples);
    let mut windows = Vec::new();
    while let Some(window) = feed.next_window() {
        windows.push(window);
    }
    let mut as_they_came = 0;
    let (mut plain_cost, mut timed_cost) = (Duration::ZERO, Duration::ZERO);
    println!("\nthe windows as they came:");
    for window in &windows {
        let wav = wav::encode_wav(&window.samples, RATE as u32);
        let started = Instant::now();
        let text = text_of(
            server()
                .transcribe(wav.clone(), Some("en"), None)
                .await
                .unwrap(),
        );
        plain_cost += started.elapsed();
        let started = Instant::now();
        let _ = server()
            .timed()
            .transcribe(wav, Some("en"), None)
            .await
            .unwrap();
        timed_cost += started.elapsed();
        as_they_came += count(&text);
        println!("  {:6.2} s  {text}", window.start_seconds);
    }
    println!(
        "{} windows, {as_they_came} words; {:.0} ms a window without word times, {:.0} ms with",
        windows.len(),
        plain_cost.as_secs_f64() * 1000.0 / windows.len() as f64,
        timed_cost.as_secs_f64() * 1000.0 / windows.len() as f64
    );

    let (stitched, took) = live(LocalWindowProvider::new(Arc::new(server())), &samples).await;
    let stitched = print("stitched without speech finder", &stitched, took);

    // The finder is beside the installed server, using the same model and
    // configuration as live_windows.rs. Some platform archives omit the tool.
    let tool = installed.executable.with_file_name(format!(
        "whisper-vad-speech-segments{}",
        std::env::consts::EXE_SUFFIX
    ));
    let searched = if tool.is_file() {
        let finder = SpeechFinder::new(
            tool,
            VAD_MODEL.into(),
            VadConfig::default(),
            root.path().join("scratch"),
        );
        let provider =
            LocalWindowProvider::new(Arc::new(server())).with_speech_finder(Arc::new(finder));
        let (rows, took) = live(provider, &samples).await;
        Some(print("stitched with speech finder", &rows, took))
    } else {
        println!(
            "skipped speech-finder half: this platform's archive has no {}",
            tool.display()
        );
        None
    };

    running.stop(&PidStore::new(root.path())).await.unwrap();

    let heard = count(&whole);
    assert!(
        stitched < as_they_came,
        "stitched showed {stitched} words, the windows as they came {as_they_came}"
    );
    assert!(
        stitched >= heard * 9 / 10 && stitched <= heard * 12 / 10,
        "stitched showed {stitched} words; one pass over the recording heard {heard}"
    );
    if let Some(searched) = searched {
        assert!(
            searched < as_they_came,
            "with speech finder showed {searched} words, the windows as they came {as_they_came}"
        );
        assert!(
            searched >= heard * 9 / 10 && searched <= heard * 11 / 10,
            "with speech finder showed {searched} words; one pass heard {heard}"
        );
    }
}
