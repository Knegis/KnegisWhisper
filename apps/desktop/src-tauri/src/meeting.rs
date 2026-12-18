//! Running a meeting: two captures, one recording on disk, live transcript.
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
//! - [`recorder`] — the thread that owns both captures, and everything about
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
//! **A recorder thread** owns both captures, because `cpal::Stream` is not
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
mod discard;
pub mod draft;
mod notes;
mod plan;
mod recorder;
pub mod recovery;
pub mod removal;
#[cfg(all(test, feature = "tauri-test"))]
mod runtime_harness;
mod save;
mod seams;
mod shell;
use plan::*;
use save::*;
use seams::Seams;
use shell::{MeetingShell, TauriShell, WindowChange};
mod watcher;

use config::{draft_config, resolve_client, resolve_key_ref, resolve_provider_config};

#[cfg(test)]
use notes::segment;
use notes::{
    can_label, pcm_bytes, select_transcript, transcribed_by, unlabelled, whisper_for_note,
    SavedTranscript, WholePass,
};
pub use recorder::Delivered;
use recorder::{
    spawn_recorder, Drained, Finished, Recorder, RecorderCommand, RecorderEnd, Unwritten,
};
pub use removal::RecordingRemoval;
use watcher::{Transition, WatchState};

use std::sync::mpsc as sync_mpsc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use kw_audio_core::{wav, LiveClock, SystemAudioSupport};
use kw_meeting_core::local::LocalWindowProvider;
use kw_meeting_core::{
    AudioChunk, AudioSource, Client, MeetingError, MeetingTranscript, MeetingTranscriptionProvider,
    TranscriptEvent,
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
const PROVIDER_KEY: &str = "meetings.provider";
/// The Whisper model the `local` provider uses, or empty for Automatic: what's
/// loaded, otherwise what dictation last chose. See
/// `local_model::MeetingServer`.
const MEETING_MODEL_KEY: &str = "meetings.localModel";
/// Settings key: whether each meeting's recording is deleted once its
/// transcript is saved (KNEG-409, [`removal`]). Read at Start into the plan.
const DELETE_RECORDINGS_KEY: &str = "meetings.deleteRecordings";
/// Settings key: terms to bias recognition towards.
#[cfg(test)]
const KEYTERMS_KEY: &str = "meetings.keyterms";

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

/// What can be said about the meeting session.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MeetingStatus {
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
    /// The provider in use, while there is one.
    pub provider: Option<String>,
    /// What the running meeting will be saved as (KNEG-365). `None` unless a
    /// meeting is recording: like `provider`, it belongs to the session.
    pub plan: Option<MeetingPlan>,
    pub elapsed_seconds: f64,
    pub sources: Option<Sources>,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SessionPhase {
    #[default]
    Idle,
    Starting,
    Recording,
    Finishing,
}

/// Decide whether the notification window has state to render.
///
/// A pure decision over the lifecycle phase and outstanding-offer flag rather
/// than over `AppHandle`, so a test can exercise the visibility invariant
/// without touching Tauri -- the same reason as `updater::is_configured`.
const fn microphone_under_way(phase: SessionPhase) -> bool {
    matches!(phase, SessionPhase::Starting | SessionPhase::Recording)
}

const fn window_has_something_to_say(phase: SessionPhase, offer_outstanding: bool) -> bool {
    !matches!(phase, SessionPhase::Idle) || offer_outstanding
}

/// Serialises meeting transitions and identifies the session completing them.
///
/// The generation is not an allowance for concurrent meetings. Starts are
/// refused while recording or finishing. It is the second line of defence: a
/// completion carrying an older generation cannot publish Idle or hide a
/// window belonging to a later session even if a future caller changes that
/// policy.
#[derive(Debug, Default)]
struct SessionLifecycle {
    phase: SessionPhase,
    generation: u64,
}

impl SessionLifecycle {
    fn begin_start(&mut self) -> Result<u64, &'static str> {
        if self.phase != SessionPhase::Idle {
            return Err("a meeting is already starting, recording, or finishing");
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = SessionPhase::Starting;
        Ok(self.generation)
    }

    fn started(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Starting {
            return false;
        }
        self.phase = SessionPhase::Recording;
        true
    }

    fn start_failed(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Starting {
            return false;
        }
        self.phase = SessionPhase::Idle;
        true
    }

    fn begin_finish(&mut self) -> Result<u64, &'static str> {
        if self.phase != SessionPhase::Recording {
            return Err("no meeting is being recorded");
        }
        self.phase = SessionPhase::Finishing;
        Ok(self.generation)
    }

    fn begin_recovery(&mut self) -> Result<u64, &'static str> {
        if self.phase != SessionPhase::Idle {
            return Err("finish the current meeting before recovering a recording");
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = SessionPhase::Finishing;
        Ok(self.generation)
    }

    fn finished(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.phase != SessionPhase::Finishing {
            return false;
        }
        self.phase = SessionPhase::Idle;
        true
    }

    const fn may_poll(&self) -> bool {
        matches!(self.phase, SessionPhase::Idle)
    }

    /// Detection may survey now: the generation to hand back to
    /// [`Self::still_may_poll`] once the survey is in (KNEG-613).
    const fn poll_ticket(&self) -> Option<u64> {
        if self.may_poll() {
            Some(self.generation)
        } else {
            None
        }
    }

    /// Detection may still use a survey begun with `ticket`: polling is
    /// allowed, and no session started or was recovered meanwhile. The phase
    /// alone can't say so, because a Start that failed or a meeting already
    /// stopped leaves it Idle again.
    const fn still_may_poll(&self, ticket: u64) -> bool {
        self.may_poll() && self.generation == ticket
    }
}

/// A meeting in progress.
struct Live {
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
    /// Present only for the local streaming provider. Released after the pump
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
    transcript_failure: Arc<OnceLock<String>>,
}

