//! Running a meeting: microphone and system audio, one recording on disk, live transcript.
//!
//! The same shape as [`crate::dictation`] and for the same reasons — the state
//! lives in Rust because the window can be closed to the tray mid-meeting, and
//! the outcome is emitted rather than returned because there is nobody to return
//! it to. What differs is that a meeting does not end: it produces transcript
//! while it runs, and a recording longer than memory. The draft of manually
//! typed notes is held in Rust and becomes the produced note's body.
//!
//! # Where the pieces live
//!
//! Split on 2026-09-01 (KNEG-89), at 3,303 lines. The issue had been noted
//! three times and filed at ~1,600; it had doubled while the issue sat, and
//! every addition was reasonable on its own, which is the whole difficulty
//! with a file like this — no single change is ever the one that justifies
//! splitting it.
//!
//! What moved is what has no session state, so each piece is testable on its
//! own terms:
//!
//! - [`recorder`] — the thread that owns the captures, and everything about
//!   what it delivered and how it ended.
//! - [`watcher`] — noticing a meeting and offering to record it. Detection
//!   suggests; it never records.
//! - [`config`] — deciding what to connect with, before anything connects.
//!   Free functions over plain arguments, so "may this start, and with what" is
//!   exercised with no `AppHandle` anywhere.
//! - [`notes`] — turning a finished pass into the segments a note is made of,
//!   speaker labels included.
//!
//! What stayed is the part that genuinely holds state: [`MeetingRuntime`], the
//! session it runs, and the commands. Nothing changed in the move — same
//! functions, same tests, same names — and the test count either side of it is
//! the evidence, not a claim about care taken.
//!
//! # Three moving parts
//!
//! **A recorder thread** owns the captures, because `cpal::Stream` is not
//! `Send` — the same reason `dictation::MicRecorder` is a thread rather than a
//! task. It drains on a tick, converts each source to mono at 16 kHz, appends the
//! mix to a [`kw_audio_core::WavWriter`], and forwards the two streams. Nothing
//! accumulates.
//!
//! **A pump task** owns the provider and feeds it what the recorder forwards,
//! emitting each transcript event as it arrives. It ends when the recorder closes
//! its channel, which is how "stop" travels from one to the other without a
//! second signal to get out of step.
//!
//! **A finishing step** flushes the provider and writes the note. Successful
//! local streaming sessions save their settled transcript without another ASR pass.
//!
//! # When a whole-recording pass is needed
//!
//! The live events are partials, and what that costs depends on the provider:
//! `local`'s five-second windows overlap by two, and the words they share are
//! shown once by a join on text that is right most of the time, not always
//! ([`kw_meeting_core::stitch`], KNEG-542); `local-streaming` revises one event
//! per utterance in place and does not repeat at all. Windowed previews need a
//! whole-recording pass. Local streaming sessions only need that recovery when the
//! live provider failed, left gaps, or produced no text despite receiving audio.
//!
//! **Which engine that pass uses is [`crate::dictation::local_engine`]'s
//! answer, not this module's.** It used to build a `WhisperServer` directly and
//! so failed outright whenever a sherpa model was selected -- the documented
//! one-local-engine state -- and every note silently fell back to the partials
//! it exists to avoid. Found by a person reading a saved note on 2026-09-01.
//! The one exception is a Whisper model chosen for meetings, which somebody
//! picked to make this note ([`whole_pass_engine`]).
//!
//! If that pass fails — an hour of audio is a large request — the partials are
//! saved instead, with the note saying so. A meeting nobody can read because the
//! final pass timed out would be the worse outcome, and a note that quietly
//! contains overlapping fragments without saying so would be worse still.
//!
//! # The user always knows it is recording
//!
//! `meeting_status` reports the state and the tray says which recordings are
//! live. Nothing here starts a recording on its own: detection suggests, and a
//! person clicks.
//!
//! An earlier version of this comment said the tray reflected the state before
//! `tray.rs` had any state to reflect. Left recorded rather than quietly
//! corrected, because a doc comment asserting an unbuilt feature is the same
//! defect as an interface reporting a value it never read, and this project has
//! now found that three times.
//!
//! # Detection offers; it never records
//!
//! [`Watcher`] polls the process table while idle and, when it finds a meeting
//! *in progress*, shows the notification window with an offer. There is no path
//! from it to [`MeetingRuntime::start`] that does not go through a click.
//!
//! **Only in-call evidence prompts**, and that is a measurement rather than a
//! preference. `meeting_detect_probe` on this machine found `ms-teams.exe`
//! running with no call in progress — new Teams runs the call inside its own
//! process, so there is no separate in-call signal to find. Prompting on "the
//! client is open" would therefore fire every launch for anyone whose Teams
//! starts with Windows, which is most corporate machines, and the feature would
//! be switched off within a day. Teams and FaceTime are reported on the screen
//! instead, with the reason, so the limit is visible rather than felt as a bug.

pub mod calendar_link;
mod config;
pub mod correction;
mod detection;
mod discard;
pub mod draft;
mod finish;
pub mod indicator;
pub mod language;
mod notes;
mod outputs;
mod plan;
mod providers;
mod recorder;
mod recover_session;
pub mod recovery;
pub mod removal;
#[cfg(all(test, feature = "tauri-test"))]
mod runtime_harness;
mod save;
mod seams;
mod shell;
mod start;
#[cfg(test)]
use finish::close_recorder;
mod streaming;
mod transcription;
use streaming::*;
mod ipc;
pub use ipc::*;

