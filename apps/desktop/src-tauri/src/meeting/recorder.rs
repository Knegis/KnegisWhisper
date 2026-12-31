//! The recorder thread: microphone and system audio, one WAV, nothing accumulating.
//!
//! Lifted out of `meeting.rs` on 2026-09-01 (KNEG-89). Nothing changed in the
//! move.
//!
//! A thread rather than a task because `cpal::Stream` is not `Send` — the same
//! reason `dictation::MicRecorder` is one. It drains on a tick, converts each
//! source to mono at 16 kHz, fills missing drains with silence (KNEG-586), appends
//! the mix to a [`kw_audio_core::WavWriter`] and forwards both streams. A meeting
//! can run longer than memory, so nothing here holds the recording.
//!
//! Two things in this file exist because of defects rather than design.
//! [`Delivered`] folds only towards *having heard something*, because an idle
//! WASAPI loopback delivers no callback at all and "capture is broken" and "the
//! far end was quiet" would otherwise look identical (KNEG-38). And
//! [`RecorderExit`] is a `Drop` guard rather than a return value, because a
//! thread that panics returns nothing and the screen used to keep saying
//! "Recording" (KNEG-116).

use std::sync::mpsc as sync_mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kw_audio_core::meeting::MixFeed;
use kw_audio_core::{
    wav, Capture, LevelMeter, LevelReader, OutputRole, SystemCapture, SystemOutputs, Track,
    WavWriter,
};
use serde::Serialize;
use ts_rs::TS;

use kw_audio_core::CapturePermit;
use kw_meeting_core::feed;
use tokio::sync::{oneshot, watch};

use super::outputs::Outputs;
use super::{Sources, DRAIN_INTERVAL};

pub(super) enum RecorderCommand {
    /// Stop, patch the WAV header, and report the recording.
    Finish {
        reply: tokio::sync::oneshot::Sender<Result<Finished, String>>,
    },
    /// Release devices and close the writer. Discard performs deletion after saving notes.
    Cancel {
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
}

/// What a capture actually delivered over a meeting, as opposed to whether it
/// opened.
///
/// **The distinction KNEG-38 is about.** WASAPI loopback from an output device
/// with nothing playing delivers **no callback at all**, not a stream of zeros.
/// So at the API a capture that never worked and a call where nobody else spoke
/// are the same thing, and for a meeting recording that difference is the whole
/// point. `MeetingOutcome::NothingTranscribed` was where both landed, together
/// with a third case that is neither.
///
/// This does not make the first two distinguishable — nothing this side can,
/// and claiming otherwise would be the invention the rest of this file refuses.
/// What it does is *name* which of them happened, separate the third, and say
/// on screen why the first two look alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum Delivered {
    /// Never opened. [`Sources`] carries the reason.
    NotCaptured,
    /// Opened, and no callback ever arrived.
    ///
    /// On Windows this is what an idle output device produces, so it is the
    /// ordinary shape of a call where the other participants said nothing —
    /// and it is also what a capture that silently failed produces.
    Nothing,
    /// Delivered, and every sample was exactly zero.
    ///
    /// Distinct from [`Delivered::Nothing`]: something *was* playing, or the
    /// endpoint was producing buffers, and the content was digital silence.
    /// Muting at the application level looks like this; an idle device does
    /// not.
    Silence,
    /// Delivered, and at least one sample was not zero.
    ///
    /// The one that changes an outcome. Audio was captured and nothing was
    /// transcribed from it, which is not a quiet room and should not be
    /// reported as one.
    Audio,
}

impl Delivered {
    /// A neutral description for the saved meeting note.
    ///
    /// Facts only. In particular, `Nothing` does not say the capture failed:
    /// an idle WASAPI output endpoint produces the same result. The note keeps
    /// that ambiguity instead of turning an observation into a diagnosis.
    #[must_use]
    pub(super) const fn note_fact(self) -> &'static str {
        match self {
            Self::NotCaptured => "was not captured",
            Self::Nothing => "opened but delivered no audio blocks",
            Self::Silence => "delivered only digital silence",
            Self::Audio => "delivered non-silent audio",
        }
    }

    /// Fold one drained block into the running answer.
    ///
    /// Monotone by construction — `Nothing` to `Silence` to `Audio`, never
    /// back — so a single audible block over an hour of quiet still reports
    /// `Audio`. That is the direction that matters: the question is whether
    /// anything was ever heard, not whether the last few seconds were.
    #[must_use]
    fn plus(self, block: &[f32]) -> Self {
        match self {
            Self::NotCaptured | Self::Audio => self,
            Self::Nothing | Self::Silence => {
                if block.iter().any(|sample| *sample != 0.0) {
                    Self::Audio
                } else if block.is_empty() {
                    self
                } else {
                    Self::Silence
                }
            }
        }
    }
}

/// What a running meeting has stopped hearing, and how many seconds into the
/// recording (KNEG-708). An unplugged headset used to be written to the log
/// and nowhere else, while the meeting went on recording silence for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LostSources {
    pub microphone: Option<f64>,
    pub system_audio: Option<f64>,
    /// The sound outputs are recorded, and nothing has been heard on them for
    /// two minutes. Zero when nothing ever was. Often there is just nobody
    /// talking. But a call can also play on an output that isn't recorded, and
    /// nothing else shows that (KNEG-752).
    pub others_unheard: Option<f64>,
}

/// Why the recording can't be written right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum WriteFailure {
    /// The disk is full, or this account's share of it is. Freeing space ends
    /// it.
    DiskFull,
    Other,
}

impl From<&std::io::Error> for WriteFailure {
    fn from(error: &std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Other,
        }
    }
}

/// Whether the running meeting reaches its file. Each second is written as it
/// is recorded, and one that can't be written is lost, so the screens say so
/// while there is still something to do about it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecordingFile {
    /// Why nothing is being saved, while nothing is. Each new second is tried
    /// all the same, so saving goes on by itself once the disk takes it.
    pub failing: Option<WriteFailure>,
    /// Total seconds lost to failed writes, including the current failure.
    pub unwritten_seconds: f64,
    /// Minutes of recording there is room for, once that is under an hour.
    pub minutes_left: Option<u64>,
}

/// What a minute of the recording takes on disk: 16-bit mono at 16 kHz.
const BYTES_PER_MINUTE: u64 = wav::TARGET_SAMPLE_RATE as u64 * 2 * 60;
/// Room for fewer minutes than this is said on screen. An hour is about
/// 115 MB.
const LOW_ROOM: u64 = 60;
/// A meeting doesn't start with room for fewer minutes than this.
const LEAST_ROOM: u64 = 5;
/// How many drains pass between two looks at the free space.
const LOOK_EVERY: u32 = 30;
/// Why a meeting didn't start. A refusal, not a fault in a device.
pub(crate) const NO_ROOM: &str =
    "The disk has room for less than 5 minutes of recording. Free some space, then start again.";