struct ProviderBuild {
    provider: Box<dyn MeetingTranscriptionProvider>,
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
        Self::assemble(
            Arc::new(TauriShell::new(app)),
            Seams::default(),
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

    /// Poll for meetings and offer to record one, once per meeting.
    ///
    /// Called on a timer. Returns nothing: an offer is delivered by showing the
    /// notification window, and there is deliberately no path from here to
    /// [`Self::start`].
    pub async fn poll_for_meetings(&self) {
        // Nothing to look for while a meeting is being recorded or finished. A
        // Start after this check may overlap one survey; its result is then
        // discarded by the check under the lock below.
        let Some(ticket) = self.lifecycle.lock().await.poll_ticket() else {
            return;
        };

        // Both readings from one process table, so the capture list and the
        // process list are the same instant. The survey reads every process and
        // every audio session on every capture device, synchronously, so it runs
        // on a blocking thread and before the lifecycle lock is taken: a Start or
        // Stop pressed meanwhile doesn't wait for it (KNEG-613; about 6 ms on an
        // 8-core laptop with 318 processes, measured 2026-12-10).
        let survey = match tokio::task::spawn_blocking(meeting_detect::survey).await {
            Ok(survey) => survey,
            Err(err) => {
                tracing::warn!(error = %err, "the meeting detection survey failed");
                return;
            }
        };
        let lists: Lists =
            kw_storage::settings::get_or(self.db.pool(), LISTS_KEY, Lists::default())
                .await
                .unwrap_or_default();
        let prompt = kw_storage::settings::get_or(self.db.pool(), PROMPT_KEY, PROMPT_BY_DEFAULT)
            .await
            .unwrap_or(PROMPT_BY_DEFAULT);

        // Hold the transition lock until the offer is delivered. A start cannot
        // slip between `consider` and the window operation, and finishing is not
        // mistaken for idle merely because it already took `Live` out. Asked
        // again here, because a meeting may have started during the survey, or
        // started and ended; the decision is made under the lock, from a
        // reading a few milliseconds old.
        let lifecycle = self.lifecycle.lock().await;
        if !lifecycle.still_may_poll(ticket) {
            return;
        }
        let detected = meeting_detect::detect(&survey.running, &survey.capturing, &lists);

        let transition = {
            let mut held = self.watch.lock().await;
            held.detected = detected.clone();
            held.microphone = Some(survey.microphone);
            // `consider` runs whether or not prompting is on, so its
            // already-offered bookkeeping stays correct if the setting is turned
            // on mid-call -- otherwise switching it on would immediately prompt
            // for a meeting that started an hour ago.
            held.watcher.consider(&detected, prompt)
        };

        match transition {
            Transition::Offer(offer) => {
                tracing::info!("meeting detected; recording offered");
                if let Err(err) = self.shell.offer(Some(&offer)) {
                    tracing::warn!(error = %err, "could not deliver the recording offer");
                }
                self.shell
                    .window(WindowChange::Show(crate::meeting_window::Mode::Compact));
            }
            Transition::Withdraw => {
                tracing::info!("the meeting behind the recording offer ended");
                if let Err(err) = self.shell.offer(None) {
                    tracing::warn!(error = %err, "could not withdraw the recording offer");
                }
                self.shell.window(WindowChange::Hide);
            }
            Transition::None => {}
        }

        // This must run after every poll that reached the transition, including
        // `None`: KNEG-167 is specifically the case where a missed hide edge
        // leaves no transition to correct the empty visible window.
        let offer_outstanding = {
            let held = self.watch.lock().await;
            held.watcher.outstanding_offer().is_some()
        };
        let has_something_to_say = window_has_something_to_say(lifecycle.phase, offer_outstanding);
        self.shell
            .window(WindowChange::Reconcile(has_something_to_say));
    }

    /// Dismiss the outstanding offer without recording.
    ///
    /// The provider stays suppressed until its current call ends, which is what
    /// stops a dismissed offer coming back five seconds later without swallowing
    /// the next call in a client that remains open.
    pub async fn dismiss(&self) {
        let lifecycle = self.lifecycle.lock().await;
        if !lifecycle.may_poll() {
            return;
        }
        let mut watch = self.watch.lock().await;
        if watch.watcher.outstanding_offer().is_none() {
            return;
        }
        watch.watcher.dismiss();
        drop(watch);
        self.shell.window(WindowChange::Hide);
        if let Err(err) = self.shell.offer(None) {
            tracing::warn!(error = %err, "could not clear the recording offer");
        }
    }

    /// Start the detection timer.
    ///
    /// Spawned once at startup and runs for the life of the process. The interval
    /// ticks regardless of how long a poll took, and a poll that overran simply
    /// makes the next one immediate rather than accumulating.
    ///
    /// `tauri::async_runtime::spawn`, not `tokio::spawn`. This is called from
    /// the `setup` hook, which runs on the main thread with no Tokio runtime
    /// entered, and bare `tokio::spawn` panics there -- taking the whole
    /// process down before the first window is usable. Every other background
    /// task in this crate already spawns this way; this one did not, and no
    /// test caught it because the panic needs a real Tauri app to happen in.
    pub fn watch(self: &Arc<Self>) {
        let runtime = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut ticker = tokio::time::interval(DETECT_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                runtime.poll_for_meetings().await;
            }
        });
    }

    /// Build the provider for an already-resolved `client`.
    ///
    /// An exhaustive match on [`Client`], which is the point of it being data: a
    /// new client stops this compiling until it says how to build one, and a
    /// provider with no client cannot reach here at all. Resolving the id to a
    /// `Client` is the caller's job now, because `start` also needs it to look
    /// up the credential slot before this is called.
    async fn provider(
        &self,
        client: Client,
        events: mpsc::UnboundedSender<TranscriptEvent>,
    ) -> Result<ProviderBuild, String> {
        match client {
            Client::LocalWindow => {
                // Before the port is read: a model change that is running is
                // waited for, so the windows go to the new model's server, and
                // none can begin while they go to it (KNEG-414). With a model
                // chosen for meetings, that model is loaded first.
                let model_loan = chosen_meeting_model(&self.db)
                    .await
                    .map(|model| self.meeting_server.loan(model));
                let using = match &model_loan {
                    Some(loan) => self.meeting_server.begin_on(loan.model_id()).await?,
                    None => {
                        self.local
                            .users
                            .begin(crate::local_model::ServerUser::Meeting)
                            .await
                    }
                };
                let recorded =
                    *self.local.port.read().map_err(|_| {
                        "the local model server's state could not be read".to_owned()
                    })?;
                // Started here when it is not running, as dictation and media
                // import already do (KNEG-387). Until this, Start failed with
                // "the local model server is not running" while the page said
                // Ready, because the provider needs no key and so was listed as
                // available.
                let port = crate::local_model::ensure_whisper(
                    &self.policy,
                    recorded,
                    self.local_revive.as_ref(),
                )
                .await
                .map_err(|err| format!("the local model server could not be started: {err}"))?;
                let model = self
                    .local
                    .model
                    .read()
                    .map_err(|_| "the local model could not be read".to_owned())?
                    .clone();

                let server = kw_transcription_core::local::WhisperServer::new(
                    self.policy.clone(),
                    port,
                    model,
                );
                Ok(ProviderBuild {
                    server_use: Some(using),
                    model_loan,
                    ..ProviderBuild::without_stream_lease(Box::new(local_window_provider(
                        server,
                        events,
                        self.local
                            .speech
                            .finder(kw_audio_core::vad::Context::Meeting),
                    )))
                })
            }
            Client::LocalStreaming => {
                // Started here rather than at launch: the model is 630 MB in
                // memory and a user who never records a meeting should never
                // pay for it. `start` is a no-op when the same model is
                // already up, which is what makes calling it per meeting
                // cheap.
                let model_id = kw_storage::settings::get_or(
                    self.db.pool(),
                    crate::sherpa_stream::STREAM_MODEL_KEY,
                    String::new(),
                )
                .await
                .unwrap_or_default();
                if model_id.is_empty() {
                    return Err("no streaming model is chosen. Pick one under Settings > \
                                Transcription > Local."
                        .to_owned());
                }

                let (port, stream_lease) = self.stream.start(&model_id).await?;
                Ok(ProviderBuild {
                    provider: Box::new(
                        kw_meeting_core::nemotron_socket::LocalStreaming::new(
                            self.policy.clone(),
                            port,
                        )
                        .with_live_events(events),
                    ),
                    stream_lease: Some(stream_lease),
                    server_use: None,
                    model_loan: None,
                })
            }
            Client::OpenAiRealtime => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::openai_socket::OpenAiRealtime::new(Arc::clone(&self.credentials))
                    .with_live_events(events),
            ))),
            Client::AssemblyAi => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::assemblyai_socket::AssemblyAiRealtime::new(Arc::clone(
                    &self.credentials,
                ))
                .with_live_events(events),
            ))),
            Client::DeepgramRealtime => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::deepgram_socket::DeepgramRealtime::new(Arc::clone(
                    &self.credentials,
                ))
                .with_live_events(events),
            ))),
        }
    }

    fn emit_state(&self, state: MeetingState) {
        self.shell.state(state);
    }

    /// Begin a meeting, to be saved as `plan` says.
    pub async fn start(
        &self,
        provider_id: &str,
        system_audio: bool,
        plan: MeetingPlan,
        calendar: CalendarLinkChoice,
    ) -> Result<Sources, String> {
        self.start_authorized(provider_id, system_audio, plan, calendar, None, None)
            .await
    }

    pub(crate) async fn start_authorized(
        &self,
        provider_id: &str,
        system_audio: bool,
        plan: MeetingPlan,
        calendar: CalendarLinkChoice,
        offer_generation: Option<u64>,
        api_guard: Option<&kw_local_api::discovery::AccessGuard>,
    ) -> Result<Sources, String> {
        let _microphone_use = crate::capture_interlock::CaptureInterlock::shared().recording()?;
        // Kept for the entire start, including provider connection. Polling and
        // stop therefore see `Starting`, never a transient idle slot between
        // reserving the session and publishing `Live`.
        let mut lifecycle = self.lifecycle.lock().await;
        if let Some(expected) = offer_generation {
            let watch = self.watch.lock().await;
            if watch.watcher.offer_generation() != Some(expected) {
                return Err("The meeting offer has ended.".into());
            }
        }
        let plan = plan_at_start(&self.db, plan, provider_id, calendar).await?;
        let generation = lifecycle.begin_start().map_err(str::to_owned)?;
        match self
            .start_live(provider_id, system_audio, plan, api_guard)
            .await
        {
            Ok(sources) => {
                if !lifecycle.started(generation) {
                    return Err("the meeting start was superseded".to_owned());
                }
                drop(lifecycle);

                // The one notification window is now the recording indicator,
                // whether this start came from its offer or from Settings. No
                // invisible offer may remain outstanding behind it.
                self.watch.lock().await.watcher.recording_started();

                tracing::info!(
                    provider = provider_id,
                    system_audio = sources.system_audio,
                    "meeting started"
                );
                self.emit_state(MeetingState::Recording);
                self.shell
                    .window(WindowChange::Show(crate::meeting_window::Mode::Panel));
                self.shell.window(WindowChange::Activatable(true));
                Ok(sources)
            }
            Err(err) => {
                let _ = lifecycle.start_failed(generation);
                Err(err)
            }
        }
    }

    /// List only files with no saved recording relation, while idle.
    pub async fn recoverable_recordings(
        &self,
    ) -> Result<Vec<recovery::RecoverableRecording>, String> {
        let Some(ticket) = self.lifecycle.lock().await.poll_ticket() else {
            return Ok(Vec::new());
        };
        let rows = recovery::refresh(&self.db, &self.recording_root()).await;
        if self.lifecycle.lock().await.still_may_poll(ticket) {
            rows
        } else {
            Ok(Vec::new())
        }
    }

    /// Recover one interrupted recording using the normal whole-file engine.
    pub async fn recover_recording(&self, storage_key: &str) -> Result<MeetingOutcome, String> {
        let generation = self
            .lifecycle
            .lock()
            .await
            .begin_recovery()
            .map_err(str::to_owned)?;
        self.begin_progress(generation, FinalisationKind::Recovery)
            .await;
        self.emit_state(MeetingState::Finishing);
        let result = self.recover_recording_inner(storage_key).await;
        self.end_progress(generation).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
        }
        result
    }

    async fn recover_recording_inner(&self, storage_key: &str) -> Result<MeetingOutcome, String> {
        let directory = self.recording_root();
        let path = kw_notes_core::recordings::resolve(&directory, storage_key)
            .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
            .ok_or("Invalid meeting recording name")?;
        let lease = kw_notes_core::recordings::ownership::exclusive(&path)?;
        let selected = recovery::scan(&self.db, &directory)
            .await?
            .into_iter()
            .find(|candidate| candidate.storage_key == storage_key)
            .ok_or("This recording is no longer available for recovery")?;
        let provisional_note_id = selected.note_id;
        let sidecar = draft::sidecar_path(&path);
        let notes = match std::fs::symlink_metadata(&sidecar) {
            Ok(metadata) if metadata.is_file() => {
                std::fs::read_to_string(&sidecar).map_err(|error| {
                    format!(
                        "Could not read typed notes at {}: {error}",
                        sidecar.display()
                    )
                })?
            }
            Ok(_) => {
                return Err(format!(
                    "Typed notes at {} are not a regular file",
                    sidecar.display()
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => {
                return Err(format!(
                    "Could not inspect typed notes at {}: {error}",
                    sidecar.display()
                ))
            }
        };
        let duration = kw_audio_core::wav::recover_interrupted(&path).map_err(|error| {
            format!(
                "Could not recover the recording at {}: {error}. Typed notes, if any, remain at {}",
                path.display(),
                sidecar.display()
            )
        })?;
        // Automatic, whatever was chosen since: the meeting it came from may
        // not have been on the `local` provider at all.
        // Speaker labels are added once the note is saved, as for Stop.
        let speakers_wanted = crate::diarization::is_enabled(&self.db).await;
        let (segments, speaker_note, transcription_error) =
            match self.transcribe_whole(&path, None).await {
                Ok(Some(pass)) => {
                    let (segments, speaker_note) = unlabelled(&pass, speakers_wanted);
                    (segments, speaker_note, None)
                }
                Ok(None) => (Vec::new(), None, None),
                Err(error) => (Vec::new(), None, Some(error)),
            };
        claimed_recovery_failure(
            &path,
            provisional_note_id,
            &segments,
            transcription_error.as_deref(),
        )?;
        let label_speakers = speakers_wanted && speaker_note.is_none() && !segments.is_empty();
        if segments.is_empty() && notes.trim().is_empty() {
            return Err(format!(
                "No note was saved from {}: {}. The recording remains available for another attempt.",
                path.display(),
                transcription_error.unwrap_or_else(|| "no speech was transcribed and there were no typed notes".into())
            ));
        }
        let mut details = if provisional_note_id.is_some() {
            "Recovered after the application closed while this meeting was being saved. The transcript is from the whole recording, transcribed afterwards."
        } else {
            "Recovered after an interrupted meeting. The recording may end abruptly, and the original capture-source details are unavailable."
        }.to_owned();
        if let Some(error) = transcription_error {
            details.push_str(&format!(
                " The whole-recording transcription failed: {error}. Typed notes were preserved."
            ));
        } else if segments.is_empty() {
            details.push_str(" Nothing was transcribed; this note contains the typed notes.");
        }
        if let Some(speaker_note) = speaker_note {
            details.push_str(&format!(" {speaker_note}"));
        }
        self.progress_stage(FinalisationStage::SavingNote).await;
        drop(lease);
        let outcome = save_recovered_labelling(
            &self.db,
            &path,
            storage_key,
            &notes,
            &segments,
            &details,
            duration,
            label_speakers,
            provisional_note_id,
        )
        .await?;
        if let MeetingOutcome::Saved { note_id, .. } = &outcome {
            if Some(*note_id) == provisional_note_id {
                self.shell.note_completed(*note_id);
            }
        }
        Ok(outcome)
    }

    /// Build and publish the live resources after `start` reserves a generation.
    async fn start_live(
        &self,
        provider_id: &str,
        system_audio: bool,
        resolved: calendar_link::StartPlan,
        api_guard: Option<&kw_local_api::discovery::AccessGuard>,
    ) -> Result<Sources, String> {
        let calendar_link::StartPlan {
            mut plan,
            mut notice,
            choices,
        } = resolved;
        let mut held = self.live.lock().await;
        if held.is_some() {
            return Err("a meeting is already being recorded".to_owned());
        }

        let client = resolve_client(provider_id)?;

        // Fail before anything is opened, not three seconds later at the
        // socket. See `resolve_key_ref`'s doc comment for the defect this
        // replaces.
        let key_ref = resolve_key_ref(provider_id, client, self.credentials.as_ref())?;

        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let built = match &self.seams.provider {
            Some(seam) => seam.build(client, events_tx).await,
            None => self.provider(client, events_tx).await,
        };
        let ProviderBuild {
            mut provider,
            stream_lease,
            server_use,
            model_loan,
        } = built?;

        let caps = provider.capabilities();
        // The provider's own first declared rate, and the pump converts to it.
        // This used to be hardcoded to 16 kHz, which meant OpenAI Realtime -- 24
        // kHz only -- could never have connected at all: `connect` would have
        // refused every time, correctly, and the client would have looked broken.
        let session_rate = match caps.sample_rates.first() {
            Some(rate) => *rate,
            None => {
                self.release_stream(stream_lease).await;
                return Err(format!(
                    "{} declares no sample rate, so nothing can be sent to it",
                    caps.name
                ));
            }
        };

        let language: String =
            kw_storage::settings::get_or(self.db.pool(), LANGUAGE_KEY, String::new())
                .await
                .unwrap_or_default();
        let keyterms = match kw_storage::dictionary::words(self.db.pool()).await {
            Ok(words) => words,
            Err(err) => {
                self.release_stream(stream_lease).await;
                return Err(format!("Could not read vocabulary: {err}"));
            }
        };

        // Refuses here, before anything is opened, when the provider cannot
        // detect a language and none is set -- see `resolve_provider_config`'s
        // doc comment. A guessed language would be a worse transcript that
        // looks like a working one, so this never picks one on its own.
        let config = match resolve_provider_config(
            provider_id,
            caps,
            key_ref,
            session_rate,
            &language,
            &keyterms,
        ) {
            Ok(config) => config,
            Err(err) => {
                self.release_stream(stream_lease).await;
                return Err(err);
            }
        };
        if let Err(err) = provider.connect(config).await {
            cancel_provider(provider.as_mut()).await;
            self.release_stream(stream_lease).await;
            return Err(err.to_string());
        }

        let (path, started_at) = recording_start(
            &self.recording_root(),
            chrono::Utc::now(),
            uuid::Uuid::new_v4(),
        );
        // The microphone chosen on the Dictation page: one choice for both
        // tasks (KNEG-341). Until this a meeting always opened the default.
        let microphone = crate::dictation::load_device(&self.db).await;
        let open = || match &self.seams.recorder {
            Some(seam) => seam.open(path.clone(), system_audio, microphone),
            None => spawn_recorder(path.clone(), system_audio, microphone),
        };
        let recorder = match api_guard {
            Some(guard) => guard.while_active(open).unwrap_or_else(|| {
                Err("Local API access was revoked before capture started.".into())
            }),
            None => open(),
        };
        let Recorder {
            audio,
            commands,
            sources,
            ended: recorder_end,
            levels,
        } = match recorder {
            Ok(recorder) => recorder,
            Err(err) => {
                cancel_provider(provider.as_mut()).await;
                self.release_stream(stream_lease).await;
                return Err(err);
            }
        };

        // The meters on the Meetings page: "You", and "Others" when system
        // audio opened (KNEG-371).
        self.shell.meters(levels);

        self.notes.begin(&path);
        // Beside the recording from its first second, as the typed notes are,
        // so a meeting recovered after a crash keeps its name, folder and
        // delete choice. Without it, recovery names the note for its start,
        // files it in no folder, and reads today's delete setting (KNEG-409).
        // Keep recording if writing fails, but drop the calendar link in memory
        // too: Stop must not link what Recover could never discover on disk.
        calendar_link::persist_start(&path, &mut plan, &mut notice);
        // There until this meeting ends where the application can see it, so
        // one that never does is told from a recording left on purpose.
        draft::mark_unfinished(&path);

        // The pump announces its own ending, which is the whole of KNEG-95's
        // fix: until now the failure was detected at second zero and reported
        // whenever the user happened to press Stop. What it must not announce
        // is the ending Stop asked for -- and since a provider that faults on
        // the final frame ends the pump *during* `finish_recording`, which can
        // run for minutes, that is the common case rather than a rare race.
        // `announce_transcript_ended` decides it under the `live` lock.
        let transcript_failure = Arc::new(OnceLock::new());
        let (cancel_pump, cancellation) = oneshot::channel();
        let pump = tokio::spawn({
            let shell = Arc::clone(&self.shell);
            let live = Arc::clone(&self.live);
            let mine = Arc::clone(&transcript_failure);
            let ended = Arc::clone(&recorder_end);
            async move {
                let result = pump(
                    provider,
                    session_rate,
                    audio,
                    events_rx,
                    Arc::clone(&shell),
                    cancellation,
                )
                .await;
                // No more live windows go to the server: a model change may
                // go ahead, whether this ended at Stop or on its own.
                drop(server_use);
                // On normal completion the audio channel has closed and the
                // recorder guard has run. Explicit cancellation can end sooner;
                // that path already took Live, so no failure is announced.
                let reason = live_transcript_ended(
                    result
                        .as_ref()
                        .map(|_| ())
                        .map_err(|failure| &failure.error),
                    ended.get().copied(),
                );
                announce_transcript_ended(&live, shell.as_ref(), &mine, reason).await;
                result
            }
        });

        *held = Some(Live {
            provider_id: provider_id.to_owned(),
            commands,
            pump,
            cancel_pump,
            recorder_end,
            recording_path: path,
            sources: sources.clone(),
            started: std::time::Instant::now(),
            plan,
            calendar_notice: notice,
            calendar_choices: choices,
            started_at,
            stream_lease,
            model_loan,
            transcript_failure,
        });

        Ok(sources)
    }

    /// Stop, finalize the transcript, and keep a note.
    ///
    /// **Everything below the `take` runs, whatever goes wrong.** This used to
    /// `?` out of three places -- the recorder thread having stopped, the
    /// recorder not answering, and the pump failing -- each of which left `Live`
    /// already taken and skipped the whole tail: no `OUTCOME_EVENT`, no
    /// `MeetingState::Idle`, no `meeting_window::set_visible(false)`, no
    /// `watch.forget`. The runtime was idle and the screen still said
    /// "Recording", with nothing left to press: `guard` in `useRefresh.ts` does
    /// not reload when a mutation throws, so the frontend stayed on `finishing`,
    /// where the meeting screen (then `SettingsMeetings.tsx`, now
    /// `views/Meetings.tsx`) renders no Stop or Discard and disables Start.
    /// Only restarting the application cleared it.
    ///
    /// A failure is an outcome now, not an early return -- `MeetingOutcome::
    /// Failed`, naming the WAV, which is already on disk by the time any of this
    /// can go wrong and is the one artefact that cannot be recreated.
    pub async fn stop(self: &Arc<Self>) -> Result<MeetingOutcome, String> {
        self.stop_session(None, None).await
    }

    async fn stop_session(
        self: &Arc<Self>,
        expected: Option<String>,
        last_edit: Option<(u64, String)>,
    ) -> Result<MeetingOutcome, String> {
        let (generation, live) = {
            let mut lifecycle = self.lifecycle.lock().await;
            let mut held = self.live.lock().await;
            let live = held.as_ref().ok_or("no meeting is being recorded")?;
            if expected.is_some() && expected != calendar_link::session_id(&live.recording_path) {
                return Err(
                    "That meeting already ended. Refresh to see the current recording.".into(),
                );
            }
            let generation = lifecycle.begin_finish().map_err(str::to_owned)?;
            (
                generation,
                held.take().ok_or("no meeting is being recorded")?,
            )
        };
        // This sends synchronously, before any UI, provider, file or editor work.
        let closing = close_recorder(&live.commands);
        let runtime = Arc::clone(self);
        // Losing an IPC caller must not abandon the recording in Finishing.
        tokio::spawn(async move {
            if let (Some(session), Some((revision, text))) = (expected, last_edit) {
                // A stage which arrived later wins over this button's snapshot.
                let _ = runtime.notes.stage(&session, revision, text);
            }
            runtime.finish_stop(generation, live, closing).await
        })
        .await
        .map_err(|_| "Meeting processing was interrupted. Check Meetings for recovery.".to_owned())
    }

    async fn finish_stop(
        &self,
        generation: u64,
        live: Live,
        closing: impl std::future::Future<Output = Result<Finished, String>>,
    ) -> MeetingOutcome {
        self.begin_progress(generation, FinalisationKind::Stop)
            .await;
        let notes = self.notes.take();
        self.emit_state(MeetingState::Finishing);
        let confirm = async {
            let result = closing.await;
            // A dropped reply on unwind can precede the device destructors.
            while result.is_err() && live.recorder_end.get().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            result
        };
        tokio::pin!(confirm);
        let closed = match tokio::time::timeout(Duration::from_secs(3), &mut confirm).await {
            Ok(result) => result,
            Err(_) => {
                self.progress_stage(FinalisationStage::StopUnconfirmed)
                    .await;
                confirm.await
            }
        };
        self.progress_stage(FinalisationStage::FinishingLiveTranscript)
            .await;
        self.notes.flush().await;
        let Live {
            provider_id,
            mut pump,
            cancel_pump,
            recording_path,
            stream_lease,
            model_loan,
            plan,
            started_at,
            ..
        } = live;
        let save = SaveAs {
            title: note_title(plan.title.as_deref(), started_at),
            plan,
            notes,
            whole_pass_model: model_loan.as_ref().map(|loan| loan.model_id().to_owned()),
        };

        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            self.shell.remember_panel_placement(),
        )
        .await;
        self.shell
            .window(WindowChange::Show(crate::meeting_window::Mode::Compact));

        let transcript = match tokio::time::timeout(Duration::from_secs(30), &mut pump).await {
            Ok(transcript) => pump_result(transcript),
            Err(_) => {
                let _ = cancel_pump.send(());
                let (retained, _) = pump_result(pump.await);
                (
                    retained,
                    Some("Live transcription timed out while stopping.".into()),
                )
            }
        };
        self.release_stream(stream_lease).await;
        let outcome = self
            .finish_recording(&provider_id, closed, transcript, &recording_path, &save)
            .await;
        // The note is saved, so nothing needs the meeting's model any more.
        drop(model_loan);
        // Whatever the outcome, the meeting ended here and not in a crash.
        draft::clear_unfinished(&recording_path);
        // Before Idle is published: a Quit waiting for this meeting to be
        // saved must see that it was not.
        if !matches!(outcome, MeetingOutcome::Saved { .. }) {
            crate::quit::meeting_ended_without_note();
        } else {
            self.notes.settled(&recording_path);
        }

        self.end_progress(generation).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
            self.shell.window(WindowChange::Hide);
            self.shell.window(WindowChange::Activatable(false));
            // Recording one Zoom call must not stop the next being offered,
            // even if Zoom never quit in between.
            self.watch.lock().await.watcher.forget(&provider_id);

            self.shell.outcome(&outcome);
        }
        outcome
    }

    /// Turn the recorder and provider replies into one outcome.
    ///
    /// Split out of [`MeetingRuntime::stop`] precisely so that `stop`'s tail
    /// runs on every path through here. Nothing in this function returns an
    /// `Err`: every failure it can meet becomes a `MeetingOutcome`.
    async fn finish_recording(
        &self,
        provider_id: &str,
        closed: Result<Finished, String>,
        live_transcript: (MeetingTranscript, Option<String>),
        recording_path: &std::path::Path,
        save: &SaveAs,
    ) -> MeetingOutcome {
        let path = recording_path.display().to_string();
        let finished = match closed {
            Ok(finished) => finished,
            Err(reason) => {
                tracing::error!(provider = provider_id, %reason, "the recording could not be closed");
                let mut message = failed_message(&path, &reason);
                // Only the typed notes' sidecar goes, on both arms below. The
                // recording is left with no note, so Meetings offers it under
                // Interrupted, and the plan beside it is what names and files
                // a note recovered from it (KNEG-365) and decides whether its
                // recording is kept (KNEG-409).
                let partial = SavedTranscript {
                    segments: notes::running_segments(&live_transcript.0),
                    speaker_note: None,
                    from_partials: true,
                    used_streaming: false,
                };
                if let Some(mut note) = compose_note(
                    save.title.clone(), &save.notes, &partial.segments,
                    "The recorder failed to close normally. These are the typed notes and any available live captions. Check Meetings to recover the recording.",
                    0.0, transcribed_by(provider_id, &partial).as_ref(),
                ) {
                    note.audio_duration_seconds = None;
                    self.progress_stage(FinalisationStage::SavingNote).await;
                    if save_pending_note(&self.db, &save.plan, note, recording_path).await.is_some() {
                        self.notes.settled(recording_path);
                        draft::remove_sidecar(recording_path);
                        message.push_str(" A note keeps the available text. Recover the recording from Meetings.");
                    } else {
                        message.push_str(" Check Meetings for recovery or copy the unsaved draft before quitting.");
                    }
                } else {
                    draft::remove_sidecar(recording_path);
                }
                return MeetingOutcome::Failed { message };
            }
        };

        let (transcript, failure) = live_transcript;
        self.keep(provider_id, finished, transcript, failure.as_deref(), save)
            .await
    }

    /// Abandon the meeting and delete the recording.
    #[cfg(test)]
    async fn cancel(self: &Arc<Self>) -> Result<(), String> {
        self.cancel_session(None).await
    }

    async fn cancel_session(self: &Arc<Self>, expected: Option<String>) -> Result<(), String> {
        let runtime = Arc::clone(self);
        tokio::spawn(async move { runtime.discard_session(expected).await })
            .await
            .map_err(|_| "Discard was interrupted. Check Meetings for pending work.".to_owned())?
    }

    async fn discard_session(&self, expected: Option<String>) -> Result<(), String> {
        let (generation, live) = {
            let mut lifecycle = self.lifecycle.lock().await;
            let mut held = self.live.lock().await;
            if let (Some(expected), Some(live)) = (expected, held.as_ref()) {
                if Some(expected) != calendar_link::session_id(&live.recording_path) {
                    return Err("That meeting already ended. Nothing was discarded.".into());
                }
            }
            let generation = lifecycle.begin_finish().map_err(str::to_owned)?;
            (
                generation,
                held.take().ok_or("no meeting is being recorded")?,
            )
        };
        let recording_path = live.recording_path.clone();
        let marker = {
            let path = recording_path.clone();
            // Freeze the revision before preparing the receipt. An edit arriving
            // during disk I/O must never receive a false acknowledgement.
            let text = self.notes.take();
            let plan = live.plan.clone();
            let started = live.started_at;
            tokio::task::spawn_blocking(move || discard::begin(&path, text, &plan, started))
                .await
                .unwrap_or_else(|_| Err("Discard preparation interrupted".into()))
        };
        if let Err(error) = marker {
            self.notes.resume(&recording_path);
            self.live.lock().await.replace(live);
            self.lifecycle.lock().await.phase = SessionPhase::Recording;
            self.emit_state(MeetingState::Recording);
            return Err(format!("Still recording. Could not record the discard request: {error}. Press Stop and save to keep the meeting."));
        }
        let (reply, released) = oneshot::channel();
        let _ = live.commands.send(RecorderCommand::Cancel { reply });
        self.emit_state(MeetingState::Finishing);
        let _ = live.cancel_pump.send(());
        self.notes.flush().await;
        let _ = live.pump.await;
        self.release_stream(live.stream_lease).await;
        if released.await.is_err() {
            while live.recorder_end.get().is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let result = discard::finish(&self.db, &recording_path).await;
        if self.lifecycle.lock().await.finished(generation) {
            self.emit_state(MeetingState::Idle);
            self.shell.window(WindowChange::Hide);
            self.shell.window(WindowChange::Activatable(false));
            self.watch.lock().await.watcher.forget(&live.provider_id);
            let outcome = match &result {
                Ok(note_id) => {
                    self.notes.settled(&recording_path);
                    MeetingOutcome::Cancelled { note_id: *note_id }
                }
                Err(_) => MeetingOutcome::Failed {
                    message: "Discard is pending. Reopen Meetings to finish saving the notes and deleting audio.".into(),
                },
            };
            self.shell.outcome(&outcome);
        }
        result
            .map(|_| ())
            .map_err(|error| format!("Discard is pending. {error}"))
    }

    /// Close a meeting that is being recorded because the application is
    /// exiting, and keep everything it has.
    ///
    /// The recorder is closed as Stop closes it, so the WAV has its header, and
    /// nothing more is done: no transcription, no note. The recording, what
    /// was typed, the plan and the marker that says the meeting never ended
    /// all stay, and the next launch offers it for recovery from every screen.
    ///
    /// Until KNEG-563 the shutdown called [`Self::cancel`] here, which deleted
    /// the recording of a meeting nobody had chosen to discard.
    ///
    /// Does nothing while a meeting is being saved or none is running. The
    /// phase is left at finishing on purpose: the process is ending, and that
    /// refuses a new meeting until it has.
    pub async fn end_for_exit(&self) {
        if self.lifecycle.lock().await.begin_finish().is_err() {
            return;
        }
        let Some(live) = self.live.lock().await.take() else {
            return;
        };
        // Asked for first, briefly: the meeting window may hold an edit it has
        // not sent yet, and nothing can be written once the notes are closed.
        // An exit cannot wait long or ask again, so a window that does not
        // answer costs that last edit and nothing else.
        let closing = close_recorder(&live.commands);
        if let Err(reason) = self
            .shell
            .flush_typed_notes(std::time::Duration::from_secs(2))
            .await
        {
            tracing::warn!(%reason, "typed notes could not be collected while exiting");
        }
        // Closed and flushed, so the last words typed are in the sidecar.
        let _ = self.notes.take();
        self.notes.flush().await;

        let closed = closing.await;
        let _ = live.cancel_pump.send(());
        if let Err(err) = live.pump.await {
            tracing::warn!(error = %err, "the transcription task failed while exiting");
        }
        self.release_stream(live.stream_lease).await;
        match closed {
            Ok(_) => tracing::info!(
                recording = %live.recording_path.display(),
                "the application is exiting during a meeting; its recording is kept for recovery"
            ),
            Err(reason) => tracing::warn!(
                recording = %live.recording_path.display(),
                %reason,
                "the recording could not be closed while exiting; it is kept as it is"
            ),
        }
    }

    async fn release_stream(&self, lease: Option<crate::sherpa_stream::StreamLease>) {
        if let Some(lease) = lease {
            self.stream.release(lease).await;
        }
    }

    /// Whether a meeting is starting or recording, so its microphone is open
    /// or about to be: what the microphone check asks before opening it
    /// (KNEG-364). A start holds the lifecycle until it has finished, so a
    /// check asked during one waits it out, as [`Self::status`] does, and
    /// answers for how it ended. Finishing is not under way: the microphone
    /// is closed by then.
    pub async fn is_under_way(&self) -> bool {
        microphone_under_way(self.lifecycle.lock().await.phase)
    }

    /// What the meeting is doing, and nothing else.
    ///
    /// The same answer as [`Self::status`] gives in `state`, without the
    /// settings read, the detection data and the window checks the screen
    /// needs and a caller that polls does not.
    pub async fn state(&self) -> MeetingState {
        let phase = self.lifecycle.lock().await.phase;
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
        let system_audio = kw_audio_core::system_audio::support();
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
        let phase = self.lifecycle.lock().await.phase;
        let held = self.live.lock().await;
        let session_id = calendar_link::running_session_id(
            phase,
            held.as_ref().map(|live| live.recording_path.as_path()),
        );
        let running = matches!(phase, SessionPhase::Recording | SessionPhase::Finishing);
        if let Some(actual) = notification_activatable {
            if actual != running {
                tracing::warn!(
                    actual,
                    running,
                    "meeting notification activation differs from meeting state"
                );
            }
        }

        if phase == SessionPhase::Finishing {
            MeetingStatus {
                finalisation: self.finalisation.lock().await.snapshot(),
                state: MeetingState::Finishing,
                transcript_failure: None,
                provider: None,
                plan: None,
                session_id,
                calendar_notice: None,
                calendar_choices: Vec::new(),
                elapsed_seconds: 0.0,
                sources: None,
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
                    finalisation: self.finalisation.lock().await.snapshot(),
                    state: live_state(
                        live.transcript_failure.get().is_some(),
                        live.pump.is_finished(),
                        live.recorder_end.get().copied(),
                    ),
                    transcript_failure: live.transcript_failure.get().cloned(),
                    provider: Some(live.provider_id.clone()),
                    plan: Some(live.plan.clone()),
                    session_id,
                    calendar_notice: live.calendar_notice,
                    calendar_choices: live.calendar_choices.clone(),
                    elapsed_seconds: live.started.elapsed().as_secs_f64(),
                    sources: Some(live.sources.clone()),
                    system_audio,
                    microphone,
                    detected,
                    offer,
                    prompt_on_detect,
                    notification_excluded,
                    notification_activatable,
                },
                None => MeetingStatus {
                    finalisation: self.finalisation.lock().await.snapshot(),
                    state: MeetingState::Idle,
                    transcript_failure: None,
                    provider: None,
                    plan: None,
                    session_id,
                    calendar_notice: None,
                    calendar_choices: Vec::new(),
                    elapsed_seconds: 0.0,
                    sources: None,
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

    /// Save the streaming transcript or recover from the recording, then write the note.
    ///
    /// `live_failure` carries why the streaming transcription stopped, when it
    /// did. It changes two things and nothing else: an empty result becomes
    /// `Failed` naming the provider's own words rather than `NothingTranscribed`
    /// -- which is the sentence a genuinely quiet room gets, and the confusion
    /// KNEG-79 is about -- and a note that *was* produced says in its own text
    /// that the live half failed.
    async fn keep(
        &self,
        provider_id: &str,
        finished: Finished,
        transcript: MeetingTranscript,
        live_failure: Option<&str>,
        save: &SaveAs,
    ) -> MeetingOutcome {
        let path = finished.path.display().to_string();
        let notes = save.notes.as_str();

        if let Some(unwritten) = &finished.unwritten {
            tracing::error!(
                seconds = unwritten.seconds,
                first_error = %unwritten.first_error,
                "the meeting recording is missing audio it could not write"
            );
        }
        if finished.clipped > 0 {
            // Counted rather than corrected -- see `MixFeed`. A number here is
            // what would justify building a limiter.
            tracing::warn!(
                clipped = finished.clipped,
                "the mixed recording exceeded full scale and was clamped"
            );
        }

        // Speaker labels are not worked out here. The note is saved first and
        // they are added to it afterwards (`crate::speaker_labels`): the
        // analysis takes minutes, and a note that does not exist yet is lost
        // with whatever ends the application during them.
        let speakers_wanted = crate::diarization::is_enabled(&self.db).await;
        let has_audio = finished.mic_delivered == Delivered::Audio
            || finished.system_delivered == Delivered::Audio;
        let lease = match kw_notes_core::recordings::ownership::reading(&finished.path) {
            Ok(lease) => lease,
            Err(message) => return MeetingOutcome::Failed { message },
        };
        let provisional = if notes::live_is_whole(provider_id, &transcript, live_failure, has_audio)
        {
            None
        } else {
            save_provisional(&self.db, save, &finished, &transcript, provider_id).await
        };
        let saved = select_transcript(provider_id, &transcript, live_failure, has_audio, async {
            match self
                .transcribe_whole(&finished.path, save.whole_pass_model.as_deref())
                .await?
            {
                Some(pass) => Ok(unlabelled(&pass, speakers_wanted)),
                None => Ok((Vec::new(), None)),
            }
        })
        .await;
        // The route of the text being saved, not of the live view (KNEG-368).
        let made_by = transcribed_by(provider_id, &saved);
        drop(lease);
        let label_speakers = speakers_wanted && can_label(&saved);
        let from_partials = saved.from_partials;

        if saved.segments.is_empty() && notes.trim().is_empty() {
            if let Some(provisional) = &provisional {
                if let Err(error) =
                    kw_notes_core::provisional::discard(self.db.pool(), provisional.note_id).await
                {
                    tracing::warn!(%error, "could not discard the empty provisional meeting note");
                }
            }

            // The distinction this whole change exists for. An empty result used
            // to become `NothingTranscribed` whatever caused it, and that is
            // what a quiet room produces -- so a provider that rejected the
            // session and a room with nobody talking arrived on screen as the
            // same sentence. A provider that said something was wrong now says
            // it here instead.
            //
            // The recording keeps no note, so it is offered under Interrupted:
            // the plan stays beside it to name, file and keep or delete a
            // note recovered from it.
            draft::remove_sidecar(&finished.path);
            return match live_failure {
                Some(reason) => MeetingOutcome::Failed {
                    message: failed_message(&path, reason),
                },
                None => MeetingOutcome::NothingTranscribed {
                    recording_path: path,
                    mic: finished.mic_delivered,
                    system: finished.system_delivered,
                    reconnects: transcript.reconnects,
                },
            };
        }

        let Some((note, removal)) = compose_stopped(
            save,
            &finished,
            &saved,
            transcript.gaps,
            live_failure,
            made_by.as_ref(),
        ) else {
            return MeetingOutcome::Failed {
                message: "The meeting note had no content".into(),
            };
        };
        self.progress_stage(FinalisationStage::SavingNote).await;
        let completed = if let Some(provisional) = &provisional {
            match complete_stopped(&self.db, provisional, &note, &finished, removal, label_speakers).await {
                Ok(Some(stopped)) => {
                    self.shell.note_completed(stopped.note_id);
                    Some(stopped)
                }
                Ok(None) => return MeetingOutcome::Failed { message: "The recording changed during processing. Refresh Meetings before retrying.".into() },
                Err(err) => return MeetingOutcome::Failed {
                    message: format!("The recording is at {path} but the whole transcript could not be saved to its note: {err}. The note keeps what was saved when the meeting stopped; press Recover on this recording under Meetings to try again."),
                },
            }
        } else {
            None
        };
        let stopped = match completed {
            Some(stopped) => Ok(stopped),
            None => {
                save_stopped_labelling(
                    &self.db,
                    note,
                    &save.plan,
                    &finished.path,
                    finished.duration_seconds,
                    removal,
                    label_speakers,
                )
                .await
            }
        };
        match stopped {
            Ok(stopped) => MeetingOutcome::Saved {
                note_id: stopped.note_id,
                speaker_labels_pending: stopped.speaker_labels_pending,
                duration_seconds: finished.duration_seconds,
                recording_path: path,
                recording_attached: stopped.recording_attached,
                gaps: if from_partials { transcript.gaps } else { 0 },
                reconnects: transcript.reconnects,
                transcript_is_partials: from_partials && !saved.segments.is_empty(),
                folder_missing: stopped.folder_missing,
                recording_removal: stopped.recording_removal,
                recording_removal_error: stopped.recording_removal_error,
                unwritten_seconds: finished.unwritten.as_ref().map_or(0.0, |lost| lost.seconds),
            },
            Err(err) => {
                tracing::error!(error = %err, provider = provider_id, "could not save the meeting note");
                MeetingOutcome::Failed {
                    message: format!(
                        "The recording is at {path} but the note could not be saved: {err}{}",
                        if notes.trim().is_empty() {
                            String::new()
                        } else {
                            " Check Meetings for recovery or copy the unsaved draft before quitting.".into()
                        }
                    ),
                }
            }
        }
    }

    /// Transcribe the finished recording in one request, on `chosen_model` when
    /// one was chosen for this meeting.
    async fn transcribe_whole(
        &self,
        path: &std::path::Path,
        chosen_model: Option<&str>,
    ) -> Result<Option<WholePass>, String> {
        self.progress_stage(FinalisationStage::TranscribingRecording)
            .await;
        if let Some(seam) = &self.seams.whole_pass {
            return seam.transcribe(path, chosen_model).await;
        }
        use kw_transcription_core::local::Inference;

        // This pass's use of the whisper server, held until its one request is
        // answered, so a model change can't stop the server under it
        // (KNEG-414). Taken before the port is read, so a change that is
        // running is waited for. Not when a Parakeet model is selected: that
        // wins below and uses no server, and holding one would refuse a change
        // for nothing. A chosen model is loaded again if somebody changed the
        // model in the moment since the live windows ended, and a refusal then
        // keeps the partials, as any failure of this pass does.
        let _using = match chosen_model {
            Some(model) => Some(self.meeting_server.begin_on(model).await?),
            None if crate::local_asr::resolve(&self.sherpa).is_none() => Some(
                self.local
                    .users
                    .begin(crate::local_model::ServerUser::Meeting)
                    .await,
            ),
            None => None,
        };

        // The same engine dictation would use, through the same function, and
        // that is the whole of the 2026-09-01 fix. This used to build a
        // `WhisperServer` directly and fail with "the local model server is not
        // running" whenever a sherpa model was selected -- which is the
        // documented one-local-engine state, so the whole-recording pass was
        // failing for anybody who had chosen Parakeet, and every meeting note
        // silently became the live partials. Found by a person reading a saved
        // note, not by a test.
        let whisper = {
            let port = *self
                .local
                .port
                .read()
                .map_err(|_| "the local model server's state could not be read".to_owned())?;
            let model = self
                .local
                .model
                .read()
                .map_err(|_| "the local model could not be read".to_owned())?
                .clone();
            port.map(|port| {
                whisper_for_note(
                    self.policy.clone(),
                    port,
                    model,
                    self.local
                        .speech
                        .finder(kw_audio_core::vad::Context::Meeting),
                )
            })
        };

        let engine =
            whole_pass_engine(chosen_model.is_some(), &self.sherpa, whisper)?.ok_or_else(|| {
                "no local engine is available: start a model under Settings > Transcription > Local"
                    .to_owned()
            })?;

        let wav = std::fs::read(path).map_err(|e| format!("could not read the recording: {e}"))?;

        match engine.transcribe(wav, None, None).await? {
            // Timings are kept when the engine produced them and the note is
            // no worse without them. Until 2026-09-01 both arms collapsed to
            // one string, with a comment saying this pass "is not asked for
            // timings" -- true then, and the reason speaker labels had nothing
            // to attach to. Until 2026-09-26 it was still not asked for them
            // on whisper: the server was built bare, so the request said
            // `json` and `Text` came back every time (KNEG-326; see
            // `whisper_for_note`). `Text` remains a possible answer from an
            // engine that reports no timings, so an empty `timings` stays an
            // ordinary state rather than a fault, and `labelled` says so on
            // the note.
            Inference::Timed { text, segments } if !text.trim().is_empty() => Ok(Some(WholePass {
                text,
                timings: segments,
            })),
            Inference::Text(text) if !text.trim().is_empty() => Ok(Some(WholePass {
                text,
                timings: Vec::new(),
            })),
            Inference::Text(_) | Inference::Timed { .. } | Inference::Empty => Ok(None),
            Inference::Rejected { status, body } => {
                Err(format!("the local server answered {status}: {body}"))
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

/// Ask the recorder to stop, and wait for what it wrote.
///
/// A free function taking the command channel rather than a `MeetingRuntime`
/// method, for the reason `resolve_key_ref` is one: it can then be reasoned
/// about, and its three failures named, with no `AppHandle` in sight. Each of
/// those three used to be a `?` in `stop`.
fn close_recorder(
    commands: &sync_mpsc::Sender<RecorderCommand>,
) -> impl std::future::Future<Output = Result<Finished, String>> + use<> {
    let (reply, result) = oneshot::channel();
    let sent = commands.send(RecorderCommand::Finish { reply }).is_ok();
    async move {
        if !sent {
            return Err("the recording thread had already stopped".to_owned());
        }
        result
            .await
            .map_err(|_| "the recording thread did not answer".to_owned())?
    }
}

/// A failed provider can still supply usable text. Report both together so
/// Stop can identify the fallback and retain the original audio.
fn pump_result(
    joined: Result<PumpResult, tokio::task::JoinError>,
) -> (MeetingTranscript, Option<String>) {
    match joined {
        Ok(Ok(transcript)) => (transcript, None),
        // The provider's own words. Since `MeetingError::ProviderFault` exists
        // that includes what the provider said was wrong, rather than what our
        // own send call complained about afterwards. Through
        // `live_transcript_ended` so that the sentence the indicator showed
        // mid-meeting and the sentence the outcome ends with are the same one.
        // The recorder is irrelevant on this arm: the error came from the
        // provider, and it is what the user needs to read.
        Ok(Err(failure)) => (
            failure.retained,
            Some(live_transcript_ended(Err(&failure.error), None)),
        ),
        // A panic in the pump, or the task being aborted. Neither should happen;
        // both used to leave the screen stuck on "Recording" for ever.
        Err(err) => (
            MeetingTranscript::default(),
            Some(format!("the transcription task failed: {err}.")),
        ),
    }
}

/// The sentence a meeting that could not be transcribed ends with.
///
/// The recording leads, because it is the artefact that cannot be recreated and
/// the note can be rebuilt from it by hand. Same shape as the one failure
/// message that already existed, in `keep`, for a note that could not be saved.
fn failed_message(recording_path: &str, reason: &str) -> String {
    format!(
        "The recording is at {recording_path} but the meeting could not be transcribed: {reason}"
    )
}

/// Why the live transcription is no longer running, in the words a screen uses.
///
/// One formatter for the two places that need the sentence -- the announcement
/// the moment it happens, and [`pump_result`] at Stop -- so the indicator and
/// the outcome cannot describe one failure two ways. Pure, so the sentence can
/// be checked with no `AppHandle` in sight.
///
/// **The `Ok` arm is the one worth reading twice.** The pump returns `Ok` when
/// the audio channel closes, and at Stop that is exactly what is supposed to
/// happen -- `close_recorder` drops the sender. Reaching here with `Ok` instead
/// means the channel closed with no Stop behind it, and `record` has no path
/// that ends by itself: it returns on `Finish`, on `Cancel`, and on the command
/// channel disconnecting, all three of which run only after `stop` or `cancel`
/// has taken the session. So this arm means the recording thread panicked, and
/// the recording has stopped along with the transcription.
///
/// That is the one case where [`MeetingState::RecordingWithoutTranscript`] is
/// wrong in its first word, and it is reported anyway, because the alternative
/// is the silence this whole change exists to end -- and because the sentence,
/// which is what a person actually reads, says the true thing. Filed as
/// KNEG-116 rather than left here: a fifth state for a case reachable only by a
/// panic was more machinery than the fact justified, and that is a judgement
/// somebody should be able to revisit.
fn live_transcript_ended(
    outcome: Result<(), &MeetingError>,
    recorder: Option<RecorderEnd>,
) -> String {
    match (outcome, recorder) {
        // The thread's own account, which is the sentence this used to have to
        // hedge. Before KNEG-116 every `Ok` arm read "the recording thread
        // stopped" whether it had returned or unwound, because a closed audio
        // channel looks the same either way.
        (Ok(()), Some(RecorderEnd::Panicked)) => {
            "the recording thread stopped unexpectedly, so nothing further is being recorded \
             or transcribed. What was captured before it stopped is still on disk, and Stop \
             will transcribe it."
                .to_owned()
        }
        (Ok(()), Some(RecorderEnd::OnPurpose)) => {
            "the recording finished, so nothing further is being recorded or transcribed."
                .to_owned()
        }
        // The guard has not run yet. Reachable only in the instant between the
        // sender dropping and the thread's frame unwinding past it, and the
        // old wording is right for exactly that: something ended, and this does
        // not yet know what.
        (Ok(()), None) => {
            "the recording thread stopped, so nothing further is being recorded or transcribed."
                .to_owned()
        }
        (Err(err), _) => format!("{err}."),
    }
}

/// What to say about a session that has not been stopped.
///
/// `announced` is whether the pump's ending has been recorded; `pump_finished`
/// is whether the task has ended at all.
///
/// **The second is not redundant, and the ordering is why.** The announcement
/// is written by the pump's own task *before* it returns, so the join handle
/// cannot report `is_finished` first. "Finished, and nothing announced" therefore
/// means exactly one thing: the task panicked, or it was aborted. There is no
/// sentence for that -- a panic has no provider behind it -- and the screen
/// should still not claim a transcript is being produced.
///
/// KNEG-95 named `status()` not consulting `pump.is_finished()` as part of the
/// gap. This is that, narrowed to the case the fault cell cannot cover.
const fn live_state(
    announced: bool,
    pump_finished: bool,
    recorder: Option<RecorderEnd>,
) -> MeetingState {
    // First, because it is the strongest claim available: the thread said so
    // itself. `announced` and `pump_finished` are both about the transcription,
    // and neither can tell whether anything is still being recorded.
    if matches!(recorder, Some(RecorderEnd::Panicked)) {
        return MeetingState::Stalled;
    }
    if announced || pump_finished {
        MeetingState::RecordingWithoutTranscript
    } else {
        MeetingState::Recording
    }
}

/// Whether the session found under the lock is the one this ending belongs to.
///
/// Pure, and the whole of the local race it settles. The lifecycle state refuses
/// a second meeting while the first is finishing, but this task should still
/// identify its own session rather than relying on a separate lock's policy.
///
/// Identity is the cell itself rather than a counter, because the cell is
/// already per-session and already shared with exactly the task that needs it.
fn is_this_session(found: Option<&Arc<OnceLock<String>>>, mine: &Arc<OnceLock<String>>) -> bool {
    found.is_some_and(|cell| Arc::ptr_eq(cell, mine))
}

/// Say that the live transcription has ended, if the meeting is still running.
///
/// **The lock is the arbiter.** `stop` and `cancel` take the session out under
/// it, so holding it while both deciding and emitting is what keeps this from
/// overwriting `Finishing` with a state the user would then be stuck looking at
/// until the whole-file pass returned. Emitting after releasing the lock would
/// reopen exactly that window.
///
/// No deadlock with `stop`: it takes the session in one statement and drops the
/// guard before it awaits this task, so the lock is free by the time it does.
///
/// `start` holds the guard across its whole body, and that turns out to be the
/// other half of the ordering. A provider that refuses on the first chunk ends
/// the pump while `start` is still running, and this task then waits -- so
/// `start`'s own `emit_state(Recording)` lands first and this one lands after
/// it. Blocked on the lock is the correct place for it to be: the answer is the
/// same one, delivered in an order the screen can follow.
async fn announce_transcript_ended(
    live: &Mutex<Option<Live>>,
    shell: &dyn MeetingShell,
    mine: &Arc<OnceLock<String>>,
    reason: String,
) {
    let held = live.lock().await;
    if !is_this_session(held.as_ref().map(|live| &live.transcript_failure), mine) {
        // Stop or Discard already took the session, so this ending is the one
        // that was asked for. `pump_result` reports it from there.
        return;
    }

    tracing::error!(
        %reason,
        "the live transcription ended while the meeting was still recording"
    );
    let _ = mine.set(reason);
    shell.state(MeetingState::RecordingWithoutTranscript);
}

/// Interrupt even an in-flight provider operation. Dropping the sender (normal
/// Stop) is not cancellation; only an explicit signal discards transcription.
async fn until_cancelled<T>(
    work: impl std::future::Future<Output = T>,
    cancellation: oneshot::Receiver<()>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = async {
            if cancellation.await.is_err() {
                std::future::pending::<()>().await;
            }
        } => None,
        result = work => Some(result),
    }
}

async fn cancel_provider(provider: &mut dyn MeetingTranscriptionProvider) {
    match tokio::time::timeout(std::time::Duration::from_secs(5), provider.cancel()).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => tracing::warn!(error = %err, "provider cancellation failed"),
        Err(_) => tracing::warn!("provider cancellation timed out; dropping its sockets"),
    }
}

struct PumpFailure {
    error: MeetingError,
    retained: MeetingTranscript,
}

type PumpResult = Result<MeetingTranscript, Box<PumpFailure>>;

async fn pump(
    mut provider: Box<dyn MeetingTranscriptionProvider>,
    session_rate: u32,
    audio: mpsc::UnboundedReceiver<Drained>,
    events: mpsc::UnboundedReceiver<TranscriptEvent>,
    shell: Arc<dyn MeetingShell>,
    cancellation: oneshot::Receiver<()>,
) -> PumpResult {
    let result = until_cancelled(
        pump_audio(
            provider.as_mut(),
            session_rate,
            audio,
            events,
            shell.as_ref(),
        ),
        cancellation,
    )
    .await;
    let result = result.unwrap_or_else(|| {
        Err(MeetingError::Disconnected {
            provider: "meeting".to_owned(),
            detail: "cancelled by the user".to_owned(),
        })
    });
    match result {
        Ok(transcript) => Ok(transcript),
        Err(error) => {
            let retained = provider.take_retained();
            cancel_provider(provider.as_mut()).await;
            Err(Box::new(PumpFailure { error, retained }))
        }
    }
}

/// Feed the provider what the recorder forwards, emitting transcript as it comes.
async fn pump_audio(
    provider: &mut dyn MeetingTranscriptionProvider,
    session_rate: u32,
    mut audio: mpsc::UnboundedReceiver<Drained>,
    mut events: mpsc::UnboundedReceiver<TranscriptEvent>,
    shell: &dyn MeetingShell,
) -> Result<MeetingTranscript, MeetingError> {
    // Where each source's audio sits in the session. An idle output device
    // delivers nothing at all (KNEG-38), so a client that times its transcript
    // by the audio it was handed is told when a source starts again after a
    // quiet stretch, by the rule the recording on disk uses (KNEG-591).
    let mut clock = LiveClock::default();
    while let Some(drained) = audio.recv().await {
        let (mic_moved, system_moved) = clock.tick(drained.mic.len(), drained.system.len());
        for (samples, source, moved) in [
            (drained.mic, AudioSource::Mic, mic_moved),
            (drained.system, AudioSource::System, system_moved),
        ] {
            if samples.is_empty() {
                continue;
            }
            if let Some(start) = moved {
                #[allow(clippy::cast_precision_loss)]
                let at_seconds = start as f64 / f64::from(drained.sample_rate);
                provider.source_resumes(source, at_seconds).await?;
            }
            // The last conversion, and the only place that knows both rates.
            // Sending 16 kHz audio to a provider expecting 24 would transcribe a
            // stream of chipmunks rather than fail, which is the worst kind of
            // wrong.
            let at_rate = wav::resample(&samples, drained.sample_rate, session_rate);
            let chunk = AudioChunk {
                pcm: pcm_bytes(&at_rate, session_rate),
                source,
            };
            provider.send_audio(chunk).await?;
        }

        // Drained after sending, so a window transcribed during this call is
        // reported in this call rather than one tick later.
        while let Ok(event) = events.try_recv() {
            shell.transcript(&event);
        }
    }

    let transcript = provider.finish().await?;
    while let Ok(event) = events.try_recv() {
        shell.transcript(&event);
    }

    Ok(transcript)
}

/* ------------------------------------------------------------------ commands */

/// Every meeting provider, with whether it can be used.
///
/// Credential-aware: a provider whose client exists but whose key is not stored
/// comes back as `NeedsCredential` rather than `Available`, so the screen offers
/// exactly what [`MeetingRuntime::start`] would accept. `contains` is asked, not
/// `get` -- knowing whether a key is there does not require reading it.
#[tauri::command]
pub async fn meeting_providers(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<Vec<kw_meeting_core::MeetingProviderSummary>, String> {
    let credentials = Arc::clone(&runtime.credentials);
    Ok(kw_meeting_core::listing_with_credentials(&|slot| {
        kw_security::KeyRef::new(slot).is_some_and(|key| credentials.contains(&key))
    }))
}

#[tauri::command]
pub async fn meeting_status(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<MeetingStatus, String> {
    Ok(runtime.status().await)
}

#[tauri::command]
pub async fn meeting_recoverable_recordings(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<Vec<recovery::RecoverableRecording>, String> {
    runtime.recoverable_recordings().await
}

#[tauri::command]
pub async fn meeting_recover_recording(
    runtime: State<'_, Arc<MeetingRuntime>>,
    storage_key: String,
) -> Result<MeetingOutcome, String> {
    runtime.recover_recording(&storage_key).await
}

/// Confirm deletion of a single recoverable recording or the entire current list.
/// Older desktop callers can still supply one bare `storage_key`.
#[tauri::command]
pub async fn meeting_delete_recording(
    window: tauri::WebviewWindow,
    runtime: State<'_, Arc<MeetingRuntime>>,
    storage_key: Option<String>,
    storage_keys: Option<Vec<String>>,
) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};
    static CONFIRMATION: Mutex<()> = Mutex::const_new(());
    let _pending = CONFIRMATION
        .try_lock()
        .map_err(|_| "A recording deletion confirmation is already open.")?;
    let keys = match (storage_key, storage_keys) {
        (Some(key), None) => vec![key],
        (None, Some(keys)) => keys,
        _ => return Err("Choose a recording to delete.".into()),
    };
    recovery::delete_confirmed(
        &runtime.lifecycle,
        &runtime.db,
        &crate::recordings::recording_dir(),
        &keys,
        |question| async move {
            let (send, received) = oneshot::channel();
            window
                .dialog()
                .message(question)
                .parent(&window)
                .title("Delete recoverable recordings")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Delete".into(),
                    "Cancel".into(),
                ))
                .show(move |approved| {
                    let _ = send.send(approved);
                });
            received.await.unwrap_or(false)
        },
    )
    .await
}

/// Start recording a meeting, saved under `title` in `folder_id` (KNEG-365).
/// Both are optional: absent a typed title, a locally linked event can name
/// the meeting. The offer and local API share the same automatic resolution.
/// Whether its recording is deleted once saved is not the caller's to say:
/// `start` reads it from the setting (KNEG-409).
#[tauri::command]
pub async fn meeting_start(
    runtime: State<'_, Arc<MeetingRuntime>>,
    provider: String,
    system_audio: bool,
    title: Option<String>,
    folder_id: Option<i64>,
    calendar: Option<CalendarLinkChoice>,
) -> Result<Sources, String> {
    runtime
        .start(
            &provider,
            system_audio,
            MeetingPlan {
                title,
                folder_id,
                ..MeetingPlan::default()
            },
            calendar.unwrap_or_default(),
        )
        .await
}

/// Both meeting windows use the same command and re-read status on the emitted
/// event. Only a successfully written sidecar can become the visible live plan.
#[tauri::command]
pub async fn meeting_set_calendar(
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: String,
    choice: CalendarSetChoice,
) -> Result<(), String> {
    runtime.set_calendar(&session_id, choice).await
}

/// Auxiliary content may request confirmation for a real, still-pending offer.
/// It cannot choose a different provider or authorize capture on the user's behalf.
#[tauri::command]
pub async fn meeting_accept_offer(
    app: AppHandle,
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};
    static CONFIRMATION: Mutex<()> = Mutex::const_new(());
    let _pending = CONFIRMATION
        .try_lock()
        .map_err(|_| "A recording confirmation is already open.")?;
    let generation = {
        let watch = runtime.watch.lock().await;
        watch
            .watcher
            .offer_generation()
            .ok_or("There is no current meeting offer.")?
    };
    let provider = kw_storage::settings::get::<String>(runtime.db.pool(), PROVIDER_KEY)
        .await
        .map_err(|e| format!("Could not read the meeting provider: {e}"))?
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| "local".into());
    let (send, received) = oneshot::channel();
    app.dialog()
        .message(format!(
            "Record microphone and available system audio using {provider}?"
        ))
        .title("Start meeting recording")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Record".into(),
            "Cancel".into(),
        ))
        .show(move |answer| {
            let _ = send.send(answer);
        });
    if received.await.unwrap_or(false) {
        runtime
            .start_authorized(
                &provider,
                true,
                MeetingPlan::default(),
                CalendarLinkChoice::default(),
                Some(generation),
                None,
            )
            .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn meeting_stop(
    window: tauri::WebviewWindow,
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: Option<String>,
    last_edit: Option<(u64, String)>,
) -> Result<MeetingOutcome, String> {
    let edit = last_edit.filter(|_| window.label() == crate::meeting_window::LABEL);
    runtime.inner().stop_session(session_id, edit).await
}

/// Whether there are meeting notes to open: only while a meeting is being
/// recorded, when the meeting window is the recording indicator and holds the
/// notes editor. Not while it finishes, when the notes have been handed to the
/// note being made.
const fn notes_can_open(state: MeetingState) -> bool {
    matches!(
        state,
        MeetingState::Recording | MeetingState::RecordingWithoutTranscript | MeetingState::Stalled
    )
}

/// Take notes, from the main window (KNEG-369): bring the meeting window
/// forward on its notes.
///
/// Notes stay typed in one place, the meeting window, so no second editor
/// races the first over one draft. Of the two designs KNEG-369 named, this is
/// the smaller, chosen on 2026-12-05 when the owner asked for it to be built.
#[tauri::command]
pub async fn meeting_notes_focus(
    app: AppHandle,
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<(), String> {
    if !notes_can_open(runtime.state().await) {
        return Err("No meeting is being recorded, so there are no meeting notes to open.".into());
    }
    crate::meeting_window::focus_notes(&app)
}

#[tauri::command]
pub async fn meeting_cancel(
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: String,
) -> Result<(), String> {
    runtime.inner().cancel_session(Some(session_id)).await
}

#[cfg(test)]
mod notes_focus_tests {
    use super::*;

    #[test]
    fn notes_open_only_while_a_meeting_is_recorded() {
        assert!(notes_can_open(MeetingState::Recording));
        assert!(notes_can_open(MeetingState::RecordingWithoutTranscript));
        assert!(notes_can_open(MeetingState::Stalled));
        assert!(!notes_can_open(MeetingState::Idle));
        assert!(!notes_can_open(MeetingState::Finishing));
    }
}

/// Turn away an offer to record, without recording.
#[tauri::command]
pub async fn meeting_dismiss(runtime: State<'_, Arc<MeetingRuntime>>) -> Result<(), String> {
    runtime.dismiss().await;
    Ok(())
}

/// Whether a detected meeting offers to record.
#[tauri::command]
pub async fn meeting_set_prompt(
    state: State<'_, crate::state::AppState>,
    enabled: bool,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), PROMPT_KEY, &enabled)
        .await
        .map_err(|e| format!("could not save the setting: {e}"))
}

/// The user's own process names, for `meeting-detect:generic`.
#[tauri::command]
pub async fn meeting_detect_lists(
    state: State<'_, crate::state::AppState>,
) -> Result<Lists, String> {
    kw_storage::settings::get_or(state.db().pool(), LISTS_KEY, Lists::default())
        .await
        .map_err(|e| format!("could not read the detection lists: {e}"))
}

#[tauri::command]
pub async fn meeting_set_detect_lists(
    state: State<'_, crate::state::AppState>,
    lists: Lists,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), LISTS_KEY, &lists)
        .await
        .map_err(|e| format!("could not save the detection lists: {e}"))
}