use plan::*;
use save::*;
use seams::Seams;
use shell::{MeetingShell, TauriShell, WindowChange};
mod watcher;

use config::{draft_config, resolve_client, resolve_key_ref, resolve_provider_config};

#[cfg(test)]
use notes::segment;
use notes::{
    can_label, select_transcript, transcribed_by, unlabelled, whisper_for_note, SavedTranscript,
    WholePass,
};
#[cfg(test)]
pub use recorder::WriteFailure;
pub(crate) use recorder::NO_ROOM;
use recorder::{spawn_recorder, Finished, Recorder, RecorderCommand, RecorderEnd, Unwritten};
pub use recorder::{Delivered, LostSources, RecordingFile};
pub use removal::RecordingRemoval;
use watcher::{Transition, WatchState};

use std::sync::mpsc as sync_mpsc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kw_audio_core::SystemAudioSupport;
use kw_meeting_core::local::LocalWindowProvider;
#[cfg(test)]
use kw_meeting_core::AudioSource;
use kw_meeting_core::{
    Client, MeetingError, MeetingTranscript, MeetingTranscriptionProvider, TranscriptEvent,
};
use kw_network_policy::NetworkPolicy;
use kw_overlay::CaptureExclusion;
use kw_platform::meeting_detect::{self, CallSignal, Detected, Lists};
use kw_platform::microphone::MicrophoneSupport;
use kw_storage::Db;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tokio::sync::{mpsc, oneshot, Mutex};
use ts_rs::TS;

pub mod finalisation;
use finalisation::{
    FinalisationUpdate, Kind as FinalisationKind, Stage as FinalisationStage, Tracker,
};

/// A durable plan edit; all windows re-read status after this notification.
pub const PLAN_CHANGED_EVENT: &str = "meeting-plan-changed";

/// State changes.
pub const STATE_EVENT: &str = "meeting-state";
/// One piece of transcript, as it is produced.
pub const TRANSCRIPT_EVENT: &str = "meeting-transcript";
/// The meeting ended, with what came of it.
pub const OUTCOME_EVENT: &str = "meeting-outcome";
/// A meeting appears to be in progress. Carries an `Offer`, or null to clear it.
pub const OFFER_EVENT: &str = "meeting-offer";
/// The meeting window is asked to show its notes (KNEG-369). Carries nothing.
pub const NOTES_FOCUS_EVENT: &str = "meeting-notes-focus";

/// How often the recorder drains the captures.
///
/// One second, which is well inside the three-second hop: the windowing decides
/// when audio is transcribed, and this only decides how often it is moved out of
/// the capture buffers. Draining more often would cost locks for nothing.
const DRAIN_INTERVAL: Duration = Duration::from_secs(1);

/// How often the process table is walked, while no meeting is being recorded.
///
/// Five seconds. A full walk is not free — 628 processes on the machine this was
/// written on — and five seconds still arrives while a call is being joined.
/// There is nothing to detect during a meeting, so the watcher skips the walk
/// entirely then rather than polling and discarding.
const DETECT_INTERVAL: Duration = Duration::from_secs(5);

/// Settings key: whether a detected meeting offers to record.
const PROMPT_KEY: &str = "meetings.promptOnDetect";
/// Settings key: the user's own process names.
const LISTS_KEY: &str = "meetings.detect";
/// Settings key: the language to give the provider, or the empty string for
/// automatic detection where the provider supports it.
const LANGUAGE_KEY: &str = "meetings.language";
/// Settings key: the provider last chosen on Settings > Meetings, so the choice
/// outlives the screen. Absent until somebody picks one; the two meeting
/// screens and the offer's Record button fall back to their own defaults until
/// then.
pub(crate) const PROVIDER_KEY: &str = "meetings.provider";
/// The Whisper model the `local` provider uses, or empty for Automatic: what's
/// loaded, otherwise what dictation last chose. See
/// `local_model::MeetingServer`.
const MEETING_MODEL_KEY: &str = "meetings.localModel";
/// Settings key: whether each meeting's recording is deleted once its
/// transcript is saved (KNEG-409, [`removal`]). Read at Start into the plan.
const DELETE_RECORDINGS_KEY: &str = "meetings.deleteRecordings";

/// Prompting is on by default.
///
/// A dismissible offer is the whole point of detection, and one that has to be
/// found in settings first would ship invisible. It only ever appears for a
/// meeting actually in progress — see the module documentation on why that
/// matters.
const PROMPT_BY_DEFAULT: bool = true;

/// Recordings are kept unless somebody chooses otherwise.
const DELETE_RECORDINGS_BY_DEFAULT: bool = false;