/// How many drains in a row a microphone may deliver nothing before it counts
/// as gone. A working one delivers even when it is muted. Not asked of system
/// audio: an idle output delivers nothing at all (KNEG-38).
const MICROPHONE_PATIENCE: u32 = 5;

/// How many drains in a row without a sound on the outputs are worth a word.
/// About two minutes: one person can well talk alone for one.
const QUIET_FOR: u32 = 120;

/// When something was last heard on the sound outputs.
#[derive(Debug, Default)]
struct Hearing {
    /// How much had been recorded then.
    heard: f64,
    quiet: u32,
}

impl Hearing {
    /// After a drain, when the file held `recorded` seconds. While the default
    /// output is `missing`, silence says nothing about the others, so the time
    /// starts when it is recorded again.
    fn drained(&mut self, block: &[f32], recorded: f64, missing: bool) -> Option<f64> {
        if Delivered::Nothing.plus(block) == Delivered::Audio {
            *self = Self {
                heard: recorded,
                quiet: 0,
            };
        } else if missing {
            self.quiet = 0;
        } else {
            self.quiet = self.quiet.saturating_add(1);
        }
        (self.quiet >= QUIET_FOR).then_some(self.heard)
    }
}

/// Whether one capture is still there, from what each drain brought.
#[derive(Debug, Default)]
struct Presence {
    /// How much had been recorded when it last delivered.
    heard: f64,
    empty: u32,
    lost: Option<f64>,
}

impl Presence {
    /// After a drain. The capture was there when the file held `recorded`
    /// seconds. `gone` is final here: for system audio the recorder starts over
    /// once it is captured again. Silence past `patience` is taken back when
    /// audio arrives again.
    fn drained(
        &mut self,
        block: &[f32],
        gone: bool,
        recorded: f64,
        patience: Option<u32>,
    ) -> Option<f64> {
        if gone {
            self.lost.get_or_insert(recorded);
        } else if block.is_empty() {
            self.empty = self.empty.saturating_add(1);
            if patience.is_some_and(|drains| self.empty >= drains) {
                self.lost.get_or_insert(self.heard);
            }
        } else {
            *self = Self {
                heard: recorded,
                ..Self::default()
            };
        }
        self.lost
    }
}

/// What the recorder produced.
#[derive(Debug)]
pub(super) struct Finished {
    pub(super) path: std::path::PathBuf,
    pub(super) duration_seconds: f64,
    /// Samples that exceeded full scale and were clamped by the encoder. See
    /// [`MixFeed`] on why this is counted rather than corrected.
    pub(super) clipped: u64,
    /// What the microphone actually delivered. See [`Delivered`].
    pub(super) mic_delivered: Delivered,
    /// What the system-audio capture actually delivered. See [`Delivered`].
    pub(super) system_delivered: Delivered,
    /// Audio that could not be written to the file; `None` when every block
    /// was (KNEG-603).
    pub(super) unwritten: Option<Unwritten>,
    pub(super) lost: LostSources,
    /// When system audio was lost and came back, in seconds into the recording.
    /// The screen takes that back, and the note keeps it.
    pub(super) system_gaps: Vec<(f64, f64)>,
}

/// Audio a meeting recorded and could not write to its file: a failed disk
/// write, such as a full disk (KNEG-603). Nothing can rebuild it, and the file
/// is that much shorter than the meeting, so the note and the outcome say so.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Unwritten {
    pub(super) seconds: f64,
    /// The first write's error. While the disk stays full, every later write
    /// fails the same way.
    pub(super) first_error: String,
}

impl Unwritten {
    /// What `writer` failed to write, if anything, and the first error.
    fn from_writer(writer: &WavWriter, first_error: Option<String>) -> Option<Self> {
        (writer.lost_samples() > 0).then(|| Self {
            seconds: unwritten_seconds(writer),
            first_error: first_error.unwrap_or_else(|| "unknown".to_owned()),
        })
    }
}

/// How many seconds `writer` was given and could not write.
fn unwritten_seconds(writer: &WavWriter) -> f64 {
    seconds(writer.lost_samples())
}

/// How long so many samples of the recording last.
#[allow(clippy::cast_precision_loss)]
fn seconds(samples: u64) -> f64 {
    samples as f64 / f64::from(wav::TARGET_SAMPLE_RATE)
}

/// Log a failed write to the recording, and keep the first one's error.
fn keep_first_error(error: &std::io::Error, first: &mut Option<String>) {
    tracing::error!(%error, "could not append to the meeting recording");
    first.get_or_insert_with(|| error.to_string());
}

/// How the recorder thread ended, written by the thread itself on its way out.
///
/// **Inferring this from the audio channel closing was the whole of KNEG-116.**
/// `pump` returns `Ok` when its channel closes, which at Stop is exactly right
/// and at any other time means the thread went. That reading was true and not
/// specific enough: it could not tell a thread that returned on purpose from
/// one that unwound, so a panicked recorder was reported with a state whose
/// first word claimed a recording that had stopped.
///
/// A `Drop` guard rather than a line on each return path. `record` has five
/// exits and **a panic is not one of them**, so anything written at the returns
/// would miss the only case worth a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecorderEnd {
    /// Returned: `Finish`, `Cancel`, or the command channel disconnecting.
    OnPurpose,
    /// Unwound. Nothing is recording, and nothing asked for that.
    Panicked,
}

/// Writes [`RecorderEnd`] as the recorder thread leaves, however it leaves.
///
/// **The drop order is load-bearing, and it is the same trick `Live::
/// transcript_failure` relies on.** This guard is the first binding in
/// `record`, and `audio` is a parameter; bindings drop in reverse order of
/// declaration, so the guard drops before the sender does. The cell is
/// therefore already written by the time the pump observes its channel close,
/// which is what makes reading the two together meaningful rather than a race.
pub(super) struct RecorderExit(Arc<OnceLock<RecorderEnd>>);

impl Drop for RecorderExit {
    fn drop(&mut self) {
        let _ = self.0.set(if std::thread::panicking() {
            RecorderEnd::Panicked
        } else {
            RecorderEnd::OnPurpose
        });
    }
}

/// What [`spawn_recorder`] hands back.
///
/// A struct since the fifth member (KNEG-371). It was a named tuple of four --
/// the audio stream, the command channel, what actually opened, and the
/// thread's own account of how it ended -- and the level readers made it one
/// too many to read by position.
#[derive(Debug)]
pub(super) struct Recorder {
    pub(super) audio: feed::Receiver,
    pub(super) commands: sync_mpsc::Sender<RecorderCommand>,
    pub(super) sources: Sources,
    pub(super) ended: Arc<OnceLock<RecorderEnd>>,
    pub(super) levels: Levels,
    pub(super) released: Arc<OnceLock<()>>,
    /// Changes when a capture stops. Closes with the thread.
    pub(super) lost: watch::Receiver<LostSources>,
    /// Changes when saving the audio stops or resumes, and when the disk is
    /// nearly full. Closes with the thread.
    pub(super) file: watch::Receiver<RecordingFile>,
}