/// The language to give the provider, or the empty string for automatic
/// detection where the provider supports it.
#[tauri::command]
pub async fn meeting_language(state: State<'_, crate::state::AppState>) -> Result<String, String> {
    kw_storage::settings::get_or(state.db().pool(), LANGUAGE_KEY, String::new())
        .await
        .map_err(|e| format!("could not read the language setting: {e}"))
}

#[tauri::command]
pub async fn meeting_set_language(
    state: State<'_, crate::state::AppState>,
    language: String,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), LANGUAGE_KEY, &language)
        .await
        .map_err(|e| format!("could not save the language setting: {e}"))
}

/// The provider last chosen on Settings > Meetings, or `None` before anybody
/// has.
///
/// The dashboard seeds its selection from this key. An accepted detection
/// offer reads the same saved choice inside the native recording command.
#[tauri::command]
pub async fn meeting_provider(
    state: State<'_, crate::state::AppState>,
) -> Result<Option<String>, String> {
    let saved: Option<String> = kw_storage::settings::get(state.db().pool(), PROVIDER_KEY)
        .await
        .map_err(|e| format!("could not read the provider setting: {e}"))?;
    Ok(saved.filter(|id| !id.trim().is_empty()))
}

/// Remember `provider` as the chosen one.
///
/// Refuses an id this build has no client for, with the same sentence `start`
/// would give, so the setting can never hold a provider that cannot be
/// started. A provider that is unusable right now (no model server running,
/// no key stored) is still accepted: that is a state of the machine, not of
/// the choice, and the screen says so instead of forgetting it.
#[tauri::command]
pub async fn meeting_set_provider(
    state: State<'_, crate::state::AppState>,
    provider: String,
) -> Result<(), String> {
    config::resolve_client(&provider)?;
    kw_storage::settings::set(state.db().pool(), PROVIDER_KEY, &provider)
        .await
        .map_err(|e| format!("could not save the provider setting: {e}"))
}