/// What a meeting session is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum MeetingState {
    Starting,
    Idle,
    Recording,
    /// Still recording, and the live transcription has stopped.
    ///
    /// The state KNEG-95 was filed for. On 2026-08-28 both OpenAI Realtime
    /// sockets closed within milliseconds of connecting; the application went
    /// on saying **Recording**, kept the indicator up and captured both streams
    /// for as long as it was left running. The only clue was an empty live
    /// transcript, which is also what a quiet room looks like.
    ///
    /// **The recording continues, and that is the decision rather than an
    /// omission.** The WAV is what saved that session: `record` keeps writing
    /// when nothing is consuming the audio, on purpose and with a comment
    /// saying why; the whole-file pass at Stop reads the complete audio; and
    /// the saved note comes from that pass, with the live partials only ever
    /// its fallback. Stopping the recording to report a dead provider would
    /// destroy the valuable half in order to fix the misleading half.
    ///
    /// So the name leads with `Recording` -- in the enum, in the JSON and in a
    /// log line, the first word is the one that is still true.
    ///
    /// The one case where it would not have been is now [`MeetingState::
    /// Stalled`], which is KNEG-116. Until 2026-08-31 a recorder thread that
    /// panicked also landed here, and the first word was false; the sentence
    /// beside it said the true thing and the name did not.
    RecordingWithoutTranscript,
    /// Nothing is being recorded, and nothing asked for that.
    ///
    /// The recording thread ended with no Stop and no Discard behind it, which
    /// in practice means it panicked: `record` returns on `Finish`, on `Cancel`
    /// and on its command channel disconnecting, and all three of those run
    /// only after the session has been taken.
    ///
    /// **A running session, deliberately.** [`MeetingState::is_running`] stays
    /// true so Stop and Discard remain on screen: whatever was captured before
    /// the thread went is on disk, and the whole-file pass can still read it.
    /// A state that hid those buttons would throw the recording away to report
    /// that the recording stopped.
    ///
    /// Named for what is true rather than for what failed. It is not a variant
    /// of `Recording`, because the thing that word describes has stopped, and
    /// that mattered enough to be filed separately (KNEG-116) rather than left
    /// as a comment on the state above.
    ///
    /// **No recorder thread has ever been seen to panic in this project.** The
    /// case is reached by reading `record`'s exits, and now by
    /// [`RecorderEnd`], which is the thread saying so itself rather than the
    /// caller inferring it.
    Stalled,
    /// The recording has stopped and transcript finalization or saving is running.
    ///
    /// A separate state because it can take minutes on a long meeting, and
    /// "Idle" while the transcript is still being produced would look like a
    /// meeting that vanished.
    Finishing,
}

impl MeetingState {
    /// Whether a meeting session exists at all.
    ///
    /// What the tray asks, extracted so a new variant has one place to be
    /// classified rather than an inequality to be noticed. Recording *and*
    /// finishing keep it lit: the microphone is closed once finishing starts,
    /// but a meeting that still has work to do has not finished, and an idle
    /// tray would say it had. A dead live transcript changes nothing here --
    /// the recording is still running, which is exactly what the tray is for.
    #[must_use]
    pub const fn is_running(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Which captures are actually running.
///
/// Reported rather than assumed, because a meeting works microphone-only and the
/// user should know which one they got. *No system capture at all* is a
/// different fact from a capture that produced nothing.
///
/// It used to say here that zero system-audio samples means nobody else spoke.
/// It does not, and that was KNEG-38: an output device with nothing playing
/// delivers no callback at all, so zero samples is equally what a capture that
/// never worked produces. [`Delivered`] carries which of the possible answers
/// applies, and says plainly that two of them cannot be told apart.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Sources {
    pub microphone: bool,
    /// The microphone the meeting opened, by its device name; `None` when
    /// the device gave none (KNEG-364). From the capture
    /// (`kw_audio_core::Capture::device_name`), not from the setting: a choice
    /// that was not connected falls back to the default, and a choice made
    /// while the meeting runs applies to the next one, so the live view names
    /// this rather than what is chosen now.
    pub microphone_name: Option<String>,
    pub system_audio: bool,
    /// Why system audio is not being captured, when it is not.
    pub system_audio_reason: Option<String>,
}

/// What a meeting is saved as, chosen before it starts (KNEG-365).
///
/// Held by the session and written beside the recording
/// ([`draft::write_plan`]) as it starts, so every way a meeting ends applies
/// it: Stop or Discard from the meeting window with the Meetings page not
/// open, the local API, and recovery after a crash. The page that chose it
/// keeps nothing.
///
/// `#[serde(default)]` on the whole struct, so a plan written before a field
/// was added still reads, with that field's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct MeetingPlan {
    /// The meeting's name, tidied as the note's title will be
    /// ([`note_title`]). `None` names the note for when the meeting started.
    pub title: Option<String>,
    /// The folder the note is saved to, or `None` for no folder. A folder
    /// deleted before the note is saved is left out, and the outcome says so
    /// (`MeetingOutcome::Saved::folder_missing`).
    pub folder_id: Option<i64>,
    /// Whether the recording is deleted once its transcript is saved
    /// (KNEG-409): Settings > Meetings' choice, read at Start
    /// ([`plan_at_start`]), never a caller's. A plan written before this
    /// existed reads `false`, and keeps its recording.
    pub delete_recording: bool,
    /// The actual live provider selected at Start, never a caller's claim.
    /// Older sidecars have no provider to disclose.
    pub live_provider_id: Option<String>,
    /// Local event snapshot, retained even when the calendar cache changes.
    #[serde(default)]
    pub calendar: Option<LinkedEvent>,
}

/// The event and people captured locally for this recording. Saving and recovery
/// use this snapshot rather than consulting a calendar that may have changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LinkedEvent {
    pub event_id: String,
    pub provider: crate::calendar::CalendarProvider,
    pub title: Option<String>,
    pub title_from_event: bool,
    #[ts(skip)]
    pub participants: Vec<kw_notes_core::people::Participant>,
    pub omitted_participants: u32,
}

/// Missing Start input means Auto; explicit choices never fall back to Auto.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(
    tag = "mode",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum CalendarLinkChoice {
    #[default]
    Auto,
    None,
    Event {
        event_id: String,
    },
}

/// A live edit must express the person's choice, without automatic selection.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(
    tag = "mode",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum CalendarSetChoice {
    None,
    Event { event_id: String },
}

