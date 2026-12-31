//! Capturing what the speakers are playing.
//!
//! This is what blocks meeting transcription — not the echo-cancellation helper,
//! which only matters when someone is on speakers rather than headphones. Half a
//! meeting is the other people talking, and without this it is not recorded.
//!
//! # The finding that made this small
//!
//! The plan for this module called for the `wasapi` crate on Windows, replacing
//! upstream's 634-line `windows-system-audio-helper.c`. That turned out to be
//! unnecessary: **`cpal`, which this crate already depends on, does WASAPI
//! loopback.** Its own documentation says so — "if you use a WASAPI output device
//! as an input device it will transparently enable loopback mode". So the Windows
//! implementation is: find the default *output* device, open an *input* stream on
//! it. No new dependency, no C, and it reuses the buffer, gate and encode path
//! that microphone capture already uses and that is already tested.
//!
//! The same trick reaches Linux for free. PulseAudio and PipeWire both expose a
//! `.monitor` source per sink, and those appear in `cpal`'s device list as
//! ordinary inputs — so finding one by name is a real mechanism rather than a
//! stub. It is written and **unverified**: there is no Linux machine here.
//!
//! macOS has no equivalent. `AudioHardwareCreateProcessTap` (14.4 and later) or a
//! user-installed virtual device is required, and `cpal` exposes neither.
//! [`support`] says so rather than returning an empty device list and letting the
//! caller guess.
//!
//! # What this module will not do
//!
//! It does not hide that it is recording. The overlay is shown for system audio
//! exactly as it is for the microphone — see `docs/SECURITY.md`. Capturing what
//! the speakers are playing without the local user knowing is the behaviour the
//! brief rules out by name, and the mechanism here would be perfectly capable of
//! it.

use std::time::Duration;

#[cfg(any(target_os = "windows", target_os = "linux"))]
use cpal::traits::HostTrait as _;
use cpal::traits::{DeviceTrait as _, StreamTrait as _};

use crate::capture::CaptureError;
use crate::level::{rms_peak, LevelMeter, LevelReader};
use crate::mix::Track;

mod hosted;

use hosted::{Hosted, Kept, Opener, Shared};

/// Whether this platform can capture system audio, and how.
///
/// Four states rather than a boolean, for the same reason
/// `overlay::CaptureExclusion` has four: "the platform cannot" and "the platform
/// can and this machine has no such device" are different problems with
/// different fixes, and neither is "it works".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum SystemAudioSupport {
    /// A device was found and a stream can be opened on it.
    Available {
        /// The mechanism, named so the user can recognise it.
        mechanism: &'static str,
        /// The device that will be captured.
        device: String,
        /// True where the mechanism has never been run on real hardware by
        /// anyone working on this project. Reported, not hidden.
        unverified: bool,
    },
    /// The platform supports it and this machine offers no such device.
    NoDevice {
        mechanism: &'static str,
        reason: String,
    },
    /// The platform cannot do this at all.
    Unsupported { reason: String },
}

impl SystemAudioSupport {
    /// Whether a caller may offer system audio as an option.
    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }

    /// A short phrase for a settings screen.
    #[must_use]
    pub const fn summary(&self) -> &'static str {
        match self {
            Self::Available {
                unverified: false, ..
            } => "Available",
            Self::Available {
                unverified: true, ..
            } => "Available, never tested on this platform",
            Self::NoDevice { .. } => "No device on this computer offers it",
            Self::Unsupported { .. } => "Not supported on this system",
        }
    }
}