/// How loud each capture is, for the Meetings page's meters (KNEG-371).
///
/// Each reader answers `None` once its captures are closed, which the recorder
/// thread does as it leaves -- by Finish, Cancel, a dropped meeting or a panic.
/// A sound output whose driver hangs is closed later, and reads as 0 until then.
#[derive(Debug)]
pub(super) struct Levels {
    pub(super) microphone: LevelReader,
    /// `None` when system audio was not captured.
    pub(super) system: Option<LevelReader>,
}

/// One open capture, as the recorder thread uses it.
///
/// The real ones are [`Capture`] and [`SystemCapture`]. The trait exists so
/// the runtime harness (`runtime_harness.rs`) can run this file's own thread
/// loop -- the writer, the mix and the forwarding -- with captures it
/// controls, rather than a second copy of the loop that would test the wrong
/// program.
pub(super) trait Source {
    fn play(&self) -> Result<(), String>;
    fn drain(&self) -> Track;
    /// The device has stopped for good.
    fn lost(&self) -> bool;
    fn level(&self) -> LevelReader;
    fn device_name(&self) -> Option<&str>;
    /// Whether the output this captures is still the default for `role`. Asked
    /// of system audio only, like the next one.
    fn on_default_output(&self, role: OutputRole) -> bool;
    /// Whether both capture one output, even if it was away in between.
    fn same_output(&self, other: &Self) -> bool;
}

impl Source for Capture {
    fn play(&self) -> Result<(), String> {
        Self::play(self).map_err(|error| error.to_string())
    }
    fn drain(&self) -> Track {
        Self::drain(self)
    }
    fn lost(&self) -> bool {
        self.device_lost()
    }
    fn level(&self) -> LevelReader {
        Self::level(self)
    }
    fn device_name(&self) -> Option<&str> {
        Self::device_name(self)
    }
    fn on_default_output(&self, _role: OutputRole) -> bool {
        true
    }
    fn same_output(&self, _other: &Self) -> bool {
        false
    }
}

impl Source for SystemCapture {
    fn play(&self) -> Result<(), String> {
        Self::play(self).map_err(|error| error.to_string())
    }
    fn drain(&self) -> Track {
        Self::drain(self)
    }
    fn lost(&self) -> bool {
        self.device_lost()
    }
    fn level(&self) -> LevelReader {
        Self::level(self)
    }
    fn device_name(&self) -> Option<&str> {
        None
    }
    fn on_default_output(&self, role: OutputRole) -> bool {
        Self::on_default_output(self, role)
    }
    fn same_output(&self, other: &Self) -> bool {
        Self::same_output(self, other)
    }
}

/// What the recorder thread opens, and how it waits between drains.
///
/// [`Cpal`] is the application's: the real devices, and a drain every
/// [`DRAIN_INTERVAL`]. The hooks exist for the runtime harness, which holds
/// each step until a test lets it go; they do nothing here. `write` and
/// `minutes_of_room` are the disk, so that the harness can fill it.
pub(super) trait Devices: Send + 'static {
    type Microphone: Source;
    type System: Source;
    /// Open, and start, the microphone. Errors are the device's own words.
    fn microphone(
        &mut self,
        name: Option<&str>,
        permit: CapturePermit,
    ) -> Result<Self::Microphone, String>;
    /// Open system audio: the output that is the default for `role` now. A
    /// meeting can open several one after another, and shows them all on one
    /// `meter`.
    fn system(
        &mut self,
        role: OutputRole,
        permit: CapturePermit,
        meter: LevelMeter,
    ) -> Result<Self::System, String>;
    /// Open the output of a capture that has ended once more.
    fn system_again(
        &mut self,
        ended: &Self::System,
        permit: CapturePermit,
        meter: LevelMeter,
    ) -> Result<Self::System, String>;
    /// The outputs that opened too late for the call that asked for them.
    fn late(&mut self) -> Vec<Self::System>;
    /// The next command, or a timeout when it is time to drain.
    fn next(
        &mut self,
        commands: &sync_mpsc::Receiver<RecorderCommand>,
    ) -> Result<RecorderCommand, sync_mpsc::RecvTimeoutError> {
        commands.recv_timeout(DRAIN_INTERVAL)
    }
    /// Write one block to the recording.
    fn write(&mut self, file: &mut std::fs::File, pcm: &[u8]) -> std::io::Result<()> {
        std::io::Write::write_all(file, pcm)
    }
    /// How many minutes of recording the disk under `directory` has room for;
    /// `None` when it won't say. Windows makes the folder with the first
    /// recording, so until then the folder above it answers.
    fn minutes_of_room(&mut self, directory: &std::path::Path) -> Option<u64> {
        directory
            .ancestors()
            .find_map(|folder| crate::recording_attach::available_bytes(folder).ok())
            .map(|free| free / BYTES_PER_MINUTE)
    }
    /// Just before the thread says whether it started.
    fn before_ready(&mut self) {}
    /// Just before Cancel deletes the recording.
    fn before_discard(&mut self) {}
    /// Just before the thread answers Finish or Cancel.
    fn before_reply(&mut self) {}
}

/// How long opening the microphone and the sound output may take together
/// before the recording starts, when there is nothing to miss yet. Start gives
/// up after ten seconds.
const PATIENCE_AT_START: Duration = Duration::from_secs(8);

/// The output gets at least this long, also after a slow microphone.
const LEAST_PATIENCE: Duration = Duration::from_secs(1);

/// How long to wait for a sound output's driver while it runs. The microphone's
/// audio waits in memory meanwhile, and so does Stop.
const PATIENCE_WHILE_RECORDING: Duration = Duration::from_secs(2);

/// How long to wait for a sound output's driver now. `starting` is when Start
/// asked for the devices.
fn patience(starting: Option<Instant>) -> Duration {
    starting.map_or(PATIENCE_WHILE_RECORDING, |since| {
        PATIENCE_AT_START
            .saturating_sub(since.elapsed())
            .max(LEAST_PATIENCE)
    })
}

/// The real captures.
#[derive(Debug, Default)]
pub(super) struct Cpal {
    outputs: SystemOutputs,
    /// When Start asked for the devices, until the output is asked for.
    starting: Option<Instant>,
}

impl Devices for Cpal {
    type Microphone = Capture;
    type System = SystemCapture;
    fn microphone(&mut self, name: Option<&str>, permit: CapturePermit) -> Result<Capture, String> {
        Capture::prepare(name, Some(permit)).map_err(|err| err.to_string())
    }
    fn system(
        &mut self,
        role: OutputRole,
        permit: CapturePermit,
        meter: LevelMeter,
    ) -> Result<SystemCapture, String> {
        let starting = self.starting.take();
        self.outputs
            .open_default(role, Some(permit), meter, patience(starting))
            .map_err(|err| {
                if starting.is_some() {
                    // The meeting goes on without an output and never asks
                    // again. Kept, one that opens late would stay open until
                    // Stop.
                    self.outputs = SystemOutputs::default();
                }
                err.to_string()
            })
    }
    fn system_again(
        &mut self,
        ended: &SystemCapture,
        permit: CapturePermit,
        meter: LevelMeter,
    ) -> Result<SystemCapture, String> {
        self.outputs
            .open_again(ended, Some(permit), meter, PATIENCE_WHILE_RECORDING)
            .map_err(|err| err.to_string())
    }
    fn late(&mut self) -> Vec<SystemCapture> {
        self.outputs.late()
    }
}