/// Start continues even when the calendar cannot be linked durably. These
/// reasons belong to the live session, never to the recovery sidecar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum CalendarLinkNotice {
    Overlap,
    ChoiceUnavailable,
    CalendarUnreadable,
    NotSaved,
}

#[derive(Debug)]
struct TranscriptFailure {
    reason: String,
    interruption: Option<kw_meeting_core::feed::CaptionInterruption>,
}

/// What can be said about the meeting session.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MeetingStatus {
    pub live_language: Option<language::LiveLanguage>,
    pub session_id: Option<String>,
    pub calendar_notice: Option<CalendarLinkNotice>,
    pub calendar_choices: Vec<crate::calendar::CandidateEvent>,
    pub state: MeetingState,
    pub finalisation: FinalisationUpdate,
    /// Why the live transcription stopped, when it has.
    ///
    /// The provider's own sentence, naming which of the two sockets died --
    /// [`kw_meeting_core::MeetingError::ProviderFault`] renders it and
    /// [`live_transcript_ended`] formats it, so this is the same sentence the
    /// outcome at Stop will carry rather than a second wording of it.
    ///
    /// `None` while the transcription is running, and also for the one ending
    /// that has no sentence: a pump task that panicked or was aborted, which
    /// [`live_state`] still reports as
    /// [`MeetingState::RecordingWithoutTranscript`] because a state with no
    /// explanation is closer to the truth than a claim that the transcript is
    /// running.
    pub transcript_failure: Option<String>,
    /// Safe for the small panel even when the detailed failure is private.
    pub caption_interruption: Option<kw_meeting_core::feed::CaptionInterruption>,
    /// The provider in use, while there is one.
    pub provider: Option<String>,
    /// What the running meeting will be saved as (KNEG-365). `None` unless a
    /// meeting is recording: like `provider`, it belongs to the session.
    pub plan: Option<MeetingPlan>,
    pub elapsed_seconds: f64,
    pub sources: Option<Sources>,
    /// Captures of the running meeting that have stopped.
    pub lost_sources: LostSources,
    /// Whether the running meeting reaches its file.
    pub recording_file: RecordingFile,
    /// What this platform can do about system audio, whether or not a meeting is
    /// running.
    pub system_audio: SystemAudioSupport,
    /// Whether microphone activity can be read, from the last poll.
    ///
    /// `None` until the first poll has run. Reported rather than folded into
    /// `detected`, because "Teams is open and not in a call" and "Teams is open
    /// and nobody looked" are the same sentence with opposite meanings, and on
    /// Linux and macOS it is always the second one.
    pub microphone: Option<MicrophoneSupport>,
    /// Meeting applications seen running at the last poll.
    ///
    /// Everything found, not only what would prompt: the screen shows "Teams is
    /// open" even though Teams cannot be prompted for, because that is more
    /// useful than silence and it is where the reason lives.
    pub detected: Vec<Detected>,
    /// The offer waiting in the notification window, if one exists.
    ///
    /// A broadcast event is not recoverable: a window created hidden may mount
    /// before or after it was sent. This is the read-back path the update
    /// notification already has through `get_last_update_check`, so either
    /// mounting order reaches the same outstanding offer.
    pub offer: Option<Offer>,
    /// Whether a detected meeting offers to record.
    pub prompt_on_detect: bool,
    /// Whether the notification window is confirmed absent from screen shares.
    ///
    /// Reported rather than assumed. On a platform where exclusion fails the
    /// window still shows: an indicator visible in a screen share is a cost the
    /// user can be told about, and no indicator at all is the thing the brief
    /// forbids.
    pub notification_excluded: Option<CaptureExclusion>,
    /// Read back from the native window where supported.
    pub notification_activatable: Option<bool>,
}

/// An offer to record a meeting that appears to be happening.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// The `meeting-detect:*` id.
    pub provider: String,
    /// What to call it on screen.
    pub name: String,
    /// The process that gave it away, so the offer can say why it appeared.
    pub evidence: String,
    /// Which signal fired, so the offer can say how sure it is.
    ///
    /// Never [`CallSignal::None`]: `consider` only offers on a call. Carried as
    /// the enum rather than as a sentence because the wording belongs on the
    /// screen, and because a microphone is the weaker of the two -- an offer
    /// that appeared because Teams was running its own audio test should say
    /// that is what it saw.
    pub signal: CallSignal,
}

impl From<&Detected> for Offer {
    fn from(detected: &Detected) -> Self {
        Self {
            provider: detected.provider.to_owned(),
            name: detected.name.to_owned(),
            evidence: detected.evidence.clone(),
            signal: detected.signal,
        }
    }
}