/// The mechanism this platform would use, and whether anyone has run it.
///
/// A `const` pair rather than three `cfg` blocks in every function, so the
/// per-platform decision is in one place and the rest of the module is not
/// conditional.
const fn mechanism() -> Option<(&'static str, bool)> {
    #[cfg(target_os = "windows")]
    {
        // Only the first is looked up for the report. Asking the second for its
        // name can take time, and must not make the first look missing.
        Some((
            "WASAPI loopback on the default output device (and on the one for calls, if that is another)",
            false,
        ))
    }
    #[cfg(target_os = "linux")]
    {
        // PulseAudio and PipeWire both publish a `.monitor` source per sink.
        Some(("a PulseAudio or PipeWire monitor source", true))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

/// Why macOS cannot, said once.
const MACOS_REASON: &str =
    "macOS has no loopback device by default. Capturing system audio needs either \
     AudioHardwareCreateProcessTap, which is macOS 14.4 and later and is not exposed by the audio \
     library this application uses, or a virtual audio device the user installs themselves. \
     Neither is something this build can arrange, so it says so rather than offering an option \
     that would record silence.";

/// What an output is the default for. One output usually has both roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputRole {
    /// What the computer plays on, when an app doesn't choose.
    Ordinary,
    /// Calls. Windows can have another output for them, which many call apps
    /// use (KNEG-752).
    Calls,
}

/// Find the capture device and its identity. On Windows the friendly
/// name is optional and can block, so read it separately after selection.
///
/// Three functions rather than one with three `cfg` blocks inside it, so each
/// body is ordinary code the compiler and the linter see whole. The single-body
/// version needed an early `return` per branch, which reads as dead code on
/// whichever platform is being built.
///
/// Windows: the default *output* device, opened for input, which is how WASAPI
/// loopback is requested. Linux: an input device whose name marks it as a
/// monitor — a monitor source is a real capture endpoint, so nothing special is
/// needed there.
#[cfg(target_os = "windows")]
fn find_device(role: OutputRole) -> Option<(cpal::Device, String)> {
    let device = default_output(role)?;
    let id = output_id(&device)?;
    Some((device, id))
}

#[cfg(target_os = "windows")]
fn default_output(role: OutputRole) -> Option<cpal::Device> {
    match role {
        OutputRole::Ordinary => cpal::default_host().default_output_device(),
        OutputRole::Calls => cpal::platform::WasapiHost::new()
            .ok()?
            .default_communications_output_device()
            .map(|device| cpal::platform::DeviceInner::Wasapi(device).into()),
    }
}

#[cfg(target_os = "linux")]
fn find_device(_role: OutputRole) -> Option<(cpal::Device, String)> {
    // `.monitor` is the PulseAudio convention and PipeWire keeps it for
    // compatibility. Matched case-insensitively because the description a device
    // reports is not always the source name.
    cpal::default_host()
        .input_devices()
        .ok()?
        .filter_map(|device| {
            let name = device.name().ok()?;
            name.to_lowercase()
                .contains("monitor")
                .then_some((device, name))
        })
        .next()
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn find_device(_role: OutputRole) -> Option<(cpal::Device, String)> {
    None
}

/// Find the output with this [`output_id`] again, if it is connected.
#[cfg(target_os = "windows")]
fn find_again(id: &str) -> Option<cpal::Device> {
    cpal::default_host()
        .devices()
        .ok()?
        .find(|device| output_id(device).as_deref() == Some(id))
}

#[cfg(not(target_os = "windows"))]
fn find_again(_id: &str) -> Option<cpal::Device> {
    None
}

#[cfg(target_os = "windows")]
fn output_name(device: &cpal::Device, _id: &str) -> String {
    device.name().unwrap_or_else(|_| "<unnamed>".to_owned())
}

// The monitor source name itself identifies the device on Linux.
#[cfg(not(target_os = "windows"))]
fn output_name(_device: &cpal::Device, id: &str) -> String {
    id.to_owned()
}

/// What tells one output from another. On Windows the endpoint's ID, which it
/// keeps when it is disconnected and connected again. Two monitors of the same
/// make can have one name.
#[cfg(target_os = "windows")]
fn output_id(device: &cpal::Device) -> Option<String> {
    let cpal::platform::DeviceInner::Wasapi(device) = device.as_inner();
    device.id()
}

/// Whether the output with this [`output_id`] is the default for `role` now.
/// Without any default output, nothing has moved elsewhere.
#[cfg(target_os = "windows")]
fn is_default_output(id: &str, role: OutputRole) -> bool {
    default_output(role).is_none_or(|default| output_id(&default).as_deref() == Some(id))
}

#[cfg(not(target_os = "windows"))]
fn is_default_output(_id: &str, _role: OutputRole) -> bool {
    true
}

/// What this machine can do, checked rather than assumed.
///
/// Enumerates devices, so it is a real answer about this machine rather than a
/// statement about the platform. Cheap enough to call from a status command.
#[must_use]
pub fn support() -> SystemAudioSupport {
    let Some((mechanism, unverified)) = mechanism() else {
        return SystemAudioSupport::Unsupported {
            reason: MACOS_REASON.to_owned(),
        };
    };

    match find_device(OutputRole::Ordinary) {
        Some((device, id)) => SystemAudioSupport::Available {
            mechanism,
            device: output_name(&device, &id),
            unverified,
        },
        None => SystemAudioSupport::NoDevice {
            mechanism,
            reason: if cfg!(target_os = "linux") {
                "no input device on this computer has a name containing \"monitor\". A PulseAudio \
                 or PipeWire sink normally publishes one; a bare ALSA setup does not."
                    .to_owned()
            } else {
                "this computer reports no default output device, so there is nothing playing to \
                 capture."
                    .to_owned()
            },
        },
    }
}

/// A loopback stream, on the thread that keeps it.
struct Loopback {
    stream: cpal::Stream,
    id: String,
}

impl Kept for Loopback {
    fn play(&self) -> Result<(), CaptureError> {
        self.stream
            .play()
            .map_err(|e| CaptureError::Stream(e.to_string()))
    }

    fn is_default(&self, role: OutputRole) -> bool {
        is_default_output(&self.id, role)
    }
}

/// An open output, and what its capture was given.
#[derive(Debug)]
struct Output {
    id: String,
    name: String,
    sample_rate: u32,
    channels: u16,
    permit: Option<crate::CapturePermit>,
    /// Reads the caller's meter, which the callback writes. Answers `None` once
    /// nobody holds the meter any more.
    level: LevelReader,
}

/// Which output to open.
#[derive(Debug)]
enum Wanted {
    Default(OutputRole),
    /// The one with this [`output_id`].
    Again(String),
}

/// Opens this computer's outputs for one recording.
///
/// No call waits for a driver longer than its `limit`. After
/// [`CaptureError::NoAnswer`] that output isn't asked again, but others are.
/// Once it has opened, [`Self::late`] hands it on.
#[derive(Debug, Default)]
pub struct SystemOutputs(Opener<Output>);

impl SystemOutputs {
    /// Open what is the default for `role` now, without starting it. If the
    /// driver supplies early samples, the callback ignores them until the permit
    /// is granted.
    ///
    /// The callback writes how loud it is to `meter`. A meeting that opens
    /// several outputs passes the same one each time.
    pub fn open_default(
        &mut self,
        role: OutputRole,
        permit: Option<crate::CapturePermit>,
        meter: LevelMeter,
        limit: Duration,
    ) -> Result<SystemCapture, CaptureError> {
        self.open(Wanted::Default(role), permit, meter, limit)
    }

    /// Open the output of `ended` once more, after a reset or once it is
    /// connected again.
    pub fn open_again(
        &mut self,
        ended: &SystemCapture,
        permit: Option<crate::CapturePermit>,
        meter: LevelMeter,
        limit: Duration,
    ) -> Result<SystemCapture, CaptureError> {
        self.open(Wanted::Again(ended.output.id.clone()), permit, meter, limit)
    }

    /// The outputs that opened too late for the call that asked for them. By
    /// now one can be captured already, or no longer be the default.
    pub fn late(&mut self) -> Vec<SystemCapture> {
        let late = self.0.late().into_iter();
        late.map(|(hosted, output)| SystemCapture { hosted, output })
            .collect()
    }

    fn open(
        &mut self,
        wanted: Wanted,
        permit: Option<crate::CapturePermit>,
        meter: LevelMeter,
        limit: Duration,
    ) -> Result<SystemCapture, CaptureError> {
        if mechanism().is_none() {
            return Err(CaptureError::NoConfig(MACOS_REASON.to_owned()));
        }
        self.0
            .open(limit, move |shared| {
                open_loopback(&wanted, permit, meter, shared)
            })
            .map(|(hosted, output)| SystemCapture { hosted, output })
    }
}

/// Once the ID is known, only that output should have to wait for the
/// driver. On a reopen we know it even before device enumeration (KNEG-781).
fn select_output<D>(
    requested: Option<&str>,
    shared: &Shared,
    default: impl FnOnce() -> Option<(D, String)>,
    again: impl FnOnce(&str) -> Option<D>,
    name: impl FnOnce(&D, &str) -> String,
) -> Result<(D, String, String), CaptureError> {
    let (device, id) = match requested {
        Some(id) => {
            shared.ask_for(id)?;
            (
                again(id).ok_or(CaptureError::NoOutputDevice)?,
                id.to_owned(),
            )
        }
        None => {
            let (device, id) = default().ok_or(CaptureError::NoOutputDevice)?;
            shared.ask_for(&id)?;
            (device, id)
        }
    };
    let name = name(&device, &id);
    Ok((device, id, name))
}

/// Open an output for a thread to keep.
fn open_loopback(
    wanted: &Wanted,
    permit: Option<crate::CapturePermit>,
    meter: LevelMeter,
    shared: &Shared,
) -> Result<(Loopback, Output), CaptureError> {
    let (requested, role) = match wanted {
        Wanted::Default(role) => (None, *role),
        Wanted::Again(id) => (Some(id.as_str()), OutputRole::Ordinary),
    };
    let default = || find_device(role);
    let (device, id, name) = select_output(requested, shared, default, find_again, output_name)?;
    let config = default_config(&device)?;
    let output = Output {
        id: id.clone(),
        name,
        sample_rate: config.sample_rate().0,
        channels: config.channels(),
        permit: permit.clone(),
        level: meter.reader(),
    };

    tracing::info!(
        device = output.name,
        sample_rate = output.sample_rate,
        channels = output.channels,
        format = ?config.sample_format(),
        "starting system audio capture"
    );

    let stream = build_stream(&device, &config, shared, meter, permit)?;
    Ok((Loopback { stream, id }, output))
}

/// A running system-audio capture.
///
/// Dropping it stops the stream. Much the same shape as
/// [`crate::capture::Capture`], so the two can be started and finished together
/// without the caller keeping track of which is which. The stream itself is on
/// a thread of its own (see [`SystemOutputs`]), so nothing here asks the driver.
#[derive(Debug)]
pub struct SystemCapture {
    hosted: Hosted,
    output: Output,
}

impl SystemCapture {
    /// Start capturing what the speakers are playing.
    ///
    /// Fails rather than returning an empty capture when the platform cannot do
    /// it: a caller that gets a `SystemCapture` back must be able to rely on it
    /// having recorded something, or the meeting screen will report system audio
    /// was included when it was not.
    pub fn start() -> Result<Self, CaptureError> {
        let capture = SystemOutputs::default().open_default(
            OutputRole::Ordinary,
            None,
            LevelMeter::new(),
            Duration::from_secs(10),
        )?;
        capture.play()?;
        Ok(capture)
    }

    /// Start the stream. Its thread does that, so a driver that refuses is seen
    /// in [`Self::device_lost`].
    pub fn play(&self) -> Result<(), CaptureError> {
        let permit = self.output.permit.as_ref();
        if permit.is_some_and(|p| !p.accepting()) {
            return Err(CaptureError::Stream("Recording permission expired".into()));
        }
        self.hosted.play()
    }

    /// Take what has been captured so far without stopping the stream.
    ///
    /// The same contract as [`crate::capture::Capture::drain`], and for the same
    /// reason: this buffer has no cap at all, so a meeting that never drained it
    /// would grow until the machine gave up.
    ///
    /// A partial frame stays behind. Interleaved samples only mean anything a
    /// frame at a time.
    #[must_use]
    pub fn drain(&self) -> Track {
        let mut guard = self
            .hosted
            .shared
            .samples
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let channels = usize::from(self.output.channels.max(1));
        let whole = (guard.len() / channels) * channels;
        let remainder = guard.split_off(whole);
        let taken = std::mem::replace(&mut *guard, remainder);

        Track {
            samples: taken,
            channels: self.output.channels,
            sample_rate: self.output.sample_rate,
        }
    }

    /// Stop and return what was captured, unmixed.
    ///
    /// A [`Track`] rather than a finished WAV, because mixing has to happen
    /// before encoding and the caller holds the other track. Returns what is
    /// *held*, so after a [`SystemCapture::drain`] that is only the tail.
    #[must_use]
    pub fn finish(mut self) -> Track {
        self.hosted.close();
        self.drain()
    }

    /// The device being captured, for a status line.
    #[must_use]
    pub fn device(&self) -> &str {
        &self.output.name
    }

    /// Whether the output being captured has gone. The same contract as
    /// [`crate::capture::Capture::device_lost`].
    #[must_use]
    pub fn device_lost(&self) -> bool {
        self.hosted.shared.lost.get()
    }

    /// Whether the output this captures is still the default for `role`.
    ///
    /// Windows leaves a loopback stream on the output it was opened on when the
    /// default moves to another, and an idle output delivers nothing, so the
    /// stream itself never says that the sound has gone elsewhere. On Linux the
    /// monitor source is found by name and which output is the default isn't
    /// known, so this is always true there. The capture's thread looks a few
    /// times a second.
    #[must_use]
    pub fn on_default_output(&self, role: OutputRole) -> bool {
        self.hosted.shared.is_default(role)
    }

    /// Whether both capture one output, even if it was away in between.
    #[must_use]
    pub fn same_output(&self, other: &Self) -> bool {
        self.output.id == other.output.id
    }

    /// How loud what the speakers play is, for a meter (KNEG-371). `None` from
    /// the reader once nobody holds the meter given to [`SystemOutputs`].
    ///
    /// An idle loopback delivers no callback at all (KNEG-38), so this reads
    /// silence then rather than going stale.
    #[must_use]
    pub fn level(&self) -> LevelReader {
        self.output.level.clone()
    }
}

/// The stream format to open, which is not the same call on both platforms.
///
/// This is the one thing a compile could not have told us. `cpal` sets
/// `AUDCLNT_STREAMFLAGS_LOOPBACK` inside `build_input_stream` when the device is
/// a render endpoint — but `default_input_config()` refuses a render endpoint
/// outright, with "the requested stream type is not supported by the device".
/// The mix format has to come from `default_output_config()` and then be used to
/// build an *input* stream. Running it found that in one attempt; reading the
/// documentation had not.
fn default_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, CaptureError> {
    #[cfg(target_os = "windows")]
    let config = device.default_output_config();

    // A PulseAudio monitor source is an ordinary capture device.
    #[cfg(not(target_os = "windows"))]
    let config = device.default_input_config();

    config.map_err(|e| CaptureError::NoConfig(e.to_string()))
}

/// The capture cap, shared with microphone capture for the same reason.
///
/// A meeting left running is the same runaway as a dictation hotkey that never
/// releases, and a stereo 48 kHz stream fills memory six times faster than 16 kHz
/// mono does.
fn capacity(sample_rate: u32, channels: u16) -> usize {
    (sample_rate as usize)
        .saturating_mul(usize::from(channels.max(1)))
        .saturating_mul(crate::capture::MAX_RECORDING_SECONDS as usize)
}

fn build_stream(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    shared: &Shared,
    meter: LevelMeter,
    permit: Option<crate::CapturePermit>,
) -> Result<cpal::Stream, CaptureError> {
    let cap = capacity(config.sample_rate().0, config.channels());

    let lost = shared.lost.clone();
    let on_error = move |err: cpal::StreamError| lost.report("system audio", &err);

    let stream_config = config.config();

    macro_rules! build {
        ($sample:ty, $convert:expr) => {{
            let samples = std::sync::Arc::clone(&shared.samples);
            let permit = permit.clone();
            let meter = meter.clone();
            device.build_input_stream(
                &stream_config,
                move |data: &[$sample], _| {
                    if permit.as_ref().is_some_and(|p| !p.accepting()) {
                        return;
                    }
                    // The meter first, and outside the lock: one pass over the
                    // block, converted as it is read, and one atomic. Nothing
                    // that allocates or waits (KNEG-371).
                    let (rms, _) = rms_peak(data.iter().copied().map($convert));
                    meter.record(rms);

                    let mut guard = samples.lock().unwrap_or_else(|e| e.into_inner());
                    if permit.as_ref().is_some_and(|p| !p.accepting()) {
                        return;
                    }
                    // Append what fits and then stop, rather than grow.
                    let room = cap.saturating_sub(guard.len());
                    guard.extend(data.iter().take(room).copied().map($convert));
                },
                on_error,
                None,
            )
        }};
    }

    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build!(f32, |s| s),
        cpal::SampleFormat::I16 => build!(i16, |s| f32::from(s) / 32_768.0),
        cpal::SampleFormat::U16 => build!(u16, |s| (f32::from(s) - 32_768.0) / 32_768.0),
        other => return Err(CaptureError::UnsupportedFormat(format!("{other:?}"))),
    };

    stream.map_err(|e| CaptureError::Stream(e.to_string()))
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

    /// The support report matches the platform this is built for.
    ///
    /// Not a tautology: it asserts that a platform with a mechanism reports one
    /// of the two states that name it, and that a platform without one reports
    /// `Unsupported` — so a future `cfg` block that forgets a platform fails
    /// here rather than silently offering nothing.
    #[test]
    fn the_support_report_matches_the_platform() {
        let support = support();

        if cfg!(any(target_os = "windows", target_os = "linux")) {
            assert!(
                matches!(
                    support,
                    SystemAudioSupport::Available { .. } | SystemAudioSupport::NoDevice { .. }
                ),
                "{support:?}"
            );
        } else {
            match support {
                SystemAudioSupport::Unsupported { reason } => {
                    // The reason has to name what would be needed, or it is not
                    // a reason.
                    assert!(reason.contains("ProcessTap"), "{reason}");
                }
                other => panic!("expected Unsupported on this platform, got {other:?}"),
            }
        }
    }

    /// Windows reports the mechanism as verified; Linux does not.
    ///
    /// The distinction is the whole point of the `unverified` flag: the Linux
    /// path is written and nobody has run it, and a screen that showed both the
    /// same way would be making a claim about hardware nobody has.
    #[test]
    fn only_a_mechanism_someone_has_run_is_reported_as_verified() {
        if let SystemAudioSupport::Available { unverified, .. } = support() {
            assert_eq!(
                unverified,
                cfg!(target_os = "linux"),
                "linux is written and unverified; windows is the platform this is developed on"
            );
        }
    }

    /// `Available` is the only state a caller may act on.
    #[test]
    fn nothing_but_available_reads_as_available() {
        assert!(!SystemAudioSupport::Unsupported {
            reason: "no".to_owned()
        }
        .is_available());
        assert!(!SystemAudioSupport::NoDevice {
            mechanism: "m",
            reason: "none here".to_owned()
        }
        .is_available());
        assert!(SystemAudioSupport::Available {
            mechanism: "m",
            device: "d".to_owned(),
            unverified: false
        }
        .is_available());
    }

    /// An unverified mechanism does not describe itself as simply available.
    #[test]
    fn an_unverified_mechanism_says_so_in_its_summary() {
        let unverified = SystemAudioSupport::Available {
            mechanism: "m",
            device: "d".to_owned(),
            unverified: true,
        };
        assert!(unverified.summary().contains("never tested"));

        let verified = SystemAudioSupport::Available {
            mechanism: "m",
            device: "d".to_owned(),
            unverified: false,
        };
        assert_eq!(verified.summary(), "Available");
    }

    /// The states cross the IPC boundary as a discriminant, camelCased.
    #[test]
    fn the_states_serialize_with_a_discriminant() {
        let json = serde_json::to_value(SystemAudioSupport::Available {
            mechanism: "WASAPI loopback",
            device: "Speakers".to_owned(),
            unverified: false,
        })
        .unwrap();
        assert_eq!(json["state"], "available");
        assert_eq!(json["device"], "Speakers");

        let json = serde_json::to_value(SystemAudioSupport::NoDevice {
            mechanism: "m",
            reason: "r".to_owned(),
        })
        .unwrap();
        assert_eq!(json["state"], "no-device");
    }

    /// The cap is the same ceiling microphone capture uses, scaled by format.
    ///
    /// A stereo 48 kHz stream is six times the samples per second of 16 kHz
    /// mono, so a shared *sample* count would give it a sixth of the duration.
    #[test]
    fn the_capacity_is_thirty_minutes_of_whatever_format_the_device_uses() {
        let mono_16k = capacity(16_000, 1);
        let stereo_48k = capacity(48_000, 2);

        assert_eq!(mono_16k, 16_000 * 30 * 60);
        assert_eq!(stereo_48k, mono_16k * 6);
    }

    /// Starting on a platform with no mechanism fails with the reason.
    ///
    /// Not an empty capture: a caller holding a `SystemCapture` must be able to
    /// rely on it having recorded, or a meeting screen will say system audio was
    /// included when it was not.
    #[test]
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    fn starting_where_it_cannot_work_fails_rather_than_recording_nothing() {
        match SystemCapture::start() {
            Err(CaptureError::NoConfig(reason)) => assert!(reason.contains("ProcessTap")),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// A meeting asks this every second. If two look-ups of one output didn't
    /// compare as equal, it would open another capture each time.
    #[test]
    #[cfg(target_os = "windows")]
    fn two_look_ups_of_the_default_output_are_the_same_output() {
        for role in [OutputRole::Ordinary, OutputRole::Calls] {
            if let Some((device, _)) = find_device(role) {
                let id = output_id(&device).unwrap();
                assert!(is_default_output(&id, role));
                assert!(find_again(&id).is_some());
                assert!(find_again("another output").is_none());
            }
        }
    }

    /// Opens the real output twice, where there is one. Neither capture may
    /// start, because the permit is never granted.
    #[test]
    #[cfg(target_os = "windows")]
    fn an_output_that_is_opened_again_is_the_same_output() {
        let permit = crate::CapturePermit::default();
        let limit = Duration::from_secs(20);
        let mut outputs = SystemOutputs::default();
        for role in [OutputRole::Ordinary, OutputRole::Calls] {
            let first = outputs.open_default(role, Some(permit.clone()), LevelMeter::new(), limit);
            let Ok(first) = first else { return };
            assert!(first.play().is_err());
            assert!(first.on_default_output(role));
            let again = outputs
                .open_again(&first, Some(permit.clone()), LevelMeter::new(), limit)
                .unwrap();
            assert!(again.same_output(&first));
            assert!(!again.device_lost());
            assert!(again.drain().samples.is_empty());
        }
    }
}