/// Start the capture thread.
///
/// Returns the audio channel and the command channel. The microphone is started
/// here, on the thread, because `cpal::Stream` is not `Send`. A sound output's
/// stream has a thread of its own ([`SystemOutputs`]).
///
/// `microphone` is the saved choice ([`crate::dictation::load_device`]), or
/// `None` for the system default; a choice that is not connected falls back to
/// the default (`kw_audio_core::Capture::start`).
pub(super) struct PendingRecorder {
    pub(super) prepared: oneshot::Receiver<Result<(), String>>,
    pub(super) activate: sync_mpsc::Sender<()>,
    pub(super) ended: Arc<OnceLock<RecorderEnd>>,
    pub(super) released: Arc<OnceLock<()>>,
    commands: sync_mpsc::Sender<RecorderCommand>,
    ready: oneshot::Receiver<Result<(Sources, Levels), String>>,
    audio: feed::Receiver,
    lost: watch::Receiver<LostSources>,
    file: watch::Receiver<RecordingFile>,
}

impl PendingRecorder {
    #[cfg(all(test, feature = "tauri-test"))]
    pub(super) fn stats(&self) -> feed::Stats {
        self.audio.stats()
    }

    pub(super) async fn playing(self) -> Result<Recorder, String> {
        let (sources, levels) = self
            .ready
            .await
            .map_err(|_| "The recorder stopped before reporting readiness.".to_owned())??;
        Ok(Recorder {
            audio: self.audio,
            commands: self.commands,
            ended: self.ended,
            released: self.released,
            lost: self.lost,
            file: self.file,
            sources,
            levels,
        })
    }
}

/// Set only after every capture's destructor has run. The writer may still be
/// patching the WAV header or waiting for the filesystem. A sound output whose
/// driver hangs, while opening or closing it, can still be open then: the closed
/// permit keeps it silent, and its thread closes it.
struct DevicesReleased(Arc<OnceLock<()>>);
impl Drop for DevicesReleased {
    fn drop(&mut self) {
        let _ = self.0.set(());
    }
}

struct Startup {
    permit: CapturePermit,
    prepared: oneshot::Sender<Result<(), String>>,
    activate: sync_mpsc::Receiver<()>,
    ready: oneshot::Sender<Result<(Sources, Levels), String>>,
    released: Arc<OnceLock<()>>,
    lost: watch::Sender<LostSources>,
    file: watch::Sender<RecordingFile>,
}

pub(super) fn spawn_recorder(
    path: std::path::PathBuf,
    system: bool,
    microphone: Option<String>,
    permit: CapturePermit,
    resumable: bool,
) -> Result<PendingRecorder, String> {
    let devices = Cpal {
        starting: Some(Instant::now()),
        ..Cpal::default()
    };
    spawn_recorder_with(devices, path, system, microphone, permit, resumable)
}

pub(super) fn spawn_recorder_with<D: Devices>(
    devices: D,
    path: std::path::PathBuf,
    system: bool,
    microphone: Option<String>,
    permit: CapturePermit,
    resumable: bool,
) -> Result<PendingRecorder, String> {
    let (audio_tx, audio) = feed::channel(resumable);
    let (commands, command_rx) = sync_mpsc::channel::<RecorderCommand>();
    let (ready_tx, ready) = oneshot::channel();
    let (prepared_tx, prepared) = oneshot::channel();
    let (activate, activation) = sync_mpsc::channel();
    let released = Arc::new(OnceLock::new());
    let ended = Arc::new(OnceLock::new());
    let (lost_tx, lost) = watch::channel(LostSources::default());
    let (file_tx, file) = watch::channel(RecordingFile::default());
    let startup = Startup {
        permit,
        prepared: prepared_tx,
        activate: activation,
        released: Arc::clone(&released),
        ready: ready_tx,
        lost: lost_tx,
        file: file_tx,
    };
    std::thread::Builder::new()
        .name("kw-meeting".to_owned())
        .spawn({
            let ended = Arc::clone(&ended);
            move || {
                record(
                    devices, path, system, microphone, audio_tx, command_rx, startup, &ended,
                )
            }
        })
        .map_err(|e| format!("could not start the recording thread: {e}"))?;
    Ok(PendingRecorder {
        prepared,
        activate,
        ready,
        audio,
        commands,
        ended,
        released,
        lost,
        file,
    })
}