/// How a meeting ended.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "outcome",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum MeetingOutcome {
    Saved {
        note_id: i64,
        duration_seconds: f64,
        /// Where the recording is, so the note is not the only copy.
        recording_path: String,
        /// False when the note was saved but its recording could not be attached.
        recording_attached: bool,
        /// True when the recording could not be attached but pressing Recover
        /// on it completes this same note (KNEG-625).
        recovery_completes_note: bool,
        /// Non-zero when audio was never transcribed. A transcript with a hole in
        /// it must not look complete.
        gaps: u32,
        /// How many scheduled live-session reconnects completed. Kept separate
        /// from gaps: reconnecting is expected for providers with a session
        /// limit, while missing audio is not.
        reconnects: u32,
        /// True when the whole-file pass failed and the overlapping live
        /// partials were saved instead.
        transcript_is_partials: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        language_notice: Option<String>,
        /// True when the folder chosen before Start was deleted before the
        /// note was saved, so the note is in no folder (KNEG-365).
        folder_missing: bool,
        /// What became of the recording when the meeting was to delete it
        /// once saved (KNEG-409); `None` when it was not, or when it could
        /// not be attached (`recording_attached` says that).
        recording_removal: Option<RecordingRemoval>,
        /// Why deleting it failed, with `RecordingRemoval::DeleteFailed`.
        recording_removal_error: Option<String>,
        /// Speaker labels are being added to the saved note. A recording
        /// that was to be deleted is deleted once they are done.
        speaker_labels_pending: bool,
        /// Seconds of audio that could not be written to the recording file,
        /// so the recording is that much shorter than the meeting (KNEG-603).
        /// Zero when every block was written.
        unwritten_seconds: f64,
    },
    /// Nothing was transcribed, and what the two captures delivered.
    ///
    /// The captures are here because "nothing was said" is only one of the
    /// things that end up on this arm, and until KNEG-38 the screen could not
    /// tell them apart. A microphone that delivered audible audio and produced
    /// no transcript is not a quiet room; a system capture that delivered
    /// nothing at all is the ordinary shape of a call where nobody else spoke,
    /// *and* the shape of a loopback that never worked. Naming which happened
    /// is possible; separating the last two is not, and
    /// [`crate::meeting::Delivered`] says so rather than guessing.
    NothingTranscribed {
        recording_path: String,
        mic: Delivered,
        system: Delivered,
        /// Scheduled live-session reconnects still happened even when no words
        /// were produced. Keeping the count makes this successful provider work
        /// visible instead of discarding it on the empty-transcript branch.
        reconnects: u32,
    },
    Cancelled {
        note_id: Option<i64>,
    },
    Failed {
        message: String,
    },
}

/* -------------------------------------------------------------- the runtime */

/// One meeting at a time, and everything it needs.
pub struct MeetingRuntime {
    /// The windows, events, tray and meters ([`shell`]). The application's
    /// wraps its `AppHandle`.
    shell: Arc<dyn MeetingShell>,
    /// What the runtime harness replaces; all `None` in the application
    /// ([`seams`]).
    seams: Seams,
    db: Db,
    policy: NetworkPolicy,
    /// Resolved only at the moment a cloud socket is opened. Nothing in the
    /// meeting configuration holds a secret.
    credentials: Arc<dyn kw_security::CredentialStore>,
    /// Where the local model server is listening, and what it loaded.
    local: crate::local_model::SharedLocal,
    /// How Start brings the local model server up for the `local` provider when
    /// it is not running (KNEG-387). See `local_model::meeting_revive_handle`.
    local_revive: Arc<dyn crate::local_model::Revive>,
    /// How Start loads a model chosen for meetings, and puts dictation's back.
    meeting_server: crate::local_model::MeetingServer,
    /// Which sherpa model is selected for dictation, if any.
    ///
    /// Read by the whole-recording pass so it uses the same engine dictation
    /// would. Not for meetings -- a meeting's *live* provider is chosen on
    /// `Settings > Meetings` and has nothing to do with this.
    sherpa: crate::local_asr::Selection,
    /// The streaming model server, started on demand for `local-streaming`.
    ///
    /// The whole supervisor rather than a `SharedStream`, unlike `local` above:
    /// this one is *started* from here, because a 630 MB model held from launch
    /// for a user who never records a meeting is a cost nobody asked for. The
    /// windowed provider's server is started from its own settings screen and
    /// only read from here.
    stream: Arc<crate::sherpa_stream::SherpaStream>,
    /// The externally visible lifetime of the current meeting.
    ///
    /// `live` is deliberately taken before the whole-file pass, because the
    /// recorder and pump have ended by then. That made `None` an ambiguous
    /// value: genuinely idle, or still finishing. Keeping this small state
    /// machine beside it makes start, polling, and stale completions agree on
    /// one answer.
    lifecycle: Mutex<SessionLifecycle>,
    finalisation: Mutex<Tracker>,
    /// The session in progress.
    ///
    /// Behind an `Arc` so the pump's own task can hold it too. This lock remains
    /// the local arbiter of whether that pump may announce its own ending;
    /// `lifecycle` owns the wider start/record/finish transition. See
    /// [`announce_transcript_ended`].
    live: Arc<Mutex<Option<Live>>>,
    /// Detection state: what was last seen, and what has been offered.
    watch: Mutex<WatchState>,
    notes: Arc<draft::NotesDraft>,
}

use kw_meeting_core::session::{
    microphone_under_way, window_has_something_to_say, SessionLifecycle, SessionPhase,
};