/// The Whisper model chosen for meetings on the `local` provider, or `None` for
/// Automatic.
#[tauri::command]
pub async fn meeting_local_model(
    state: State<'_, crate::state::AppState>,
) -> Result<Option<String>, String> {
    let saved: Option<String> = kw_storage::settings::get(state.db().pool(), MEETING_MODEL_KEY)
        .await
        .map_err(|e| format!("could not read the meeting model setting: {e}"))?;
    Ok(saved.filter(|id| !id.trim().is_empty()))
}

/// Remember `model` for meetings on the `local` provider, or Automatic for
/// `None`. Takes effect at the next Start.
///
/// Refuses a model this build doesn't know, so the setting can't hold one that
/// could never start. One that isn't installed is accepted, as an unusable
/// provider is: that's a state of the machine, and the Meetings page says so
/// before Start.
#[tauri::command]
pub async fn meeting_set_local_model(
    state: State<'_, crate::state::AppState>,
    model: Option<String>,
) -> Result<(), String> {
    let model = model.unwrap_or_default();
    if !model.is_empty() {
        let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;
        if !registry.local_asr.whisper.iter().any(|m| m.id == model) {
            return Err(format!("{model:?} is not a model this build knows about"));
        }
    }
    kw_storage::settings::set(state.db().pool(), MEETING_MODEL_KEY, &model)
        .await
        .map_err(|e| format!("could not save the meeting model setting: {e}"))
}