#[allow(clippy::too_many_arguments)] // Each is a separate channel or resource the thread owns.
fn record<D: Devices>(
    mut devices: D,
    path: std::path::PathBuf,
    want_system: bool,
    microphone: Option<String>,
    mut audio: feed::Sender,
    commands: sync_mpsc::Receiver<RecorderCommand>,
    startup: Startup,
    ended: &Arc<OnceLock<RecorderEnd>>,
) {
    // First, so it is the last local dropped and therefore runs before `audio`
    // does. Every `return` below and every unwind goes through it.
    let _exit = RecorderExit(Arc::clone(ended));
    let Startup {
        permit,
        prepared,
        activate,
        ready,
        released,
        lost,
        file,
    } = startup;
    let released = DevicesReleased(released);
    if permit.cancelled() {
        return;
    }

    let _microphone_use = match crate::capture_interlock::CaptureInterlock::shared().recording() {
        Ok(lease) => lease,
        Err(error) => {
            let _ = prepared.send(Err(error));
            return;
        }
    };
    // Before the microphone opens: a meeting that can't be kept isn't started.
    let directory = path.parent().unwrap_or(&path);
    if devices
        .minutes_of_room(directory)
        .is_some_and(|minutes| minutes < LEAST_ROOM)
    {
        let _ = prepared.send(Err(NO_ROOM.to_owned()));
        return;
    }
    let mic = match devices.microphone(microphone.as_deref(), permit.clone()) {
        Ok(capture) => capture,
        Err(err) => {
            let _ = prepared.send(Err(format!("the microphone could not be opened: {err}")));
            return;
        }
    };

    // System audio is optional. A meeting with only the microphone is a real
    // meeting; one that refuses to start because the platform has no loopback
    // device is not an improvement.
    if permit.cancelled() {
        return;
    }
    // One meter, whichever outputs are captured later.
    let others = LevelMeter::new();
    let (mut system, mut system_reason) = if want_system {
        match devices.system(OutputRole::Ordinary, permit.clone(), others.clone()) {
            Ok(capture) => (Some(capture), None),
            Err(err) => {
                tracing::warn!(error = %err, "recording the microphone only");
                (None, Some(err.to_string()))
            }
        }
    } else {
        (
            None,
            Some("system audio was switched off for this meeting".to_owned()),
        )
    };

    if permit.cancelled() {
        return;
    }
    let mut writer = match WavWriter::create(&path, wav::TARGET_SAMPLE_RATE) {
        Ok(writer) => writer,
        Err(err) => {
            let _ = prepared.send(Err(format!("could not open the recording file: {err}")));
            return;
        }
    };

    devices.before_ready();
    if permit.cancelled()
        || prepared.send(Ok(())).is_err()
        || activate
            .recv_timeout(std::time::Duration::from_secs(8))
            .is_err()
        || !permit.accepting()
    {
        // No activation grant. Only this thread could have created this WAV.
        drop(writer);
        let _ = std::fs::remove_file(&path);
        let _ = kw_notes_core::recordings::companions::remove_for(&path);
        return;
    }
    if let Err(error) = mic.play() {
        drop(writer);
        let _ = std::fs::remove_file(&path);
        let _ = kw_notes_core::recordings::companions::remove_for(&path);
        let _ = ready.send(Err(format!("The microphone could not start: {error}")));
        return;
    }
    if permit.accepting() {
        if let Some(output) = system.as_ref() {
            if let Err(error) = output.play() {
                system = None;
                system_reason = Some(error);
            }
        }
    }
    let levels = Levels {
        microphone: mic.level(),
        system: system.as_ref().map(Source::level),
    };
    if permit.accepting() {
        let _ = ready.send(Ok((
            Sources {
                microphone: true,
                microphone_name: mic.device_name().map(str::to_owned),
                system_audio: system.is_some(),
                system_audio_reason: system_reason,
            },
            levels,
        )));
    } else {
        let _ = ready.send(Err("Capture was cancelled during activation.".into()));
    }

    let mut mixer = MixFeed::new();
    let mut outputs = system.map(|capture| Outputs::new(capture, others));

    // What each capture has actually delivered so far. Started from what was
    // opened rather than from `Nothing`, so a source that was never asked for
    // is never reported as one that fell silent.
    let mut mic_delivered = Delivered::Nothing;
    let mut system_delivered = if outputs.is_some() {
        Delivered::Nothing
    } else {
        Delivered::NotCaptured
    };

    let mut mic_presence = Presence::default();
    let mut system_presence = Presence::default();
    let mut hearing = Hearing::default();
    let mut system_gaps: Vec<(f64, f64)> = Vec::new();
    // Where the last two drains ended in the file.
    let mut ends = [0.0; 2];
    // Drains until the free space is looked at again.
    let mut look_in = 0_u32;

    // The first failed write, for the note: the writer counts what was lost.
    let mut write_error: Option<String> = None;

    // A closure so the tick and the final drain cannot diverge.
    let mut drain_once = |devices: &mut D,
                          writer: &mut WavWriter,
                          mixer: &mut MixFeed,
                          outputs: &mut Option<Outputs<D::System>>,
                          last: bool,
                          mic_delivered: &mut Delivered,
                          system_delivered: &mut Delivered,
                          write_error: &mut Option<String>| {
        // Downmixed and brought to one rate here, because the two devices need
        // not agree: a 44.1 kHz microphone and a 48 kHz output endpoint is an
        // ordinary pairing, and mixing them without a common rate would drift.
        // 16 kHz because that is what the file on disk is for -- the
        // whole-recording pass at the end -- and a provider wanting something
        // else gets it from the pump.
        let mic_track = mic.drain();
        let mic_mono = wav::resample_to_target(
            &wav::to_mono(&mic_track.samples, mic_track.channels),
            mic_track.sample_rate,
        );

        let due = mixer.due(mic_mono.len());
        let system_mono = outputs
            .as_mut()
            .map_or_else(Vec::new, |outputs| outputs.drain(due, last));

        // Folded from the per-source blocks rather than from the mix, because
        // the mix is the sum: a silent system feed under a live microphone is
        // indistinguishable there, and telling those apart is the point.
        *mic_delivered = mic_delivered.plus(&mic_mono);
        *system_delivered = system_delivered.plus(&system_mono);

        // An idle loopback delivers no blocks, so missing audio is silence for
        // this drain rather than a reason to hold the microphone (KNEG-586).
        let mixed = mixer.push_tick(&mic_mono, &system_mono);
        let written = writer.append_with(&mixed, |target, pcm| devices.write(target, pcm));
        // The place in the file. What can't be written isn't in it, so it never
        // goes back.
        let end = seconds(writer.samples());
        // The outputs are looked at after a drain, and what that finds is read
        // in the next. It had changed since the look before.
        let [changed_at, last_end] = ends;
        ends = [last_end, end];
        let missing = outputs.as_ref().is_some_and(Outputs::missing);
        let others_unheard = hearing.drained(&system_mono, end, missing);
        let now = LostSources {
            microphone: mic_presence.drained(&mic_mono, mic.lost(), end, Some(MICROPHONE_PATIENCE)),
            others_unheard: others_unheard.filter(|_| outputs.is_some()),
            system_audio: outputs.as_ref().and_then(|outputs| {
                if !outputs.missing() {
                    // Captured again, even if nothing plays yet.
                    system_presence = Presence::default();
                }
                // Timed from when it went missing, said once it counts as lost.
                system_presence
                    .drained(&system_mono, outputs.missing(), changed_at, None)
                    .filter(|_| outputs.lost())
            }),
        };
        lost.send_if_modified(|held| {
            if let (Some(from), None) = (held.system_audio, now.system_audio) {
                system_gaps.push((from, changed_at));
            }
            let changed = *held != now;
            *held = now;
            changed
        });
        let before = *file.borrow();
        let failing = match &written {
            Err(error) => Some(WriteFailure::from(error)),
            // An empty mix never touches the file. Keep the last failure
            // until a write succeeds or confirmed input loss takes priority.
            Ok(()) if mixed.is_empty() && now.microphone.is_none() => before.failing,
            Ok(()) => None,
        };
        let minutes_left = if look_in == 0 || before.failing != failing {
            look_in = LOOK_EVERY;
            devices
                .minutes_of_room(directory)
                .filter(|minutes| *minutes < LOW_ROOM)
        } else {
            before.minutes_left
        };
        // Status reads (including /v1/status) see every loss. Wake the windows
        // immediately on transitions, then about every five seconds as it grows.
        // Publish before the captions stop so a reader can already see why.
        file.send_if_modified(|held| {
            let lost = unwritten_seconds(writer);
            let notify = held.failing != failing
                || held.minutes_left != minutes_left
                || (held.unwritten_seconds != lost && look_in.is_multiple_of(5));
            *held = RecordingFile {
                failing,
                unwritten_seconds: lost,
                minutes_left,
            };
            notify
        });
        look_in -= 1;
        if let Err(error) = written {
            keep_first_error(&error, write_error);
            audio.write_failed();
        }
        audio.offer(mic_mono, system_mono);
    };

    loop {
        match devices.next(&commands) {
            Ok(RecorderCommand::Finish { reply }) => {
                drain_once(
                    &mut devices,
                    &mut writer,
                    &mut mixer,
                    &mut outputs,
                    true,
                    &mut mic_delivered,
                    &mut system_delivered,
                    &mut write_error,
                );
                let lost_at_stop = *lost.borrow();
                // Release every device before closing the WAV or acknowledging Stop.
                drop(outputs);
                drop(mic);
                drop(released);
                let tail = mixer.flush();
                if let Err(error) = writer.append(&tail) {
                    keep_first_error(&error, &mut write_error);
                    audio.write_failed();
                }
                let clipped = mixer.clipped();
                let unwritten = Unwritten::from_writer(&writer, write_error.take());
                let result = writer
                    .finish()
                    .map_err(|e| format!("could not close the recording: {e}"))
                    .map(|samples| Finished {
                        path: path.clone(),
                        duration_seconds: wav::duration_ms(
                            usize::try_from(samples).unwrap_or(usize::MAX),
                            wav::TARGET_SAMPLE_RATE,
                        ) as f64
                            / 1_000.0,
                        clipped,
                        mic_delivered,
                        system_delivered,
                        unwritten,
                        lost: lost_at_stop,
                        system_gaps,
                    });
                devices.before_reply();
                let _ = reply.send(result);
                // Closing this feed lets the provider finalize the transcript.
                // Keep it open until the WAV close outcome has been delivered.
                drop(audio);
                return;
            }
            Ok(RecorderCommand::Cancel { reply }) => {
                drop(outputs);
                drop(mic);
                drop(released);
                drop(writer);
                devices.before_discard();
                // Discard owns deletion only after the typed-note transaction
                // commits. The device thread only witnesses release here.
                devices.before_reply();
                let _ = reply.send(Ok(()));
                return;
            }
            Err(sync_mpsc::RecvTimeoutError::Timeout) => {
                drain_once(
                    &mut devices,
                    &mut writer,
                    &mut mixer,
                    &mut outputs,
                    false,
                    &mut mic_delivered,
                    &mut system_delivered,
                    &mut write_error,
                );
                // After the write, because opening a device can take a while.
                // The microphone's own buffer holds what is said meanwhile.
                if let Some(outputs) = &mut outputs {
                    outputs.follow(&mut devices, &permit);
                }
            }
            Err(sync_mpsc::RecvTimeoutError::Disconnected) => {
                // An activation timeout or a lost owner is never an explicit Discard.
                permit.close();
                drain_once(
                    &mut devices,
                    &mut writer,
                    &mut mixer,
                    &mut outputs,
                    true,
                    &mut mic_delivered,
                    &mut system_delivered,
                    &mut write_error,
                );
                drop(outputs);
                drop(mic);
                drop(released);
                if writer.append(&mixer.flush()).is_err() {
                    audio.write_failed();
                }
                drop(audio);
                let _ = writer.finish();
                return;
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    // The state machine and the outcome live in the parent: what the recorder
    // reports and what the screen says about it are two facts, and these tests
    // are about the seam between them.
    use super::super::{
        close_recorder, failed_message, is_this_session, live_state, live_transcript_ended,
        pump_result, MeetingState, PumpFailure, PumpResult,
    };
    use kw_meeting_core::{MeetingError, MeetingTranscript};

    /* ------------------------------------------------- a capture that stops */

    #[test]
    fn a_microphone_that_reports_its_own_end_is_lost_from_then_on() {
        let mut mic = Presence::default();
        assert_eq!(mic.drained(&[0.1], false, 1.0, Some(5)), None);
        assert_eq!(mic.drained(&[], true, 1.0, Some(5)), Some(1.0));
        assert_eq!(mic.drained(&[], true, 9.0, Some(5)), Some(1.0));
    }

    /// Start gives up after ten seconds, whichever device took them. An output
    /// that works needs less than one.
    #[test]
    fn at_start_the_microphone_and_the_output_share_one_wait() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
        assert!(patience(ago(0)) > Duration::from_secs(7));
        assert!(patience(ago(3)) <= Duration::from_secs(5));
        assert_eq!(patience(ago(9)), Duration::from_secs(1));
        assert_eq!(patience(None), Duration::from_secs(2), "while recording");
    }

    #[test]
    fn a_microphone_that_goes_quiet_without_a_word_is_lost_until_it_delivers() {
        let mut mic = Presence::default();
        mic.drained(&[0.0], false, 3.0, Some(5));
        for _ in 0..4 {
            assert_eq!(mic.drained(&[], false, 3.0, Some(5)), None);
        }
        assert_eq!(
            mic.drained(&[], false, 8.0, Some(5)),
            Some(3.0),
            "since it was last heard, not since it was noticed"
        );
        assert_eq!(mic.drained(&[0.0], false, 9.0, Some(5)), None, "it is back");
        assert_eq!(mic.drained(&[], false, 9.0, Some(5)), None);
    }

    #[test]
    fn idle_system_audio_is_never_lost_for_being_quiet() {
        let mut system = Presence::default();
        for _ in 0..1_000 {
            assert_eq!(system.drained(&[], false, 0.0, None), None);
        }
        assert_eq!(system.drained(&[], true, 7.0, None), Some(7.0));
    }

    #[test]
    fn a_full_disk_is_told_from_other_failed_writes() {
        use std::io::{Error, ErrorKind};
        let full = Error::from_raw_os_error(if cfg!(windows) { 112 } else { 28 });
        assert_eq!(WriteFailure::from(&full), WriteFailure::DiskFull);
        let quota = Error::from(ErrorKind::QuotaExceeded);
        assert_eq!(WriteFailure::from(&quota), WriteFailure::DiskFull);
        let gone = Error::from(ErrorKind::NotFound);
        assert_eq!(WriteFailure::from(&gone), WriteFailure::Other);
    }

    /// Windows makes the recordings folder with the first recording.
    #[test]
    fn the_room_on_a_disk_is_known_before_the_folder_exists() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not-made-yet").join("meetings");
        assert!(Cpal::default().minutes_of_room(&folder).is_some());
    }

    /* ----------------------------------------------------------- the meters */

    /// The levels the ready message carries are the open captures' own, and
    /// they end with the recorder thread, so the microphone's meter cannot
    /// outlive it (KNEG-371); and `Sources` names the microphone the capture
    /// opened (KNEG-364). Opens the real default microphone, as
    /// `dictation`'s microphone-thread tests do, into a temporary file that
    /// Cancel deletes; on a machine with no microphone the start fails and
    /// there is nothing to measure. Ignored so `cargo test` never opens the
    /// microphone on its own: run it by hand with `--ignored`.
    #[test]
    #[ignore = "opens the real microphone"]
    fn the_meters_are_the_captures_own_and_end_with_the_recorder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("meters.wav");
        let permit = CapturePermit::default();
        let Ok(mut pending) = spawn_recorder(path.clone(), false, None, permit.clone(), true)
        else {
            return;
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        if !matches!(runtime.block_on(&mut pending.prepared), Ok(Ok(()))) {
            return;
        }
        assert!(permit.grant(std::time::Duration::from_secs(10)));
        pending.activate.send(()).unwrap();
        let recorder = runtime.block_on(pending.playing()).unwrap();

        assert!(
            recorder.levels.system.is_none(),
            "system audio was not asked for, so it has no meter"
        );
        assert!(
            recorder
                .sources
                .microphone_name
                .as_deref()
                .is_some_and(|name| !name.is_empty()),
            "the microphone that opened is named: {:?}",
            recorder.sources.microphone_name
        );
        assert!(
            recorder.levels.microphone.take().is_some(),
            "the microphone's capture is open"
        );

        let (reply, deleted) = tokio::sync::oneshot::channel();
        recorder
            .commands
            .send(RecorderCommand::Cancel { reply })
            .unwrap();
        deleted.blocking_recv().unwrap().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while recorder.levels.microphone.take().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the microphone's meter outlived the cancelled recording"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(path.exists(), "The discard receipt owns deletion");
    }

    /* --------------------------------------------------- what was delivered */

    /// An empty block is not silence, and that is the whole distinction.
    ///
    /// WASAPI loopback from an idle output device produces no callback, so the
    /// drain finds nothing to fold. Reading that as "a block of silence" would
    /// collapse the two cases KNEG-38 exists to keep apart before anything
    /// downstream could see them.
    #[test]
    fn nothing_delivered_is_not_the_same_as_silence_delivered() {
        assert_eq!(Delivered::Nothing.plus(&[]), Delivered::Nothing);
        assert_eq!(Delivered::Nothing.plus(&[0.0, 0.0]), Delivered::Silence);
    }

    /// Once something has been heard, it stays heard.
    ///
    /// The question is whether anything was ever audible over the meeting, not
    /// whether the last few seconds were. An hour of silence after one spoken
    /// word must still report `Audio`, or a meeting that went quiet at the end
    /// would be reported as one nobody spoke in.
    #[test]
    fn hearing_something_once_is_not_undone_by_silence_after_it() {
        let heard = Delivered::Nothing.plus(&[0.0, 0.2, 0.0]);
        assert_eq!(heard, Delivered::Audio);
        assert_eq!(heard.plus(&[0.0; 16]), Delivered::Audio);
        assert_eq!(heard.plus(&[]), Delivered::Audio);
    }

    /// A source that was never opened is never reported as one that fell
    /// silent.
    ///
    /// `NotCaptured` is a different answer from `Nothing`, and the difference
    /// is whether there is anything to look into: a meeting recorded without
    /// system audio has a reason on `Sources` and no defect behind it.
    #[test]
    fn a_source_that_was_not_captured_stays_that_way() {
        assert_eq!(Delivered::NotCaptured.plus(&[]), Delivered::NotCaptured);
        assert_eq!(
            Delivered::NotCaptured.plus(&[0.0, 0.5]),
            Delivered::NotCaptured
        );
    }

    /// An app that is muted delivers zeros, and that is no sound either.
    #[test]
    fn digital_silence_is_not_hearing_anybody() {
        let mut hearing = Hearing::default();
        assert_eq!(hearing.drained(&[0.0, 0.1], 1.0, false), None);
        for drain in 1..QUIET_FOR {
            let heard = hearing.drained(&[0.0; 4], 1.0 + f64::from(drain), false);
            assert_eq!(heard, None);
        }
        assert_eq!(hearing.drained(&[], 200.0, false), Some(1.0));
        assert_eq!(hearing.drained(&[0.1], 201.0, false), None);
    }

    /// Silence then sound is `Audio`; the fold only ever moves one way.
    #[test]
    fn the_fold_only_moves_towards_having_heard_something() {
        let quiet = Delivered::Nothing.plus(&[0.0; 8]);
        assert_eq!(quiet, Delivered::Silence);
        assert_eq!(quiet.plus(&[0.0, -0.4]), Delivered::Audio);
    }

    /// A live transcript that died must not put the tray out.
    ///
    /// The recording is still running, so the one indicator the brief actually
    /// requires has to stay lit. This is the rule `emit_state` asks, in the one
    /// place a new variant has to answer it.
    #[test]
    fn every_state_but_idle_is_a_running_session() {
        assert!(!MeetingState::Idle.is_running());
        assert!(MeetingState::Recording.is_running());
        assert!(MeetingState::RecordingWithoutTranscript.is_running());
        // Especially this one. Whatever was captured before the thread went is
        // on disk, and a state that hid Stop would throw it away in order to
        // report that the recording stopped.
        assert!(MeetingState::Stalled.is_running());
        assert!(MeetingState::Finishing.is_running());
    }

    #[test]
    fn a_healthy_session_is_reported_as_recording() {
        assert_eq!(live_state(false, false, None), MeetingState::Recording);
    }

    /// A recorder that returned on purpose is not a stalled meeting.
    ///
    /// Reachable while a session is held only in the instant `stop` has asked
    /// the thread to finish and has not yet taken the session. Reporting that
    /// as `Stalled` would put a failure on screen for a Stop the user pressed.
    #[test]
    fn a_recorder_that_left_on_purpose_is_not_a_failure() {
        assert_eq!(
            live_state(false, false, Some(RecorderEnd::OnPurpose)),
            MeetingState::Recording
        );
    }

    #[test]
    fn an_announced_failure_changes_what_the_screen_says() {
        assert_eq!(
            live_state(true, false, None),
            MeetingState::RecordingWithoutTranscript
        );
    }

    /// KNEG-116 in one assertion: the word that led the state was false.
    ///
    /// A panicked recorder ends the audio channel, the pump returns `Ok`, and
    /// before this the answer was `RecordingWithoutTranscript` — whose first
    /// word claims the one thing that had definitely stopped. The recorder's
    /// own report is what makes the difference sayable.
    #[test]
    fn a_recorder_that_panicked_is_not_still_recording() {
        assert_eq!(
            live_state(false, false, Some(RecorderEnd::Panicked)),
            MeetingState::Stalled
        );
        // And it wins over the transcription signals, because those are about
        // the transcript and this is about whether anything is being captured.
        assert_eq!(
            live_state(true, true, Some(RecorderEnd::Panicked)),
            MeetingState::Stalled
        );
    }

    /// The backstop, and the reason `pump.is_finished()` is consulted at all.
    ///
    /// The announcement is written by the pump's own task before it returns, so
    /// the handle cannot finish first. A finished pump with nothing announced
    /// therefore means one thing only: the task panicked, or it was aborted.
    /// There is no provider sentence for either, and "recording, transcript
    /// running" would still be the wrong thing to say.
    #[test]
    fn a_pump_that_vanished_without_a_word_is_still_not_a_working_transcript() {
        assert_eq!(
            live_state(false, true, None),
            MeetingState::RecordingWithoutTranscript
        );
    }

    /// The mid-meeting sentence and the sentence at Stop are the same sentence.
    ///
    /// Two call sites, one formatter -- the point being that a user who reads
    /// the indicator and then reads the outcome is not told two different
    /// stories about one failure.
    #[test]
    fn the_indicator_and_the_outcome_use_one_sentence() {
        let fault = MeetingError::ProviderFault {
            provider: "openai-realtime".to_owned(),
            detail: "on the system audio stream the provider reported: The Realtime \
                     Beta API is no longer supported."
                .to_owned(),
        };

        let announced = live_transcript_ended(Err(&fault), None);
        let at_stop = pump_result(Ok(Err(Box::new(PumpFailure {
            error: fault,
            retained: MeetingTranscript::default(),
        }))))
        .1
        .unwrap();
        assert_eq!(announced, at_stop);
        assert!(announced.contains("Realtime Beta API"), "{announced}");
    }

    /// The `Ok` arm names the recorder, because that is what it means.
    ///
    /// Three sentences, not one, and the difference is the whole of KNEG-116:
    /// the thread saying *how* it left is a different fact from its channel
    /// having closed, and only one of the three is a failure.
    #[test]
    fn what_ended_the_recorder_changes_what_is_said_about_it() {
        let unknown = live_transcript_ended(Ok(()), None);
        assert!(unknown.contains("recording thread"), "{unknown}");
        assert!(unknown.contains("nothing further"), "{unknown}");

        let panicked = live_transcript_ended(Ok(()), Some(RecorderEnd::Panicked));
        assert!(panicked.contains("unexpectedly"), "{panicked}");
        // The recording is the artefact that cannot be recreated, so the
        // sentence has to say it survived and how to get it.
        assert!(panicked.contains("still on disk"), "{panicked}");
        assert!(panicked.contains("Stop"), "{panicked}");

        let on_purpose = live_transcript_ended(Ok(()), Some(RecorderEnd::OnPurpose));
        assert!(!on_purpose.contains("unexpectedly"), "{on_purpose}");

        // All three are distinct: a formatter that collapsed two of them would
        // pass every assertion above.
        assert_ne!(unknown, panicked);
        assert_ne!(unknown, on_purpose);
        assert_ne!(panicked, on_purpose);
    }

    /// The guard writes the reason, and writes a different one when unwinding.
    ///
    /// The mechanism the rest of this rests on, tested on a real thread rather
    /// than reasoned about: a `Drop` impl that reads `std::thread::panicking()`
    /// is easy to write backwards and impossible to see is backwards.
    #[test]
    fn the_recorder_guard_can_tell_a_panic_from_a_return() {
        let calm: Arc<OnceLock<RecorderEnd>> = Arc::new(OnceLock::new());
        {
            let _exit = RecorderExit(Arc::clone(&calm));
        }
        assert_eq!(calm.get().copied(), Some(RecorderEnd::OnPurpose));

        let panicked: Arc<OnceLock<RecorderEnd>> = Arc::new(OnceLock::new());
        let cell = Arc::clone(&panicked);
        let joined = std::thread::spawn(move || {
            let _exit = RecorderExit(cell);
            #[allow(clippy::panic)]
            {
                panic!("the recorder went");
            }
        })
        .join();
        assert!(joined.is_err(), "the thread was supposed to unwind");
        assert_eq!(panicked.get().copied(), Some(RecorderEnd::Panicked));
    }

    /// The race `stop` opens, and the reason identity is checked rather than
    /// presence.
    ///
    /// `stop` takes the session out and then spends the whole-file pass outside
    /// the lock, so `start` can begin a second meeting while the first is still
    /// finishing. A pump task arriving late would otherwise find *a* session and
    /// mark a healthy new meeting as having lost its transcript.
    #[test]
    fn a_late_ending_cannot_be_pinned_on_the_next_meeting() {
        let mine: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let next: Arc<OnceLock<String>> = Arc::new(OnceLock::new());

        assert!(is_this_session(Some(&mine), &mine), "its own session");
        assert!(
            !is_this_session(Some(&next), &mine),
            "a session that started while this one was finishing"
        );
        assert!(
            !is_this_session(None, &mine),
            "stop or cancel already took it, so the ending is the one they asked for"
        );
    }

    #[test]
    fn a_pump_that_finished_hands_its_transcript_straight_back() {
        let transcript = MeetingTranscript {
            duration_seconds: 12.0,
            reconnects: 1,
            ..MeetingTranscript::default()
        };
        assert_eq!(pump_result(Ok(Ok(transcript.clone()))), (transcript, None));
    }

    #[tokio::test]
    async fn a_provider_fault_becomes_a_sentence_rather_than_taking_stop_out_early() {
        // `stop` used to `?` here. That left `Live` already taken, the runtime
        // idle, and the screen on "Recording" with no working button on it --
        // `guard` in `useRefresh.ts` does not reload when a mutation throws, so
        // the frontend stayed on `finishing`, where Stop and Discard are not
        // rendered and Start is disabled. Only a restart cleared it.
        //
        // The words are the real ones, from the meeting of 2026-08-28.
        let reason = pump_result(Ok(Err(Box::new(PumpFailure {
            retained: MeetingTranscript::default(),
            error: MeetingError::ProviderFault {
                provider: "openai-realtime".to_owned(),
                detail: "on the system audio stream the provider reported: The Realtime Beta API \
                     is no longer supported."
                    .to_owned(),
            },
        }))))
        .1
        .unwrap();

        assert!(reason.contains("openai-realtime"), "{reason}");
        assert!(reason.contains("Realtime Beta API"), "{reason}");
        assert!(
            reason.contains("system audio"),
            "which of the two sockets died is part of the answer: {reason}"
        );
    }

    #[tokio::test]
    async fn a_pump_that_panicked_is_a_sentence_too_rather_than_a_stuck_screen() {
        let handle: tokio::task::JoinHandle<PumpResult> =
            tokio::spawn(async { panic!("the pump panicked") });
        let reason = pump_result(handle.await).1.unwrap();
        assert!(reason.contains("the transcription task failed"), "{reason}");
    }

    #[test]
    fn a_failed_meeting_still_says_where_the_recording_is() {
        // The WAV is the artefact that cannot be recreated -- a note can be
        // rebuilt from it by hand, and the meeting cannot be held again. Same
        // shape as the failure message `keep` already had for a note that could
        // not be saved.
        let message = failed_message(
            "C:/x/20260828-135901.wav",
            "openai-realtime accepted the connection and then stopped transcribing: boom.",
        );
        assert!(message.starts_with("The recording is at "), "{message}");
        assert!(message.contains("20260828-135901.wav"), "{message}");
        assert!(message.contains("stopped transcribing"), "{message}");
    }

    #[tokio::test]
    async fn a_recorder_that_has_already_stopped_is_reported_rather_than_waited_for() {
        // The channel's receiver is dropped with the thread, which is what a
        // recorder that died looks like from here. This was the first of `stop`'s
        // three `?`s.
        let (commands, receiver) = sync_mpsc::channel::<RecorderCommand>();
        drop(receiver);
        let reason = close_recorder(&commands).await.unwrap_err();
        assert!(reason.contains("already stopped"), "{reason}");
    }
}