/// A meeting in progress.
struct Live {
    languages: language::Languages,
    // Includes Stop, final transcription and the automatic summary decision.
    _processing: Arc<tokio::sync::OwnedRwLockReadGuard<()>>,
    released: Arc<OnceLock<()>>,
    control: kw_meeting_core::session::CaptureControl,
    provider_id: String,
    commands: sync_mpsc::Sender<RecorderCommand>,
    pump: tokio::task::JoinHandle<PumpResult>,
    cancel_pump: oneshot::Sender<()>,
    /// Where the WAV is being written.
    ///
    /// Kept here as well as in `Finished` because the two paths that never
    /// reach a `Finished` -- the recorder thread having stopped, and its not
    /// answering -- still have to tell the user where the audio went. The
    /// recording is the artefact that cannot be recreated.
    recording_path: std::path::PathBuf,
    sources: Sources,
    lost: tokio::sync::watch::Receiver<LostSources>,
    file: tokio::sync::watch::Receiver<RecordingFile>,
    started: std::time::Instant,
    /// What the meeting is saved as, as chosen before Start (KNEG-365).
    plan: MeetingPlan,
    calendar_notice: Option<CalendarLinkNotice>,
    calendar_choices: Vec<crate::calendar::CandidateEvent>,
    /// When it started on the clock, which names a note given no name: the
    /// instant in the recording's file name, which recovery reads, so a Stop
    /// note and a recovered one agree ([`recording_start`]). `started` above
    /// is for measuring, and cannot be shown as a time.
    started_at: chrono::DateTime<chrono::Local>,
    /// Present only for the local streaming provider. Dropped after the pump
    /// is finished (or immediately on cancellation) so its loaded model can be
    /// kept warm for five minutes, but never indefinitely.
    stream_lease: Option<crate::sherpa_stream::StreamLease>,
    /// Present only when a model was chosen for meetings. Lasts past the live
    /// windows, for the whole-recording pass, and dropping it gives dictation's
    /// model back.
    model_loan: Option<crate::local_model::ModelLoan>,
    /// How the recorder thread ended, once it has.
    ///
    /// Written by the thread itself rather than inferred from its audio channel
    /// closing, which is KNEG-116: the two look identical from outside and mean
    /// different things. Read beside `transcript_failure` by [`live_state`],
    /// because "is anything still being recorded" and "is anything still being
    /// transcribed" are separate questions and were being answered by one
    /// signal.
    recorder_end: Arc<OnceLock<RecorderEnd>>,

    /// Why the live transcription stopped, once it has.
    ///
    /// Written by the pump's own task before that task returns, so `pump` above
    /// cannot report `is_finished` before this is set. That ordering is what
    /// makes "finished, and nothing here" mean exactly one thing -- see
    /// [`live_state`].
    ///
    /// A `OnceLock` for the reason [`kw_meeting_core::fault::SessionFault`]
    /// uses one: the first write wins by construction rather than by
    /// convention, and there is no poisoned-mutex branch to write around this
    /// workspace's `unwrap_used = "deny"`.
    ///
    /// It is also this session's identity. The lifecycle state now prevents a
    /// second start while the first is finishing; the ending task still compares
    /// the cell it was given with the one it found, so this local invariant does
    /// not depend on that wider policy remaining unchanged.
    transcript_failure: Arc<OnceLock<TranscriptFailure>>,
}

struct ProviderBuild {
    provider: Box<dyn MeetingTranscriptionProvider>,
    /// Present only for the local streaming provider. Dropped with this on any
    /// failure before the meeting is under way, so the server still stops.
    stream_lease: Option<crate::sherpa_stream::StreamLease>,
    /// Present only for the `local` provider: its use of the whisper server,
    /// whose port its live windows were given at Start (KNEG-414). Moved into
    /// the pump's task and dropped when the pump returns -- not kept in
    /// `Live`, which outlives a live transcription that ended on its own and
    /// would go on refusing a model change with a meeting that is no longer
    /// being transcribed.
    server_use: Option<crate::local_model::ServerUse>,
    /// Present only for the `local` provider with a model chosen for meetings.
    /// Dropped with this on any failure before the meeting is under way, so a
    /// Start that fails after loading it still gives dictation's model back.
    model_loan: Option<crate::local_model::ModelLoan>,
}

impl ProviderBuild {
    fn without_stream_lease(provider: Box<dyn MeetingTranscriptionProvider>) -> Self {
        Self {
            provider,
            stream_lease: None,
            server_use: None,
            model_loan: None,
        }
    }
}

/// The model chosen for meetings, or `None` for Automatic. A setting that can't
/// be read is Automatic, which is what it was before this setting existed.
async fn chosen_meeting_model(db: &Db) -> Option<String> {
    match kw_storage::settings::get::<String>(db.pool(), MEETING_MODEL_KEY).await {
        Ok(saved) => saved.filter(|id| !id.trim().is_empty()),
        Err(error) => {
            tracing::warn!(%error, "could not read the meeting model setting");
            None
        }
    }
}

/// Which engine makes the note from a whole recording. A model chosen for
/// meetings makes it even with Parakeet selected for dictation: somebody picked
/// that model for this. Otherwise the engine dictation would use.
fn whole_pass_engine(
    model_chosen: bool,
    sherpa: &crate::local_asr::Selection,
    whisper: Option<kw_transcription_core::local::WhisperServer>,
) -> Result<Option<Box<dyn kw_transcription_core::local::LocalTranscriber>>, String> {
    if model_chosen {
        Ok(whisper.map(|server| {
            Box::new(server) as Box<dyn kw_transcription_core::local::LocalTranscriber>
        }))
    } else {
        crate::dictation::local_engine(sherpa, whisper)
    }
}

/// The live `local` provider, which searches each window for speech before
/// sending it when the tools are here (KNEG-410), as the whole-recording pass
/// does (`whisper_for_note`). `None` sends every window, as before.
fn local_window_provider(
    server: kw_transcription_core::local::WhisperServer,
    events: mpsc::UnboundedSender<TranscriptEvent>,
    speech: Option<Arc<dyn kw_transcription_core::speech::FindSpeech>>,
) -> LocalWindowProvider {
    let provider = LocalWindowProvider::new(Arc::new(server)).with_live_events(events);
    match speech {
        Some(finder) => provider.with_speech_finder(finder),
        None => provider,
    }
}

impl std::fmt::Debug for MeetingRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeetingRuntime").finish_non_exhaustive()
    }
}