/// Whether each meeting's recording is deleted once its transcript is saved
/// (KNEG-409). Off until somebody turns it on.
#[tauri::command]
pub async fn meeting_delete_recordings(
    state: State<'_, crate::state::AppState>,
) -> Result<bool, String> {
    delete_recordings(state.db()).await
}

/// Delete each meeting's recording once its transcript is saved, or stop. A
/// meeting already recording keeps the choice it started with.
#[tauri::command]
pub async fn meeting_set_delete_recordings(
    state: State<'_, crate::state::AppState>,
    enabled: bool,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), DELETE_RECORDINGS_KEY, &enabled)
        .await
        .map_err(|e| format!("could not save the recordings setting: {e}"))
}

/// Terms to bias recognition towards. How many a provider actually uses
/// depends on its cap -- see [`meeting_review_config`].
#[tauri::command]
pub async fn meeting_keyterms(
    state: State<'_, crate::state::AppState>,
) -> Result<Vec<String>, String> {
    kw_storage::dictionary::words(state.db().pool())
        .await
        .map_err(|e| format!("could not read the keyterms: {e}"))
}

#[tauri::command]
pub async fn meeting_set_keyterms(
    state: State<'_, crate::state::AppState>,
    keyterms: Vec<String>,
) -> Result<(), String> {
    kw_storage::dictionary::replace(state.db().pool(), &keyterms)
        .await
        .map_err(|e| format!("could not save the keyterms: {e}"))
}