impl MeetingRuntime {
    #[must_use]
    #[allow(clippy::too_many_arguments)] // The runtime's injected resources each have separate ownership.
    pub fn new(
        app: AppHandle,
        db: Db,
        policy: NetworkPolicy,
        credentials: Arc<dyn kw_security::CredentialStore>,
        local: crate::local_model::SharedLocal,
        local_revive: Arc<dyn crate::local_model::Revive>,
        meeting_server: crate::local_model::MeetingServer,
        sherpa: crate::local_asr::Selection,
        stream: Arc<crate::sherpa_stream::SherpaStream>,
        notes: Arc<draft::NotesDraft>,
    ) -> Self {
        let incidents = crate::diagnostics::Incidents::for_app(&app);
        Self::assemble(
            Arc::new(TauriShell::new(app)),
            Seams {
                incidents,
                ..Seams::default()
            },
            db,
            policy,
            credentials,
            local,
            local_revive,
            meeting_server,
            sherpa,
            stream,
            notes,
        )
    }

    /// [`Self::new`] with the shell and seams given: the application's
    /// constructor and the runtime harness's are this one function.
    #[allow(clippy::too_many_arguments)] // As `new`, plus the two seams.
    fn assemble(
        shell: Arc<dyn MeetingShell>,
        seams: Seams,
        db: Db,
        policy: NetworkPolicy,
        credentials: Arc<dyn kw_security::CredentialStore>,
        local: crate::local_model::SharedLocal,
        local_revive: Arc<dyn crate::local_model::Revive>,
        meeting_server: crate::local_model::MeetingServer,
        sherpa: crate::local_asr::Selection,
        stream: Arc<crate::sherpa_stream::SherpaStream>,
        notes: Arc<draft::NotesDraft>,
    ) -> Self {
        Self {
            shell,
            seams,
            db,
            policy,
            credentials,
            live: Arc::new(Mutex::new(None)),
            lifecycle: Mutex::new(SessionLifecycle::default()),
            finalisation: Mutex::new(Tracker::default()),
            local,
            local_revive,
            meeting_server,
            sherpa,
            stream,
            watch: Mutex::new(WatchState::default()),
            notes,
        }
    }

    async fn begin_progress(&self, id: u64, kind: FinalisationKind) {
        let update = self.finalisation.lock().await.begin(id, kind);
        self.shell.progress(update);
    }
    async fn progress_stage(&self, stage: FinalisationStage) {
        let update = self.finalisation.lock().await.stage(stage);
        if let Some(update) = update {
            self.shell.progress(update);
        }
    }
    async fn end_progress(&self, id: u64) {
        let update = self.finalisation.lock().await.end(id);
        if let Some(update) = update {
            self.shell.progress(update);
        }
    }

    /// Where recordings are written and looked for: the application's
    /// directory, read at each use as before, unless the harness gave one.
    fn recording_root(&self) -> std::path::PathBuf {
        self.seams
            .recording_root
            .clone()
            .unwrap_or_else(crate::recordings::recording_dir)
    }

    fn emit_state(&self, state: MeetingState) {
        self.shell.state(state);
    }

    /// Whether a meeting is starting or recording, so its microphone is open
    /// or about to be: what the microphone check asks before opening it
    /// (KNEG-364). A start holds the lifecycle until it has finished, so a
    /// check asked during one waits it out, as [`Self::status`] does, and
    /// answers for how it ended. Finishing is not under way: the microphone
    /// is closed by then.
    pub async fn is_under_way(&self) -> bool {
        microphone_under_way(self.lifecycle.lock().await.phase())
    }

    /// Current stop or recovery operation, without re-reading settings.
    pub(crate) async fn finalisation_update(&self) -> FinalisationUpdate {
        self.finalisation.lock().await.snapshot()
    }

    /// The same answer as [`Self::status`] gives in `state`, without the
    /// settings read, the detection data and the window checks the screen
    /// needs and a caller that polls does not.
    pub async fn state(&self) -> MeetingState {
        let phase = self.lifecycle.lock().await.phase();
        if phase == SessionPhase::Starting {
            return MeetingState::Starting;
        }
        if phase == SessionPhase::Finishing {
            return MeetingState::Finishing;
        }
        match self.live.lock().await.as_ref() {
            Some(live) => live_state(
                live.transcript_failure.get().is_some(),
                live.pump.is_finished(),
                live.recorder_end.get().copied(),
            ),
            None => MeetingState::Idle,
        }
    }

    /// What is happening, for the screen.
    pub async fn status(&self) -> MeetingStatus {
        let system_audio = if self.seams.recorder.is_some() {
            SystemAudioSupport::Available {
                mechanism: "fixture",
                device: "Synthetic source".into(),
                unverified: true,
            }
        } else {
            match tokio::time::timeout(
                Duration::from_millis(500),
                tokio::task::spawn_blocking(kw_audio_core::system_audio::support),
            )
            .await
            {
                Ok(Ok(support)) => support,
                _ => SystemAudioSupport::NoDevice {
                    mechanism: "system audio",
                    reason: "The system audio check has not responded yet.".into(),
                },
            }
        };
        let (detected, microphone, offer) = {
            let held = self.watch.lock().await;
            (
                held.detected.clone(),
                held.microphone.clone(),
                held.watcher.outstanding_offer().cloned(),
            )
        };
        let prompt_on_detect =
            kw_storage::settings::get_or(self.db.pool(), PROMPT_KEY, PROMPT_BY_DEFAULT)
                .await
                .unwrap_or(PROMPT_BY_DEFAULT);

        // Asked of the window rather than remembered, so the screen reports what
        // the platform actually did rather than what was attempted at startup.
        let shell::WindowReport {
            excluded: notification_excluded,
            activatable: notification_activatable,
        } = self.shell.window_report();
        // Starting is excluded: activation is granted after the window is shown
        // at the end of start.
        // Never hold the live-session lock while polling storage or the window.
        let phase = self.lifecycle.lock().await.phase();
        let held = self.live.lock().await;
        let session_id = calendar_link::running_session_id(
            phase,
            held.as_ref().map(|live| live.recording_path.as_path()),
        );
        let running = phase != SessionPhase::Idle;
        if let Some(actual) = notification_activatable {
            if actual != running {
                tracing::warn!(
                    actual,
                    running,
                    "meeting notification activation differs from meeting state"
                );
            }
        }

        if matches!(phase, SessionPhase::Starting | SessionPhase::Finishing) {
            MeetingStatus {
                live_language: None,
                finalisation: self.finalisation.lock().await.snapshot(),
                state: if phase == SessionPhase::Starting {
                    MeetingState::Starting
                } else {
                    MeetingState::Finishing
                },
                transcript_failure: None,
                caption_interruption: None,
                provider: None,
                plan: None,
                session_id,
                calendar_notice: None,
                calendar_choices: Vec::new(),
                elapsed_seconds: 0.0,
                sources: None,
                lost_sources: LostSources::default(),
                recording_file: RecordingFile::default(),
                system_audio,
                microphone,
                detected,
                offer,
                prompt_on_detect,
                notification_excluded,
                notification_activatable,
            }
        } else {
            match held.as_ref() {
                Some(live) => MeetingStatus {
                    live_language: Some(live.languages.status(
                        live.transcript_failure.get().is_some()
                            || live.pump.is_finished()
                            || live.recorder_end.get().is_some(),
                    )),
                    finalisation: self.finalisation.lock().await.snapshot(),
                    state: live_state(
                        live.transcript_failure.get().is_some(),
                        live.pump.is_finished(),
                        live.recorder_end.get().copied(),
                    ),
                    transcript_failure: live
                        .transcript_failure
                        .get()
                        .map(|failure| failure.reason.clone()),
                    caption_interruption: live
                        .transcript_failure
                        .get()
                        .and_then(|failure| failure.interruption),
                    provider: Some(live.provider_id.clone()),
                    plan: Some(live.plan.clone()),
                    session_id,
                    calendar_notice: live.calendar_notice,
                    calendar_choices: live.calendar_choices.clone(),
                    elapsed_seconds: live.started.elapsed().as_secs_f64(),
                    sources: Some(live.sources.clone()),
                    lost_sources: *live.lost.borrow(),
                    recording_file: *live.file.borrow(),
                    system_audio,
                    microphone,
                    detected,
                    offer,
                    prompt_on_detect,
                    notification_excluded,
                    notification_activatable,
                },
                None => MeetingStatus {
                    live_language: None,
                    finalisation: self.finalisation.lock().await.snapshot(),
                    state: MeetingState::Idle,
                    transcript_failure: None,
                    caption_interruption: None,
                    provider: None,
                    plan: None,
                    session_id,
                    calendar_notice: None,
                    calendar_choices: Vec::new(),
                    elapsed_seconds: 0.0,
                    sources: None,
                    lost_sources: LostSources::default(),
                    recording_file: RecordingFile::default(),
                    system_audio,
                    microphone,
                    detected,
                    offer,
                    prompt_on_detect,
                    notification_excluded,
                    notification_activatable,
                },
            }
        }
    }
}

/// Read the retention choice before creating a recording or recovering a legacy plan.
async fn delete_recordings(db: &Db) -> Result<bool, String> {
    kw_storage::settings::get_strict(db.pool(), DELETE_RECORDINGS_KEY)
        .await
        .map(|stored| stored.unwrap_or(DELETE_RECORDINGS_BY_DEFAULT))
        .map_err(|error| format!("Could not read the meeting recording retention setting: {error}"))
}

/* ------------------------------------------------------------------ commands */

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;

#[cfg(test)]
mod cancellation_tests {
    use super::until_cancelled;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn explicit_cancel_interrupts_a_stalled_operation() {
        let (tx, rx) = oneshot::channel();
        let (started, ready) = oneshot::channel();
        let task = tokio::spawn(until_cancelled(
            async move {
                let _ = started.send(());
                std::future::pending::<()>().await;
            },
            rx,
        ));
        assert!(ready.await.is_ok());
        let _ = tx.send(());
        let result = tokio::time::timeout(std::time::Duration::from_secs(1), task).await;
        assert!(matches!(result, Ok(Ok(None))));
    }

    #[tokio::test]
    async fn cancel_wins_over_queued_work() {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(());
        let polled = std::sync::atomic::AtomicBool::new(false);
        let result = until_cancelled(
            async {
                polled.store(true, std::sync::atomic::Ordering::SeqCst);
            },
            rx,
        )
        .await;
        assert!(result.is_none());
        assert!(!polled.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn dropping_sender_for_normal_stop_still_finishes() {
        let (tx, rx) = oneshot::channel::<()>();
        drop(tx);
        assert_eq!(until_cancelled(async { 42 }, rx).await, Some(42));
    }
}

#[cfg(all(test, feature = "tauri-test"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod provider_setting_tests;

#[cfg(all(test, windows, feature = "tauri-test"))]
#[path = "meeting/native_recovery_test.rs"]
mod native_recovery_test;