/// Preview what `provider` will actually do with `language` and `keyterms`,
/// without saving anything or starting a meeting.
///
/// Takes the draft values directly rather than reading the settings, so the
/// screen can show a warning as someone edits a field, before they save it.
/// [`kw_meeting_core::validate`] does the arithmetic; this only carries its
/// answer across the wire.
#[tauri::command]
pub async fn meeting_review_config(
    provider: String,
    language: String,
    keyterms: Vec<String>,
) -> Result<kw_meeting_core::ConfigReview, String> {
    let config = draft_config(&provider, &language, &keyterms)?;
    kw_meeting_core::validate(&config).map_err(|e| e.to_string())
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

    /* ------------------------------------------------- the live local view */

    #[test]
    fn the_live_local_view_searches_each_window_for_speech_when_it_can() {
        // KNEG-410. Without it, every silent window of a meeting is a whisper
        // request for nothing.
        let policy = NetworkPolicy::new().unwrap();
        let (events, _receiver) = mpsc::unbounded_channel();
        let server =
            || kw_transcription_core::local::WhisperServer::new(policy.clone(), 8178, None);
        let finder: Arc<dyn kw_transcription_core::speech::FindSpeech> =
            Arc::new(kw_transcription_core::speech::SpeechFinder::new(
                "vad.exe".into(),
                "silero.bin".into(),
                kw_audio_core::vad::VadConfig::default(),
                "scratch".into(),
            ));
        assert!(
            local_window_provider(server(), events.clone(), Some(finder)).searches_for_speech()
        );
        // Without the tools, every window is sent, as before.
        assert!(!local_window_provider(server(), events, None).searches_for_speech());
    }

    /* ----------------------------------------------- session interleavings */

    #[test]
    fn notification_window_has_something_to_say_except_when_idle_without_an_offer() {
        let cases = [
            (SessionPhase::Idle, false, false),
            (SessionPhase::Idle, true, true),
            (SessionPhase::Starting, false, true),
            (SessionPhase::Starting, true, true),
            (SessionPhase::Recording, false, true),
            (SessionPhase::Recording, true, true),
            (SessionPhase::Finishing, false, true),
            (SessionPhase::Finishing, true, true),
        ];

        for (phase, offer_outstanding, expected) in cases {
            assert_eq!(
                window_has_something_to_say(phase, offer_outstanding),
                expected
            );
        }

        // Idle with no offer is the sole state in which the window is empty.
        assert!(!window_has_something_to_say(SessionPhase::Idle, false));
        assert!(window_has_something_to_say(SessionPhase::Idle, true));
        for phase in [
            SessionPhase::Starting,
            SessionPhase::Recording,
            SessionPhase::Finishing,
        ] {
            assert!(window_has_something_to_say(phase, false));
            assert!(window_has_something_to_say(phase, true));
        }
    }

    #[test]
    fn finishing_blocks_both_a_new_start_and_detection_polling() {
        let mut lifecycle = SessionLifecycle::default();
        let generation = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(generation));
        assert_eq!(lifecycle.begin_finish().unwrap(), generation);

        assert!(!lifecycle.may_poll());
        assert_eq!(
            lifecycle.begin_start(),
            Err("a meeting is already starting, recording, or finishing")
        );
        assert_eq!(lifecycle.phase, SessionPhase::Finishing);
    }

    #[test]
    fn recovery_reserves_the_meeting_slot_until_it_finishes() {
        let mut lifecycle = SessionLifecycle::default();
        let recovery = lifecycle.begin_recovery().unwrap();
        assert!(!lifecycle.may_poll());
        assert!(lifecycle.begin_start().is_err());
        assert!(lifecycle.begin_recovery().is_err());
        assert!(lifecycle.finished(recovery));
        assert!(lifecycle.may_poll());
        assert!(lifecycle.begin_start().is_ok());
    }

    #[test]
    fn an_old_completion_cannot_idle_or_hide_a_newer_session() {
        let mut lifecycle = SessionLifecycle::default();
        let first = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(first));
        assert_eq!(lifecycle.begin_finish().unwrap(), first);
        assert!(lifecycle.finished(first));

        let second = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(second));
        assert!(!lifecycle.finished(first));
        assert_eq!(lifecycle.phase, SessionPhase::Recording);
        assert!(!lifecycle.may_poll());
    }

    #[test]
    fn a_failed_start_releases_only_its_own_reservation() {
        let mut lifecycle = SessionLifecycle::default();
        let first = lifecycle.begin_start().unwrap();
        assert!(lifecycle.start_failed(first));
        assert_eq!(lifecycle.phase, SessionPhase::Idle);
        assert!(lifecycle.may_poll());

        let second = lifecycle.begin_start().unwrap();
        assert!(!lifecycle.start_failed(first));
        assert_eq!(lifecycle.phase, SessionPhase::Starting);
        assert!(lifecycle.start_failed(second));
    }

    #[test]
    fn a_survey_taken_while_a_session_came_and_went_is_not_used() {
        // KNEG-613: the poll surveys outside the lock, so a Start can begin and
        // end while it runs. The phase alone is Idle again afterwards; the
        // ticket taken before the survey is what tells the reading is stale.
        let mut lifecycle = SessionLifecycle::default();
        let unchanged = lifecycle.poll_ticket().unwrap();
        assert!(lifecycle.still_may_poll(unchanged));

        let failed = lifecycle.poll_ticket().unwrap();
        let start = lifecycle.begin_start().unwrap();
        assert!(lifecycle.start_failed(start));
        assert!(lifecycle.may_poll());
        assert!(!lifecycle.still_may_poll(failed));

        let stopped = lifecycle.poll_ticket().unwrap();
        let start = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(start));
        assert_eq!(lifecycle.begin_finish().unwrap(), start);
        assert!(lifecycle.finished(start));
        assert!(!lifecycle.still_may_poll(stopped));

        let recovered = lifecycle.poll_ticket().unwrap();
        let recovery = lifecycle.begin_recovery().unwrap();
        assert!(lifecycle.finished(recovery));
        assert!(!lifecycle.still_may_poll(recovered));

        let recording = lifecycle.begin_start().unwrap();
        assert!(lifecycle.started(recording));
        assert_eq!(lifecycle.poll_ticket(), None);
    }

    /* --------------------------------------- the transcript ending mid-meeting */

    /// The four strings the frontend compares against, asserted here because a
    /// renamed variant is a silent no-match over there rather than a type error.
    #[test]
    fn the_states_serialise_as_the_frontend_reads_them() {
        assert_eq!(
            serde_json::to_value(MeetingState::RecordingWithoutTranscript).unwrap(),
            "recording-without-transcript"
        );
        assert_eq!(
            serde_json::to_value(MeetingState::Finishing).unwrap(),
            "finishing"
        );
        let outcome = MeetingOutcome::Saved {
            note_id: 7,
            duration_seconds: 61.0,
            recording_path: "C:/x.wav".to_owned(),
            recording_attached: false,
            gaps: 2,
            reconnects: 1,
            transcript_is_partials: true,
            folder_missing: true,
            recording_removal: Some(RecordingRemoval::DeleteFailed),
            recording_removal_error: Some("could not delete C:/x.wav".to_owned()),
            speaker_labels_pending: true,
            unwritten_seconds: 2.5,
        };
        let json = serde_json::to_value(&outcome).unwrap();
        assert_eq!(json["speakerLabelsPending"], true);
        assert_eq!(json["unwrittenSeconds"], 2.5);
        assert_eq!(json["outcome"], "saved");
        assert_eq!(json["noteId"], 7);
        assert_eq!(json["recordingAttached"], false);
        assert_eq!(json["gaps"], 2);
        assert_eq!(json["reconnects"], 1);
        assert_eq!(json["transcriptIsPartials"], true);
        assert_eq!(json["folderMissing"], true);
        assert_eq!(json["recordingRemoval"], "delete-failed");
        assert_eq!(json["recordingRemovalError"], "could not delete C:/x.wav");
        for (removal, wire) in [
            (RecordingRemoval::Deleted, "deleted"),
            (RecordingRemoval::KeptIncomplete, "kept-incomplete"),
            (RecordingRemoval::DeleteFailed, "delete-failed"),
        ] {
            assert_eq!(serde_json::to_value(removal).unwrap(), wire);
        }
        assert_eq!(
            serde_json::to_value(MeetingPlan {
                title: Some("Board review".into()),
                folder_id: Some(3),
                delete_recording: true,
                live_provider_id: Some("openai-realtime".into()),
                calendar: None,
            })
            .unwrap(),
            serde_json::json!({"title": "Board review", "folderId": 3, "deleteRecording": true, "liveProviderId": "openai-realtime", "calendar": null})
        );
        let cancelled =
            serde_json::to_value(MeetingOutcome::Cancelled { note_id: Some(9) }).unwrap();
        assert_eq!(
            cancelled,
            serde_json::json!({"outcome": "cancelled", "noteId": 9})
        );
        let cancelled_without_note =
            serde_json::to_value(MeetingOutcome::Cancelled { note_id: None }).unwrap();
        assert_eq!(
            cancelled_without_note,
            serde_json::json!({"outcome": "cancelled", "noteId": null})
        );

        let quiet = MeetingOutcome::NothingTranscribed {
            recording_path: "C:/quiet.wav".to_owned(),
            mic: Delivered::Silence,
            system: Delivered::Nothing,
            reconnects: 2,
        };
        let json = serde_json::to_value(&quiet).unwrap();
        assert_eq!(json["outcome"], "nothing-transcribed");
        assert_eq!(json["reconnects"], 2);
    }

    #[test]
    fn typed_notes_become_the_body_even_without_a_transcript() {
        let note =
            compose_note("Meeting".into(), "typed\n", &[], "No transcript", 1.0, None).unwrap();
        assert_eq!(note.content, "typed");
        assert!(note.transcript.is_none());
    }

    #[test]
    fn an_empty_meeting_produces_no_note() {
        assert!(compose_note("Meeting".into(), "  ", &[], "", 0.0, None).is_none());
    }

    #[test]
    fn a_transcript_only_meeting_keeps_an_empty_body_and_a_transcript() {
        let segments = [segment("hello", 0.0, None)];
        let note = compose_note("Meeting".into(), "", &segments, "", 1.0, None).unwrap();
        assert_eq!(note.content, "");
        assert!(note.transcript.is_some());
    }

    /// What the note says of a transcript made on this computer.
    const ON_THIS_COMPUTER: &str =
        r#"{"provider":"local","name":"this computer","onThisComputer":true}"#;

    #[test]
    fn a_transcript_says_where_it_was_made_and_typed_notes_alone_do_not() {
        // KNEG-368. Where it was made belongs to the transcript: a note of
        // typed notes alone has none, so it says nothing.
        let by = crate::transcribed_by::route("local").unwrap();
        let segments = [segment("hello", 0.0, None)];
        let note = compose_note("Meeting".into(), "", &segments, "", 1.0, Some(&by)).unwrap();
        assert_eq!(note.transcribed_by.as_deref(), Some(ON_THIS_COMPUTER));
        let typed = compose_note("Meeting".into(), "typed", &[], "", 1.0, Some(&by)).unwrap();
        assert_eq!(typed.transcribed_by, None);
    }

    /* ------------------------------------------- the name and folder (KNEG-365) */

    fn at(hour: u32, minute: u32) -> chrono::DateTime<chrono::Local> {
        use chrono::TimeZone as _;
        chrono::Local
            .with_ymd_and_hms(2026, 10, 8, hour, minute, 0)
            .single()
            .unwrap()
    }

    #[test]
    fn a_named_meeting_is_saved_under_its_name_tidied() {
        let started = at(9, 30);
        assert_eq!(note_title(Some("Board review"), started), "Board review");
        assert_eq!(
            note_title(Some("  Board review \n"), started),
            "Board review"
        );
        // A name pasted with line breaks is one line, as a title is.
        assert_eq!(
            note_title(Some("Board review\r\n  Q4 \n\nbudget"), started),
            "Board review Q4 budget"
        );
        // Capped at 200 characters, counted as characters, not bytes.
        let long = "é".repeat(250);
        assert_eq!(note_title(Some(&long), started), "é".repeat(200));
        let padded = format!("{} tail", "a".repeat(199));
        assert_eq!(note_title(Some(&padded), started), "a".repeat(199));
    }

    #[test]
    fn an_unnamed_meeting_is_named_for_when_it_started() {
        // When it started, not when it was saved: a meeting stopped after
        // midnight is still the one that began the evening before.
        let started = at(23, 5);
        assert_eq!(note_title(None, started), "Meeting — 2026-10-08 23:05");
        assert_eq!(
            note_title(Some("   "), started),
            "Meeting — 2026-10-08 23:05"
        );
        assert_eq!(
            note_title(Some("\r\n"), started),
            "Meeting — 2026-10-08 23:05"
        );
    }

    #[test]
    fn a_discarded_meetings_notes_keep_its_name_or_say_they_are_notes() {
        let started = at(9, 30);
        assert_eq!(notes_only_title(Some(" Standup "), started), "Standup");
        assert_eq!(
            notes_only_title(None, started),
            "Meeting notes — 2026-10-08 09:30"
        );
    }

    #[test]
    fn a_recordings_start_is_read_from_its_name_in_utc() {
        use chrono::TimeZone as _;
        let expected = chrono::Utc
            .with_ymd_and_hms(2026, 10, 8, 7, 30, 0)
            .single()
            .unwrap()
            .with_timezone(&chrono::Local);
        assert_eq!(
            recording_started_at("20261008-073000-3f2a9c1e.wav"),
            Some(expected)
        );
        // Names from before the UUID was added.
        assert_eq!(recording_started_at("20261008-073000.wav"), Some(expected));
        assert_eq!(recording_started_at("orphan.wav"), None);
        assert_eq!(recording_started_at("20261340-073000-x.wav"), None);
        assert_eq!(recording_started_at("2026"), None);
    }

    #[test]
    fn a_recordings_name_and_its_start_are_one_instant() {
        // One second before a minute turns: taken twice, the file name and
        // the start could fall either side of it, and a Stop note and a
        // recovered note would be named a minute apart.
        use chrono::TimeZone as _;
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 10, 8, 7, 59, 59)
            .single()
            .unwrap()
            + chrono::Duration::milliseconds(999);
        let dir = std::path::Path::new("meetings");
        let (path, started_at) = recording_start(dir, now, uuid::Uuid::nil());
        assert_eq!(
            path,
            dir.join("20261008-075959-00000000-0000-0000-0000-000000000000.wav")
        );
        assert_eq!(started_at, now.with_timezone(&chrono::Local));
        let key = path.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            recording_started_at(key).map(|recovered| note_title(None, recovered)),
            Some(note_title(None, started_at))
        );
    }

    fn typed(content: &str) -> kw_notes_core::notes::NewNote {
        kw_notes_core::notes::NewNote {
            title: "Board review".into(),
            content: content.into(),
            note_type: Some("meeting".into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_meeting_is_saved_into_the_folder_it_chose() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Board")
            .await
            .unwrap();
        let chosen = MeetingPlan {
            title: None,
            folder_id: Some(folder),
            ..MeetingPlan::default()
        };
        let (id, missing) = create_meeting_note(&db, typed("a"), &chosen, None)
            .await
            .unwrap();
        assert!(!missing);
        let note = kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.folder_id, Some(folder));

        let (id, missing) = create_meeting_note(&db, typed("b"), &MeetingPlan::default(), None)
            .await
            .unwrap();
        assert!(!missing, "no folder chosen is not a folder missing");
        let note = kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.folder_id, None);
    }

    #[tokio::test]
    async fn a_meeting_whose_folder_was_deleted_is_saved_with_no_folder_and_says_so() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Temporary")
            .await
            .unwrap();
        assert!(kw_notes_core::notes::delete_folder(db.pool(), folder)
            .await
            .unwrap());
        let chosen = MeetingPlan {
            title: None,
            folder_id: Some(folder),
            ..MeetingPlan::default()
        };
        let (id, missing) = create_meeting_note(&db, typed("kept"), &chosen, None)
            .await
            .unwrap();
        assert!(missing);
        let note = kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.folder_id, None);
        assert_eq!(note.content, "kept");
    }

    #[tokio::test]
    async fn a_folder_deleted_between_the_lookup_and_the_save_still_saves_the_note() {
        // The race the lookup cannot close: the folder goes after it was
        // found and before the note is written, and the foreign key refuses
        // the insert. A trigger deletes it at exactly that moment.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Racing")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TRIGGER folder_goes BEFORE INSERT ON notes WHEN NEW.folder_id IS NOT NULL \
             BEGIN DELETE FROM folders WHERE id = NEW.folder_id; END",
        )
        .execute(db.pool())
        .await
        .unwrap();
        let chosen = MeetingPlan {
            title: None,
            folder_id: Some(folder),
            ..MeetingPlan::default()
        };
        let (id, missing) = create_meeting_note(&db, typed("kept"), &chosen, None)
            .await
            .unwrap();
        assert!(missing);
        let note = kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.folder_id, None);
        assert_eq!(
            kw_notes_core::notes::list(db.pool(), None, None, 10)
                .await
                .unwrap()
                .len(),
            1,
            "the refused insert left no note behind"
        );
    }

    /// A recording in `dir` named as `start_live` names one, with typed notes
    /// beside it.
    fn interrupted(dir: &std::path::Path) -> (std::path::PathBuf, &'static str) {
        let key = "20261008-073000-3f2a9c1e.wav";
        let wav = dir.join(key);
        std::fs::write(&wav, b"audio").unwrap();
        std::fs::write(draft::sidecar_path(&wav), b"typed").unwrap();
        (wav, key)
    }

    #[tokio::test]
    async fn a_recovered_meeting_takes_its_name_and_folder_from_the_plan_beside_it() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Board")
            .await
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        draft::write_plan(
            &wav,
            &MeetingPlan {
                title: Some("Board review".into()),
                folder_id: Some(folder),
                ..MeetingPlan::default()
            },
        )
        .unwrap();

        let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            folder_missing,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert!(!folder_missing);
        let note = kw_notes_core::notes::get(db.pool(), note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.title, "Board review");
        assert_eq!(note.folder_id, Some(folder));
        assert_eq!(note.content, "typed");
        let attached = kw_notes_core::recordings::get(db.pool(), note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attached.storage_key, key);
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(!draft::plan_path(&wav).exists());
        assert!(wav.exists());
    }

    #[tokio::test]
    async fn a_recovered_meeting_with_no_plan_is_named_for_when_it_started() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());

        let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            folder_missing,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert!(!folder_missing);
        let note = kw_notes_core::notes::get(db.pool(), note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            note.title,
            note_title(None, recording_started_at(key).unwrap())
        );
        assert_eq!(note.folder_id, None);
    }

    #[tokio::test]
    async fn a_recovered_meeting_whose_folder_was_deleted_says_so() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Gone")
            .await
            .unwrap();
        assert!(kw_notes_core::notes::delete_folder(db.pool(), folder)
            .await
            .unwrap());
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        draft::write_plan(
            &wav,
            &MeetingPlan {
                title: Some("Board review".into()),
                folder_id: Some(folder),
                ..MeetingPlan::default()
            },
        )
        .unwrap();

        let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            folder_missing,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert!(folder_missing);
        let note = kw_notes_core::notes::get(db.pool(), note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.title, "Board review");
        assert_eq!(note.folder_id, None);
    }

    /* ------------------------------ deleting the recording once saved (KNEG-409) */

    #[tokio::test]
    async fn unreadable_retention_prevents_a_meeting_plan() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        kw_storage::settings::set(db.pool(), DELETE_RECORDINGS_KEY, &"unknown")
            .await
            .unwrap();
        assert!(plan_at_start(
            &db,
            MeetingPlan::default(),
            "fixture",
            CalendarLinkChoice::None
        )
        .await
        .is_err());
        db.pool().close().await;
        assert!(delete_recordings(&db).await.is_err());
    }

    async fn deleting(db: &kw_storage::Db, on: bool) {
        kw_storage::settings::set(db.pool(), DELETE_RECORDINGS_KEY, &on)
            .await
            .unwrap();
    }

    fn told(delete_recording: bool) -> MeetingPlan {
        MeetingPlan {
            title: Some("Board review".into()),
            delete_recording,
            ..MeetingPlan::default()
        }
    }

    fn transcribed() -> kw_notes_core::notes::NewNote {
        kw_notes_core::notes::NewNote {
            transcript: Some(r#"[{"text":"hello","timestamp":0.0}]"#.into()),
            recording_details: Some("Recording sources: microphone.".into()),
            ..typed("typed")
        }
    }

    /// A stopped meeting's recording, named as `start_live` names one, with
    /// the typed notes and the plan beside it.
    fn stopped(dir: &std::path::Path, plan: &MeetingPlan) -> std::path::PathBuf {
        let (wav, _) = interrupted(dir);
        draft::write_plan(&wav, plan).unwrap();
        wav
    }

    async fn note_details(db: &kw_storage::Db, id: i64) -> Option<String> {
        kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap()
            .recording_details
    }

    #[tokio::test]
    async fn the_plan_takes_the_delete_choice_from_the_setting_at_start() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        // Off until somebody turns it on, and a caller cannot ask past it.
        let asked = MeetingPlan {
            title: Some("  Board review \n".into()),
            folder_id: Some(3),
            delete_recording: true,
            live_provider_id: Some("fake-provider".into()),
            calendar: None,
        };
        assert_eq!(
            plan_at_start(&db, asked, "openai-realtime", CalendarLinkChoice::Auto)
                .await
                .unwrap()
                .plan,
            MeetingPlan {
                title: Some("Board review".into()),
                folder_id: Some(3),
                delete_recording: false,
                live_provider_id: Some("openai-realtime".into()),
                calendar: None,
            }
        );

        deleting(&db, true).await;
        let plan = plan_at_start(
            &db,
            MeetingPlan::default(),
            "local-streaming",
            CalendarLinkChoice::Auto,
        )
        .await
        .unwrap()
        .plan;
        assert!(plan.delete_recording);
        // Turned off while the meeting runs: the session's plan and the one
        // beside its recording are what Stop and recovery read, not the
        // setting, so this meeting still deletes and the next one won't.
        deleting(&db, false).await;
        let dir = tempfile::tempdir().unwrap();
        let wav = stopped(dir.path(), &plan);
        assert_eq!(
            draft::read_plan(&wav).map(|p| p.delete_recording),
            Some(true)
        );
        assert!(
            !plan_at_start(
                &db,
                MeetingPlan::default(),
                "local-streaming",
                CalendarLinkChoice::Auto
            )
            .await
            .unwrap()
            .plan
            .delete_recording
        );

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(plan.delete_recording, true, false),
        )
        .await
        .unwrap();
        assert_eq!(saved.recording_removal, Some(RecordingRemoval::Deleted));
        assert!(!wav.exists());
    }

    #[tokio::test]
    async fn a_stopped_meeting_saved_with_its_whole_transcript_deletes_its_recording() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, true, false),
        )
        .await
        .unwrap();

        assert!(saved.recording_attached);
        assert_eq!(saved.recording_removal, Some(RecordingRemoval::Deleted));
        assert_eq!(saved.recording_removal_error, None);
        assert!(!wav.exists());
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(!draft::plan_path(&wav).exists());
        assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            note_details(&db, saved.note_id).await.as_deref(),
            Some("Recording sources: microphone.")
        );
        assert_eq!(
            kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
                .await
                .unwrap()
                .unwrap()
                .status,
            "deleted"
        );
        // Nothing is left to offer under Interrupted.
        assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_stopped_meeting_whose_transcript_may_be_incomplete_keeps_its_recording() {
        for (transcribed_whole, from_partials) in [(true, true), (false, false)] {
            let db = kw_storage::Db::open_in_memory().await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let plan = told(true);
            let wav = stopped(dir.path(), &plan);
            let note = if transcribed_whole {
                transcribed()
            } else {
                typed("only typed")
            };

            let saved = save_stopped(
                &db,
                note,
                &plan,
                &wav,
                12.0,
                removal::recording_removal(true, transcribed_whole, from_partials),
            )
            .await
            .unwrap();

            assert_eq!(
                saved.recording_removal,
                Some(if transcribed_whole {
                    RecordingRemoval::KeptIncomplete
                } else {
                    RecordingRemoval::KeptUntranscribed
                })
            );
            assert!(wav.exists());
            let attached = kw_notes_core::recordings::get(db.pool(), saved.note_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(attached.storage_key, "20261008-073000-3f2a9c1e.wav");
            assert!(!draft::plan_path(&wav).exists());
            assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_stopped_meeting_not_asked_to_delete_keeps_its_recording() {
        // The setting is on now, but the meeting was started with it off.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        deleting(&db, true).await;
        let dir = tempfile::tempdir().unwrap();
        let plan = told(false);
        let wav = stopped(dir.path(), &plan);

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(plan.delete_recording, true, false),
        )
        .await
        .unwrap();

        assert_eq!(saved.recording_removal, None);
        assert!(wav.exists());
        assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            note_details(&db, saved.note_id).await.as_deref(),
            Some("Recording sources: microphone.")
        );
    }

    async fn speaker_job(db: &kw_storage::Db, note_id: i64) -> Option<String> {
        kw_notes_core::speaker_labels::state(db.pool(), note_id)
            .await
            .unwrap()
            .map(|state| state.status)
    }

    async fn summaries_on(db: &kw_storage::Db) {
        kw_storage::settings::set(
            db.pool(),
            crate::summaries::SUMMARY_SETTINGS_KEY,
            &kw_notes_core::summary::SummarySettings {
                enabled: true,
                provider: "local".into(),
                model: "fixture".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }

    async fn summary_jobs(db: &kw_storage::Db) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM note_summary_jobs")
            .fetch_one(db.pool())
            .await
            .unwrap()
    }

    fn running_transcript() -> MeetingTranscript {
        MeetingTranscript {
            events: vec![
                TranscriptEvent {
                    text: " live words ".into(),
                    timestamp: 3.0,
                    source: AudioSource::System,
                    speaker: Some("speaker-1".into()),
                    is_final: false,
                },
                TranscriptEvent {
                    text: "  ".into(),
                    timestamp: 4.0,
                    source: AudioSource::Mic,
                    speaker: None,
                    is_final: false,
                },
            ],
            ..Default::default()
        }
    }

    async fn provisional_fixture(
        db: &Db,
        directory: &std::path::Path,
        typed: &str,
    ) -> (SaveAs, Finished, Provisional) {
        let save = save_as(false, typed);
        let mut finished = finished();
        finished.path = stopped(directory, &save.plan);
        draft::mark_unfinished(&finished.path);
        let provisional = save_provisional(
            db,
            &save,
            &finished,
            &running_transcript(),
            "deepgram-realtime",
        )
        .await
        .unwrap();
        (save, finished, provisional)
    }

    #[tokio::test]
    async fn a_provisional_note_keeps_typed_notes_and_the_live_providers_text_before_the_whole_pass(
    ) {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed notes").await;
        let note = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.content, save.notes);
        assert_eq!(note.title, save.title);
        assert_eq!(note.audio_duration_seconds, Some(12.0));
        let segments: Vec<kw_notes_core::transcript::Segment> =
            serde_json::from_str(note.transcript.as_deref().unwrap()).unwrap();
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].text, "live words");
        assert_eq!(segments[0].timestamp, Some(3.0));
        assert_eq!(segments[0].source.as_deref(), Some("system"));
        assert_eq!(segments[0].speaker.as_deref(), Some("speaker-1"));
        let made_by: kw_notes_core::TranscribedBy =
            serde_json::from_str(note.transcribed_by.as_deref().unwrap()).unwrap();
        assert_eq!(made_by.provider, "deepgram-realtime");
        assert!(!made_by.on_this_computer);
        assert!(note.recording_details.unwrap().starts_with(
            "(Saved when the meeting was stopped, before the whole recording had been transcribed."
        ));
        assert_eq!(summary_jobs(&db).await, 0);
        assert_eq!(speaker_job(&db, provisional.note_id).await, None);
        assert!(
            kw_notes_core::recordings::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
                .is_none()
        );
        let listed = recovery::scan(&db, directory.path()).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].note_id, Some(provisional.note_id));
        assert!(listed[0].unfinished);
        assert_eq!(listed[0].storage_key, provisional.storage_key);
        assert!(draft::sidecar_path(&finished.path).exists());
        assert!(draft::plan_path(&finished.path).exists());
    }

    #[tokio::test]
    async fn completing_a_stopped_note_preserves_edits_and_then_attaches_and_queues_speakers() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed notes").await;
        sqlx::query("UPDATE notes SET content='Edited during the whole pass' WHERE id=?")
            .bind(provisional.note_id)
            .execute(db.pool())
            .await
            .unwrap();
        let saved = chosen(true, false, false);
        let (note, removal) = compose_stopped(
            &save,
            &finished,
            &saved,
            0,
            None,
            transcribed_by("deepgram-realtime", &saved).as_ref(),
        )
        .unwrap();
        let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, true)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.note_id, provisional.note_id);
        assert!(stopped.recording_attached);
        assert!(stopped.speaker_labels_pending);
        let completed = kw_notes_core::notes::get(db.pool(), stopped.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(completed.content, "Edited during the whole pass");
        assert_eq!(completed.transcript, note.transcript);
        assert_eq!(completed.transcribed_by, note.transcribed_by);
        assert!(kw_notes_core::provisional::pending(db.pool())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            speaker_job(&db, stopped.note_id).await.as_deref(),
            Some("queued")
        );
        assert_eq!(summary_jobs(&db).await, 0);
        assert!(recovery::scan(&db, directory.path())
            .await
            .unwrap()
            .is_empty());
        assert!(!draft::sidecar_path(&finished.path).exists());
        assert!(!draft::plan_path(&finished.path).exists());
    }

    /// KNEG-599. Stop completed the note, dropping its claim on the recording,
    /// and attached the recording in a second write. A failed attachment, or
    /// the application ending between the two, left a note and a recording
    /// that nothing linked, and Recover made a second note from it. Both now
    /// happen in one transaction: when the attachment fails, the claim stays
    /// and Recover completes the same note.
    #[tokio::test]
    async fn a_stopped_note_is_completed_and_attached_together_or_not_at_all() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed").await;
        let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
            .execute(db.pool()).await.unwrap();
        let (note, removal) =
            compose_stopped(&save, &finished, &chosen(true, false, false), 0, None, None).unwrap();

        let error = complete_stopped(&db, &provisional, &note, &finished, removal, true)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("injected attachment failure"),
            "{error}"
        );
        assert_eq!(
            kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap(),
            before,
            "the note still holds what was saved at Stop"
        );
        assert_eq!(
            kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
                .await
                .unwrap(),
            Some(provisional.note_id),
            "the claim still points Recover at this note"
        );
        let offered = recovery::scan(&db, directory.path()).await.unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].note_id, Some(provisional.note_id));
        assert!(draft::sidecar_path(&finished.path).exists());
        assert_eq!(summary_jobs(&db).await, 0);
        assert_eq!(speaker_job(&db, provisional.note_id).await, None);
    }

    #[tokio::test]
    async fn completion_summarises_the_whole_transcript_once_when_labels_are_not_wanted() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed").await;
        let saved = chosen(true, false, false);
        let (note, removal) = compose_stopped(&save, &finished, &saved, 0, None, None).unwrap();
        let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.note_id, provisional.note_id);
        assert_eq!(summary_jobs(&db).await, 1);
        let source: String =
            sqlx::query_scalar("SELECT source_transcript FROM note_summary_jobs WHERE note_id=?")
                .bind(stopped.note_id)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(Some(source), note.transcript);
        assert_eq!(speaker_job(&db, stopped.note_id).await, None);
    }

    #[tokio::test]
    async fn a_provisional_note_trashed_during_the_pass_keeps_its_identity() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (save, finished, provisional) =
            provisional_fixture(&db, directory.path(), "typed").await;
        sqlx::query("UPDATE notes SET trashed_at=CURRENT_TIMESTAMP WHERE id=?")
            .bind(provisional.note_id)
            .execute(db.pool())
            .await
            .unwrap();
        let (note, removal) =
            compose_stopped(&save, &finished, &chosen(true, false, false), 0, None, None).unwrap();
        let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.note_id, provisional.note_id);
        assert!(stopped.recording_attached);
        assert!(kw_notes_core::provisional::pending(db.pool())
            .await
            .unwrap()
            .is_empty());
        let claims: i64 = sqlx::query_scalar("SELECT count(*) FROM meeting_provisional_notes")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(claims, 0);
    }

    #[tokio::test]
    async fn an_empty_whole_pass_never_discards_stored_live_speech() {
        for edited in [false, true] {
            let db = Db::open_in_memory().await.unwrap();
            let directory = tempfile::tempdir().unwrap();
            let (_, _, provisional) = provisional_fixture(&db, directory.path(), "").await;
            if edited {
                sqlx::query("UPDATE notes SET content='Added during the pass' WHERE id=?")
                    .bind(provisional.note_id)
                    .execute(db.pool())
                    .await
                    .unwrap();
            }
            assert!(
                !kw_notes_core::provisional::discard(db.pool(), provisional.note_id)
                    .await
                    .unwrap()
            );
            let listed = recovery::scan(&db, directory.path()).await.unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].note_id, Some(provisional.note_id));
            assert!(kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
                .is_some());
        }
    }

    #[tokio::test]
    async fn recovery_completes_the_claimed_note_without_overwriting_its_edited_body() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (_, finished, provisional) =
            provisional_fixture(&db, directory.path(), "original typed notes").await;
        sqlx::query("UPDATE notes SET content='Edited before Recover' WHERE id=?")
            .bind(provisional.note_id)
            .execute(db.pool())
            .await
            .unwrap();
        let details = "Recovered after the application closed while this meeting was being saved. The transcript is from the whole recording, transcribed afterwards.";
        let outcome = save_recovered_labelling(
            &db,
            &finished.path,
            &provisional.storage_key,
            "old sidecar text",
            &[segment("Recovered whole", 0.0, None)],
            details,
            12.0,
            true,
            Some(provisional.note_id),
        )
        .await
        .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            recording_attached,
            folder_missing,
            ..
        } = outcome
        else {
            panic!("expected a saved meeting")
        };
        assert_eq!(note_id, provisional.note_id);
        assert!(recording_attached);
        assert!(!folder_missing);
        let note = kw_notes_core::notes::get(db.pool(), note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.content, "Edited before Recover");
        assert_eq!(note.recording_details.as_deref(), Some(details));
        assert!(note.transcript.unwrap().contains("Recovered whole"));
        assert!(kw_notes_core::recordings::get(db.pool(), note_id)
            .await
            .unwrap()
            .is_some());
        assert!(!draft::sidecar_path(&finished.path).exists());
        assert!(!draft::plan_path(&finished.path).exists());
        assert!(recovery::scan(&db, directory.path())
            .await
            .unwrap()
            .is_empty());
        assert_eq!(speaker_job(&db, note_id).await.as_deref(), Some("queued"));
    }

    #[tokio::test]
    async fn recovery_that_cannot_attach_the_recording_leaves_the_claimed_note_and_sidecars_unchanged(
    ) {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (_, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
        let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap();
        assert!(before.transcript.as_deref().unwrap().contains("live words"));
        assert!(before.recording_details.is_some());
        sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
            .execute(db.pool()).await.unwrap();

        let error = save_recovered_labelling(
            &db,
            &finished.path,
            &provisional.storage_key,
            "typed",
            &[segment("Recovered whole", 0.0, None)],
            "Recovered from the whole recording.",
            12.0,
            false,
            Some(provisional.note_id),
        )
        .await
        .unwrap_err();
        assert!(error.starts_with("Could not save the recovered meeting:"));
        assert!(error.contains("injected attachment failure"));
        assert!(error.ends_with(
            ". Its note is unchanged, and the recording remains available for another attempt."
        ));
        let after = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after, before);
        assert_eq!(
            kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
                .await
                .unwrap(),
            Some(provisional.note_id)
        );
        assert!(finished.path.exists());
        assert!(draft::sidecar_path(&finished.path).exists());
        assert!(draft::plan_path(&finished.path).exists());
    }

    #[tokio::test]
    async fn recovery_with_no_whole_transcript_leaves_the_claimed_note_and_sidecars_unchanged() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (_, finished, provisional) = provisional_fixture(&db, directory.path(), "typed").await;
        let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
            .await
            .unwrap();
        let error = save_recovered_labelling(
            &db,
            &finished.path,
            &provisional.storage_key,
            "typed",
            &[],
            "unused",
            12.0,
            false,
            Some(provisional.note_id),
        )
        .await
        .unwrap_err();
        assert_eq!(error, format!("The whole recording at {} could not be transcribed: no speech was transcribed. Its note is unchanged, and the recording remains available for another attempt.", finished.path.display()));
        let failed = claimed_recovery_failure(
            &finished.path,
            Some(provisional.note_id),
            &[],
            Some("transcriber failed"),
        )
        .unwrap_err();
        assert_eq!(failed, format!("The whole recording at {} could not be transcribed: transcriber failed. Its note is unchanged, and the recording remains available for another attempt.", finished.path.display()));
        assert_eq!(
            before,
            kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
        );
        assert!(draft::sidecar_path(&finished.path).exists());
        assert!(draft::plan_path(&finished.path).exists());
        assert_eq!(
            kw_notes_core::provisional::note_for(db.pool(), &provisional.storage_key)
                .await
                .unwrap(),
            Some(provisional.note_id)
        );
        assert_eq!(summary_jobs(&db).await, 0);
        assert_eq!(speaker_job(&db, provisional.note_id).await, None);
    }

    #[tokio::test]
    async fn typed_only_and_failed_whole_passes_complete_the_same_note() {
        for heard in [false, true] {
            let db = Db::open_in_memory().await.unwrap();
            let directory = tempfile::tempdir().unwrap();
            let (save, finished, provisional) =
                provisional_fixture(&db, directory.path(), "typed").await;
            let saved = chosen(heard, true, false);
            let (note, removal) = compose_stopped(
                &save,
                &finished,
                &saved,
                0,
                None,
                transcribed_by("deepgram-realtime", &saved).as_ref(),
            )
            .unwrap();
            let stopped = complete_stopped(&db, &provisional, &note, &finished, removal, false)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stopped.note_id, provisional.note_id);
            let saved_note = kw_notes_core::notes::get(db.pool(), stopped.note_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(saved_note.content, "typed");
            assert_eq!(saved_note.transcript, note.transcript);
            assert_eq!(saved_note.recording_details, note.recording_details);
            assert_eq!(saved_note.transcribed_by, note.transcribed_by);
        }
    }

    #[tokio::test]
    async fn deleting_a_claimed_recording_keeps_its_note_and_queues_its_summary() {
        for heard in [false, true] {
            let db = Db::open_in_memory().await.unwrap();
            summaries_on(&db).await;
            let directory = tempfile::tempdir().unwrap();
            let save = save_as(false, "typed notes");
            let mut finished = finished();
            finished.path = stopped(directory.path(), &save.plan);
            let transcript = if heard {
                running_transcript()
            } else {
                MeetingTranscript::default()
            };
            let provisional =
                save_provisional(&db, &save, &finished, &transcript, "deepgram-realtime")
                    .await
                    .unwrap();
            let before = kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
                .unwrap();
            recovery::delete_confirmed(
                &Default::default(),
                &db,
                directory.path(),
                std::slice::from_ref(&provisional.storage_key),
                |question| async move {
                    assert!(question.contains(
                        " A note already saved from a recording stays, with what it holds."
                    ));
                    assert!(!question.contains("notes typed during"));
                    true
                },
            )
            .await
            .unwrap();
            assert!(!finished.path.exists());
            assert!(!draft::sidecar_path(&finished.path).exists());
            assert!(!draft::plan_path(&finished.path).exists());
            assert!(kw_notes_core::provisional::pending(db.pool())
                .await
                .unwrap()
                .is_empty());
            let note = kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(note.content, before.content);
            assert_eq!(note.transcript, before.transcript);
            assert_eq!(note.updated_at, before.updated_at);
            assert_eq!(
                note.recording_details.as_deref(),
                Some(if heard {
                    "(The recording was deleted before it was transcribed whole, so the transcript is the running one from during the meeting.)"
                } else {
                    "(The recording was deleted before it was transcribed. This note holds what was typed during the meeting.)"
                })
            );
            assert_eq!(summary_jobs(&db).await, i64::from(heard));
        }
    }

    #[test]
    fn a_typed_only_provisional_note_says_what_it_holds_and_empty_meetings_compose_nothing() {
        let note = compose_provisional(
            &save_as(false, "typed notes"),
            &finished(),
            &MeetingTranscript::default(),
            "deepgram-realtime",
        )
        .unwrap();
        assert_eq!(note.content, "typed notes");
        assert_eq!(note.transcript, None);
        assert_eq!(note.transcribed_by, None);
        assert_eq!(note.recording_details.as_deref(), Some("(Saved when the meeting was stopped, before the recording had been transcribed. This note holds what was typed during the meeting. If this note still says so once the meeting has finished saving, the application closed first: press Recover on this recording under Meetings to add the transcript to this note.)\n\nRecording sources:\n- Microphone: delivered non-silent audio.\n- System audio: opened but delivered no audio blocks."));
        assert!(compose_provisional(
            &save_as(false, "  "),
            &finished(),
            &MeetingTranscript::default(),
            "local"
        )
        .is_none());
    }

    #[tokio::test]
    async fn a_provisional_save_uses_the_same_folder_policy_and_leaves_the_later_save_available_on_failure(
    ) {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut save = save_as(false, "typed");
        save.plan.folder_id = Some(99999);
        let mut finished = finished();
        finished.path = stopped(directory.path(), &save.plan);
        let provisional = save_provisional(&db, &save, &finished, &running_transcript(), "local")
            .await
            .unwrap();
        assert!(provisional.folder_missing);
        assert_eq!(
            kw_notes_core::notes::get(db.pool(), provisional.note_id)
                .await
                .unwrap()
                .unwrap()
                .folder_id,
            None
        );
        // The second claim fails atomically; Stop can still use its later save.
        assert!(
            save_provisional(&db, &save, &finished, &running_transcript(), "local")
                .await
                .is_none()
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn a_stopped_meeting_is_saved_whole_before_its_speakers_are_analysed() {
        // The defect this exists for: the note used to be written after the
        // speaker analysis, so a process that died during it left no note.
        // Nothing here runs a diarizer, and the note, its transcript and its
        // recording are all there. The recording was to be deleted and is
        // not: the labels are worked out from it.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);

        let saved = save_stopped_labelling(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, true, false),
            true,
        )
        .await
        .unwrap();

        assert!(saved.speaker_labels_pending);
        assert!(saved.recording_attached);
        assert_eq!(saved.recording_removal, None);
        assert!(wav.exists());
        let note = kw_notes_core::notes::get(db.pool(), saved.note_id)
            .await
            .unwrap()
            .unwrap();
        assert!(note.transcript.is_some());
        assert_eq!(
            speaker_job(&db, saved.note_id).await.as_deref(),
            Some("queued")
        );
        // The summary names speakers, so it waits for them.
        assert_eq!(summary_jobs(&db).await, 0);
        assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
        assert!(
            kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
                .await
                .unwrap()
                .is_none(),
            "no deletion is requested while the labels are waiting"
        );
    }

    #[tokio::test]
    async fn a_meeting_whose_recording_could_not_be_attached_says_its_labels_cannot_run() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
            .execute(db.pool()).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(false);
        let wav = stopped(dir.path(), &plan);

        let saved = save_stopped_labelling(&db, transcribed(), &plan, &wav, 12.0, None, true)
            .await
            .unwrap();

        assert!(!saved.speaker_labels_pending);
        assert_eq!(
            speaker_job(&db, saved.note_id).await.as_deref(),
            Some("failed")
        );
        // Nothing to wait for, so the note is summarised as it is.
        assert_eq!(summary_jobs(&db).await, 1);
    }

    #[tokio::test]
    async fn a_recovered_meeting_is_saved_before_its_speakers_are_analysed() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        draft::write_plan(&wav, &told(true)).unwrap();
        let segments = [segment("hello", 0.0, None)];

        let outcome = save_recovered_labelling(
            &db,
            &wav,
            key,
            "typed",
            &segments,
            "Recovered.",
            12.0,
            true,
            None,
        )
        .await
        .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            recording_removal,
            speaker_labels_pending,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert!(speaker_labels_pending);
        assert_eq!(recording_removal, None);
        assert!(wav.exists());
        assert_eq!(speaker_job(&db, note_id).await.as_deref(), Some("queued"));
    }

    #[tokio::test]
    async fn a_recording_that_cannot_be_attached_keeps_its_plan_and_is_not_deleted() {
        // Left with no note, the WAV is offered under Interrupted, and its
        // plan is what names the note recovered from it.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'injected attachment failure'); END")
            .execute(db.pool()).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, true, false),
        )
        .await
        .unwrap();

        assert!(!saved.recording_attached);
        assert_eq!(saved.recording_removal, None);
        assert!(wav.exists());
        assert!(
            !draft::sidecar_path(&wav).exists(),
            "the notes are in the note"
        );
        assert_eq!(draft::read_plan(&wav), Some(plan));
        let offered = recovery::scan(&db, dir.path()).await.unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].title.as_deref(), Some("Board review"));
    }

    #[tokio::test]
    async fn a_recording_that_cannot_be_deleted_stays_attached_and_says_why() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        // A directory where the WAV should be: removing it fails on every
        // platform, as a file held open by another program would on Windows.
        let wav = dir.path().join("20261008-073000-3f2a9c1e.wav");
        std::fs::create_dir(&wav).unwrap();
        let plan = told(true);
        draft::write_plan(&wav, &plan).unwrap();

        let saved = save_stopped(
            &db,
            transcribed(),
            &plan,
            &wav,
            12.0,
            removal::recording_removal(true, true, false),
        )
        .await
        .unwrap();

        assert_eq!(
            saved.recording_removal,
            Some(RecordingRemoval::DeleteFailed)
        );
        let error = saved.recording_removal_error.unwrap();
        assert!(error.contains("20261008-073000-3f2a9c1e.wav"), "{error}");
        assert!(wav.exists());
        assert!(kw_notes_core::recordings::get(db.pool(), saved.note_id)
            .await
            .unwrap()
            .is_some());
        // Said in the note as well as in the outcome, which only the Meetings
        // page shows, and only while it is open.
        assert_eq!(
            note_details(&db, saved.note_id).await.as_deref(),
            Some("Recording sources: microphone.")
        );
        assert_eq!(
            kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
                .await
                .unwrap()
                .unwrap()
                .status,
            "delete-failed"
        );
    }

    #[tokio::test]
    async fn a_failed_deletion_says_in_the_note_what_became_of_the_file() {
        // Deletion fails before the file is touched: the attachment can't be
        // removed. With the file there, the note says it is still attached;
        // with it already gone -- as after a deletion whose commit failed once
        // the file had gone -- the note says it was deleted, which is what is
        // true of the file. The outcome says the deletion failed either way.
        for gone in [false, true] {
            let db = kw_storage::Db::open_in_memory().await.unwrap();
            sqlx::query("CREATE TRIGGER keep_attachment BEFORE DELETE ON note_recordings BEGIN SELECT RAISE(ABORT, 'injected detach failure'); END")
                .execute(db.pool()).await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let plan = told(true);
            let wav = stopped(dir.path(), &plan);
            if gone {
                std::fs::remove_file(&wav).unwrap();
            }

            let saved = save_stopped(
                &db,
                transcribed(),
                &plan,
                &wav,
                12.0,
                removal::recording_removal(true, true, false),
            )
            .await
            .unwrap();

            assert_eq!(
                saved.recording_removal,
                Some(if gone {
                    RecordingRemoval::DeletedUpdateFailed
                } else {
                    RecordingRemoval::DeleteFailed
                })
            );
            let disposition =
                kw_notes_core::recording_state::get(db.pool(), saved.note_id, dir.path())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(
                disposition.status,
                if gone {
                    "deleted-update-failed"
                } else {
                    "delete-failed"
                }
            );
            assert!(disposition.can_retry);
            assert_eq!(
                note_details(&db, saved.note_id).await.as_deref(),
                Some("Recording sources: microphone.")
            );
        }
    }

    /* ------------------- what a stopped meeting's note says of its recording (KNEG-409) */

    /// What `keep` hands `compose_stopped`: a meeting stopped under a plan
    /// that does or doesn't ask for its recording to be deleted, with `notes`
    /// typed.
    fn save_as(delete_recording: bool, notes: &str) -> SaveAs {
        SaveAs {
            title: "Board review".into(),
            plan: told(delete_recording),
            notes: notes.into(),
            whole_pass_model: None,
        }
    }

    /// A finished recording that heard the microphone.
    fn finished() -> Finished {
        Finished {
            path: "20261008-073000-3f2a9c1e.wav".into(),
            duration_seconds: 12.0,
            clipped: 0,
            mic_delivered: Delivered::Audio,
            system_delivered: Delivered::Nothing,
            unwritten: None,
        }
    }

    /// A recording that lost `seconds` of audio to failed disk writes.
    fn finished_with_a_gap(seconds: f64) -> Finished {
        Finished {
            unwritten: Some(recorder::Unwritten {
                seconds,
                first_error: "There is not enough space on the disk.".to_owned(),
            }),
            ..finished()
        }
    }

    /// KNEG-603: a recording that lost audio to a failed write was saved as
    /// though it were whole. The note says what is missing, from the moment
    /// it is first saved.
    #[test]
    fn a_note_says_when_its_recording_lost_audio_to_a_failed_write() {
        // The whole-recording pass ran over the shorter file.
        let (note, _) = compose_stopped(
            &save_as(false, ""),
            &finished_with_a_gap(2.4),
            &chosen(true, false, false),
            0,
            None,
            None,
        )
        .unwrap();
        let details = note.recording_details.unwrap();
        assert!(
            details
                .contains("(About 2 seconds of audio could not be written to the recording file"),
            "{details}"
        );
        assert!(details.contains("so it is missing them too"), "{details}");
        assert!(
            details
                .contains("The first failed write said: There is not enough space on the disk.)"),
            "{details}"
        );

        // The running transcript was sent the audio the file lost.
        let (note, _) = compose_stopped(
            &save_as(false, ""),
            &finished_with_a_gap(0.2),
            &chosen(true, true, false),
            0,
            None,
            None,
        )
        .unwrap();
        let details = note.recording_details.unwrap();
        assert!(details.contains("About 1 second of audio"), "{details}");
        assert!(!details.contains("missing them too"), "{details}");

        let provisional = compose_provisional(
            &save_as(false, "typed"),
            &finished_with_a_gap(3.0),
            &MeetingTranscript::default(),
            "local",
        )
        .unwrap();
        assert!(provisional
            .recording_details
            .unwrap()
            .contains("About 3 seconds of audio could not be written"));

        // A whole recording says nothing of the kind.
        let (note, _) = compose_stopped(
            &save_as(false, ""),
            &finished(),
            &chosen(true, false, false),
            0,
            None,
            None,
        )
        .unwrap();
        assert!(!note
            .recording_details
            .unwrap()
            .contains("could not be written"));
    }

    /// The transcript `select_transcript` chose: the whole-recording pass, a
    /// finished local stream, or the running one kept because the pass
    /// failed -- with a row, or none.
    fn chosen(heard: bool, from_partials: bool, used_streaming: bool) -> SavedTranscript {
        SavedTranscript {
            segments: if heard {
                vec![segment("hello", 0.0, None)]
            } else {
                Vec::new()
            },
            speaker_note: None,
            from_partials,
            used_streaming,
        }
    }

    /// `keep`'s own wiring of the delete choice: the meeting's plan, whether
    /// anything was transcribed, and whether that is the running transcript.
    /// The note says why a recording it was asked to delete is kept from the
    /// moment it is saved, since the outcome that says so is seen only on the
    /// Meetings page.
    #[test]
    fn composing_a_note_does_not_claim_ownership_before_attachment() {
        for (whole, partials, expected) in [
            (true, false, RecordingRemoval::Deleted),
            (true, true, RecordingRemoval::KeptIncomplete),
            (false, false, RecordingRemoval::KeptUntranscribed),
        ] {
            let (note, planned) = compose_stopped(
                &save_as(true, "typed"),
                &finished(),
                &chosen(whole, partials, false),
                0,
                None,
                None,
            )
            .unwrap();
            assert_eq!(planned, Some(expected));
            assert!(!note
                .recording_details
                .unwrap()
                .contains("The recording was kept"));
        }
    }

    #[tokio::test]
    async fn a_recovered_meeting_follows_the_delete_choice_beside_it() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        // Off now; the meeting was started with it on.
        deleting(&db, false).await;
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        draft::write_plan(&wav, &told(true)).unwrap();
        let segments = [segment("hello", 0.0, None)];

        let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            recording_attached,
            recording_removal,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert!(recording_attached);
        assert_eq!(recording_removal, Some(RecordingRemoval::Deleted));
        assert!(!wav.exists());
        assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
        assert_eq!(
            kw_notes_core::recording_state::get(db.pool(), note_id, dir.path())
                .await
                .unwrap()
                .unwrap()
                .status,
            "deleted"
        );
    }

    #[tokio::test]
    async fn a_recovered_meeting_was_transcribed_on_this_computer() {
        // KNEG-368. Recovery's transcript is the whole-recording pass, which
        // is always local; with nothing transcribed there is nothing to say.
        let mut said = Vec::new();
        for segments in [vec![segment("hello", 0.0, None)], Vec::new()] {
            let db = kw_storage::Db::open_in_memory().await.unwrap();
            let dir = tempfile::tempdir().unwrap();
            let (wav, key) = interrupted(dir.path());
            let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
                .await
                .unwrap();
            let MeetingOutcome::Saved { note_id, .. } = outcome else {
                panic!("expected a saved note, got {outcome:?}");
            };
            said.push(
                kw_notes_core::notes::get(db.pool(), note_id)
                    .await
                    .unwrap()
                    .unwrap()
                    .transcribed_by,
            );
        }
        assert_eq!(said, [Some(ON_THIS_COMPUTER.to_owned()), None]);
    }

    #[tokio::test]
    async fn recovery_preserves_cloud_caption_disclosure_without_guessing_old_sidecars() {
        for provider in [
            Some("openai-realtime"),
            Some("local-streaming"),
            Some("unknown-provider"),
            None,
        ] {
            for has_transcript in [true, false] {
                let db = kw_storage::Db::open_in_memory().await.unwrap();
                let dir = tempfile::tempdir().unwrap();
                let (wav, key) = interrupted(dir.path());
                draft::write_plan(
                    &wav,
                    &MeetingPlan {
                        live_provider_id: provider.map(str::to_owned),
                        ..MeetingPlan::default()
                    },
                )
                .unwrap();
                let segments = if has_transcript {
                    vec![segment("hello", 0.0, None)]
                } else {
                    Vec::new()
                };
                let outcome =
                    save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
                        .await
                        .unwrap();
                let MeetingOutcome::Saved { note_id, .. } = outcome else {
                    panic!("not saved");
                };
                let note = kw_notes_core::notes::get(db.pool(), note_id)
                    .await
                    .unwrap()
                    .unwrap();
                let expected = has_transcript.then(|| {
                    crate::transcribed_by::with_live_provider("local", provider)
                        .unwrap()
                        .to_json()
                        .unwrap()
                });
                assert_eq!(note.transcribed_by, expected);
                if provider == Some("openai-realtime") && has_transcript {
                    assert!(note.transcribed_by.unwrap().contains("OpenAI Realtime"));
                }
            }
        }
    }

    #[tokio::test]
    async fn a_recovered_meeting_with_only_typed_notes_keeps_its_recording() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        draft::write_plan(&wav, &told(true)).unwrap();

        let outcome = save_recovered(&db, &wav, key, "typed", &[], "Recovered.", 12.0)
            .await
            .unwrap();
        let MeetingOutcome::Saved {
            note_id,
            recording_removal,
            ..
        } = outcome
        else {
            panic!("expected a saved note, got {outcome:?}");
        };
        assert_eq!(recording_removal, Some(RecordingRemoval::KeptUntranscribed));
        assert!(wav.exists());
        assert_eq!(
            note_details(&db, note_id).await.as_deref(),
            Some("Recovered.")
        );
        assert_eq!(
            kw_notes_core::recording_state::get(db.pool(), note_id, dir.path())
                .await
                .unwrap()
                .unwrap()
                .status,
            "kept-untranscribed"
        );
    }

    #[tokio::test]
    async fn a_recovered_meeting_with_no_plan_follows_the_setting_and_an_old_plan_keeps() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        deleting(&db, true).await;
        let segments = [segment("hello", 0.0, None)];

        // No plan beside it: the setting now decides.
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
            .await
            .unwrap();
        assert!(
            matches!(
                outcome,
                MeetingOutcome::Saved {
                    recording_removal: Some(RecordingRemoval::Deleted),
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert!(!wav.exists());

        // A plan written before the choice existed reads as keep.
        let dir = tempfile::tempdir().unwrap();
        let (wav, key) = interrupted(dir.path());
        std::fs::write(
            draft::plan_path(&wav),
            br#"{"title":"Standup","folderId":null}"#,
        )
        .unwrap();
        let outcome = save_recovered(&db, &wav, key, "typed", &segments, "Recovered.", 12.0)
            .await
            .unwrap();
        assert!(
            matches!(
                outcome,
                MeetingOutcome::Saved {
                    recording_removal: None,
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert!(wav.exists());
    }

    #[tokio::test]
    async fn discarded_notes_are_kept_and_both_sidecars_go_with_the_recording() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);
        std::fs::remove_file(&wav).unwrap(); // the recorder deleted it

        discard::begin(&wav, "typed\n".into(), &plan, at(9, 30)).unwrap();
        let id = discard::finish(&db, &wav).await.unwrap().unwrap();
        let note = kw_notes_core::notes::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(note.title, "Board review");
        assert_eq!(note.content, "typed");
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(!draft::plan_path(&wav).exists());

        // Nothing typed: no note, and nothing left beside the deleted WAV.
        let wav = stopped(dir.path(), &plan);
        std::fs::remove_file(&wav).unwrap();
        discard::begin(&wav, "  ".into(), &plan, at(9, 30)).unwrap();
        assert_eq!(discard::finish(&db, &wav).await.unwrap(), None);
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(!draft::plan_path(&wav).exists());
    }

    #[tokio::test]
    async fn discarded_notes_that_cannot_be_saved_stay_beside_the_deleted_recording() {
        // A failed receipt keeps all recovery data until a later refresh succeeds.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        sqlx::query("CREATE TRIGGER refuse_notes BEFORE INSERT ON notes BEGIN SELECT RAISE(FAIL, 'injected note failure'); END")
            .execute(db.pool()).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let plan = told(true);
        let wav = stopped(dir.path(), &plan);
        std::fs::remove_file(&wav).unwrap();

        discard::begin(&wav, "typed".into(), &plan, at(9, 30)).unwrap();
        assert!(discard::finish(&db, &wav).await.is_err());
        assert!(draft::sidecar_path(&wav).exists());
        assert!(draft::plan_path(&wav).exists());
        assert!(draft::discard_pending(&wav).unwrap());
    }

    #[test]
    fn a_declined_provider_is_refused_with_its_reason_and_not_a_generic_message() {
        // The screen must not offer "no client for tinfoil-realtime" when the
        // truth is that it is refused on purpose.
        let reason = kw_meeting_core::declined("tinfoil-realtime").unwrap();
        assert!(reason.contains("attestation"), "{reason}");
        assert!(kw_meeting_core::client("tinfoil-realtime").is_none());
    }

    #[test]
    fn a_saved_note_keeps_each_sources_delivery_facts_without_guessing_why() {
        let mut content = "The transcript.".to_owned();
        append_delivery_facts(&mut content, Delivered::Audio, Delivered::Nothing);

        assert_eq!(
            content,
            "The transcript.\n\nRecording sources:\n\
             - Microphone: delivered non-silent audio.\n\
             - System audio: opened but delivered no audio blocks."
        );

        let expected = [
            (Delivered::NotCaptured, "was not captured"),
            (Delivered::Nothing, "opened but delivered no audio blocks"),
            (Delivered::Silence, "delivered only digital silence"),
            (Delivered::Audio, "delivered non-silent audio"),
        ];
        for (state, fact) in expected {
            assert_eq!(state.note_fact(), fact);
        }
    }
}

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
mod provider_setting_tests {
    use super::*;
    use serde_json::{json, Value};

    fn invoke(
        window: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        command: &str,
        body: Value,
    ) -> Result<Value, Value> {
        tauri::test::get_ipc_response(
            window,
            tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: window.url().unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|response| response.deserialize().unwrap())
    }

    /// The meeting settings' commands over mock IPC, in one app with one
    /// window: the app must outlive the window, so both are returned.
    async fn settings_window() -> (
        tauri::App<tauri::test::MockRuntime>,
        tauri::WebviewWindow<tauri::test::MockRuntime>,
    ) {
        let state = crate::state::AppState::in_memory().await.unwrap();
        let app = tauri::test::mock_builder()
            .manage(state)
            .invoke_handler(tauri::generate_handler![
                meeting_provider,
                meeting_set_provider,
                meeting_local_model,
                meeting_set_local_model,
                meeting_delete_recordings,
                meeting_set_delete_recordings
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        (app, main)
    }

    // Driven over mock IPC rather than by calling the functions, because the
    // property that matters is the one the screen sees: the value it saved is
    // the value it gets back, and a bad id changes nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_chosen_provider_round_trips_and_an_unknown_one_is_refused() {
        let (_app, main) = settings_window().await;

        // Nothing chosen yet: the screen and the offer use their own defaults.
        assert_eq!(
            invoke(&main, "meeting_provider", json!({})).unwrap(),
            Value::Null
        );

        let err = invoke(
            &main,
            "meeting_set_provider",
            json!({"provider": "not-a-real-provider"}),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no meeting client"), "{err}");
        assert_eq!(
            invoke(&main, "meeting_provider", json!({})).unwrap(),
            Value::Null
        );

        invoke(&main, "meeting_set_provider", json!({"provider": "local"})).unwrap();
        assert_eq!(
            invoke(&main, "meeting_provider", json!({})).unwrap(),
            json!("local")
        );
    }

    // As Settings > Meetings sees it: Automatic until a model is chosen,
    // Automatic again when it's cleared, and never a model this build can't name.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_meeting_model_is_automatic_until_chosen_and_refuses_an_unknown_one() {
        let (_app, main) = settings_window().await;
        let read = || invoke(&main, "meeting_local_model", json!({})).unwrap();

        assert_eq!(read(), Value::Null);

        invoke(&main, "meeting_set_local_model", json!({"model": "base"})).unwrap();
        assert_eq!(read(), json!("base"));

        let err = invoke(
            &main,
            "meeting_set_local_model",
            json!({"model": "no-such-model"}),
        )
        .unwrap_err();
        assert!(err.to_string().contains("no-such-model"), "{err}");
        assert_eq!(read(), json!("base"), "the refused one isn't saved");

        invoke(&main, "meeting_set_local_model", json!({"model": null})).unwrap();
        assert_eq!(read(), Value::Null);
    }

    #[test]
    fn a_model_chosen_for_meetings_makes_the_note_whatever_dictation_has_selected() {
        let policy = NetworkPolicy::new().unwrap();
        let server =
            || kw_transcription_core::local::WhisperServer::new(policy.clone(), 8178, None);
        // A selected sherpa model that can't be built: its answer, an error, is
        // what tells the two routes apart here.
        let parakeet: crate::local_asr::Selection = Arc::new(std::sync::RwLock::new(Some(
            "no-such-sherpa-model".to_owned(),
        )));

        assert!(whole_pass_engine(false, &parakeet, Some(server())).is_err());
        assert!(whole_pass_engine(true, &parakeet, Some(server()))
            .unwrap()
            .is_some());
        // Nothing to send it to is still said, not guessed around.
        assert!(whole_pass_engine(true, &parakeet, None).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_blank_or_absent_meeting_model_is_automatic() {
        let db = Db::open_in_memory().await.unwrap();
        assert_eq!(chosen_meeting_model(&db).await, None);
        for blank in ["", "  "] {
            kw_storage::settings::set(db.pool(), MEETING_MODEL_KEY, &blank)
                .await
                .unwrap();
            assert_eq!(chosen_meeting_model(&db).await, None, "{blank:?}");
        }
        kw_storage::settings::set(db.pool(), MEETING_MODEL_KEY, &"base")
            .await
            .unwrap();
        assert_eq!(chosen_meeting_model(&db).await.as_deref(), Some("base"));
    }

    // KNEG-409, as Settings > Meetings sees it: off until it is turned on,
    // and the value saved is the value read back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn deleting_recordings_is_off_until_turned_on_and_round_trips() {
        let (_app, main) = settings_window().await;

        assert_eq!(
            invoke(&main, "meeting_delete_recordings", json!({})).unwrap(),
            json!(false)
        );
        for enabled in [true, false] {
            invoke(
                &main,
                "meeting_set_delete_recordings",
                json!({ "enabled": enabled }),
            )
            .unwrap();
            assert_eq!(
                invoke(&main, "meeting_delete_recordings", json!({})).unwrap(),
                json!(enabled)
            );
        }
    }

    #[test]
    fn microphone_ownership_includes_starting_but_not_finishing() {
        assert!(!microphone_under_way(SessionPhase::Idle));
        assert!(microphone_under_way(SessionPhase::Starting));
        assert!(microphone_under_way(SessionPhase::Recording));
        assert!(!microphone_under_way(SessionPhase::Finishing));
    }

    #[tokio::test]
    async fn a_missing_folder_retry_keeps_the_recording_attached_to_one_note() {
        let db = Db::open_in_memory().await.unwrap();
        let folder = kw_notes_core::notes::create_folder(db.pool(), "Racing")
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER folder_goes BEFORE INSERT ON notes WHEN NEW.folder_id IS NOT NULL BEGIN DELETE FROM folders WHERE id = NEW.folder_id; END").execute(db.pool()).await.unwrap();
        let plan = MeetingPlan {
            folder_id: Some(folder),
            ..Default::default()
        };
        let (id, missing) = create_meeting_note(
            &db,
            kw_notes_core::notes::NewNote {
                content: "retained".into(),
                ..Default::default()
            },
            &plan,
            Some(("recovered.wav", 90.0)),
        )
        .await
        .unwrap();
        assert!(missing);
        assert_eq!(
            kw_notes_core::notes::list(db.pool(), None, None, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        let attachment = kw_notes_core::recordings::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attachment.storage_key, "recovered.wav");
        assert_eq!(attachment.duration_seconds, Some(90.0));
    }
}

#[cfg(all(test, windows, feature = "tauri-test"))]
#[path = "meeting/native_recovery_test.rs"]
mod native_recovery_test;
