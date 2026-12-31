//! The dictation session: what happens between pressing the hotkey and text
//! appearing at the cursor.
//!
//! ```text
//! Idle --press--> Recording --press--> Transcribing --> Inserting --> Idle
//!                     |
//!                  cancel
//!                     v
//!                   Idle
//! ```
//!
//! Every collaborator is a trait, so the whole flow is exercised end to end in
//! this file's tests with no microphone, no network, no clipboard, and no
//! keychain. That is the point of the design rather than a side effect of it:
//! the Phase 2 acceptance criteria are mostly statements about *sequence* — the
//! clipboard is restored, history is written only when enabled, a skipped
//! recording does not reach a provider — and sequence is exactly what is
//! untestable once these are concrete calls into the OS.
//!
//! Two rules the state machine enforces rather than trusting callers with:
//!
//! * **A gate-skipped recording never reaches a provider.** Silence costs money
//!   and comes back as a hallucinated transcript often enough to matter.
//! * **A failure still produces a history row.** A dictation that vanished with
//!   no trace is the worst outcome; the row is how the user finds out why.

use std::sync::Arc;

use kw_audio_core::{GateDecision, GateReason};
use kw_transcription_core::{RouteError, Transport};
use serde::Serialize;
use ts_rs::TS;

/// What the session is doing. Drives the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    Idle,
    /// The microphone is live. The overlay is visible in this state, always.
    Recording,
    Transcribing,
    Inserting,
}

impl SessionState {
    /// Whether the microphone is open, and therefore whether the user must be
    /// able to see that it is.
    #[must_use]
    pub const fn is_recording(self) -> bool {
        matches!(self, Self::Recording)
    }

    /// Whether a new dictation can start.
    #[must_use]
    pub const fn is_busy(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// How a dictation ended, as reported to the UI.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(
    tag = "outcome",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Outcome {
    /// Text was produced and inserted.
    Inserted {
        text: String,
        /// Whether the user's clipboard came back as it was.
        clipboard_restored: bool,
        history_id: Option<i64>,
        /// Why the text holds less than was said, when it does.
        cut_short: Option<CutShort>,
    },
    /// The recording held no speech, so nothing was sent anywhere.
    NothingToTranscribe { reason: GateReason },
    /// The recording was transcribed and no words came back. Nothing was
    /// inserted and no history row was written.
    NothingHeard,
    /// The user cancelled.
    Cancelled,
    /// It failed. The message is safe to show.
    Failed {
        /// The desktop adapter maps this to guidance without parsing provider errors.
        #[serde(skip)]
        #[ts(skip)]
        at: SessionState,
        message: String,
        history_id: Option<i64>,
    },
}

/// Public diagnostics for external text delivery. No provider response,
/// dictated text, window title or clipboard data enters these messages.
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum InsertionFailure {
    #[error("Automatic paste is unavailable on this platform.")]
    Unsupported,
    #[error("The clipboard was busy or couldn’t be restored safely.")]
    Clipboard,
    #[error("The clipboard had to be kept, and typing wasn’t possible.")]
    PreservedClipboard,
    #[error(
        "The destination couldn’t accept the text. Check for a partial insertion before copying."
    )]
    Destination,
}

/// Failures that stop a dictation.
#[derive(Debug, thiserror::Error)]
pub enum DictationError {
    #[error("a dictation is already in progress")]
    Busy,

    #[error("no dictation is in progress")]
    NotRecording,

    #[error("could not start the microphone: {0}")]
    Microphone(String),

    #[error(transparent)]
    Route(#[from] RouteError),

    #[error("transcription failed: {0}")]
    Transcription(String),

    #[error(transparent)]
    Insertion(InsertionFailure),
}

/* --------------------------------------------------------------- the seams */

/// Records audio.
#[async_trait::async_trait]
pub trait Recorder: Send + Sync {
    /// Open the microphone.
    async fn start(&self) -> Result<(), DictationError>;
    /// Close it and return what was captured.
    async fn finish(&self) -> Result<Capture, DictationError>;
    /// Close it and discard.
    async fn cancel(&self);
}

/// A finished recording.
#[derive(Debug, Clone)]
pub struct Capture {
    /// 16-bit mono PCM at 16 kHz, in a WAV container.
    pub wav: Vec<u8>,
    pub duration_ms: u64,
    pub gate: GateDecision,
    /// The recording reached the most a dictation keeps, and what came after
    /// was not kept. `duration_ms` is then the length that was.
    pub truncated: bool,
    /// The microphone stopped before the person did, as an unplugged headset
    /// does.
    pub microphone_lost: bool,
}

impl Capture {
    fn cut_short(&self) -> Option<CutShort> {
        if self.microphone_lost {
            return Some(CutShort::MicrophoneLost);
        }
        self.truncated.then(|| CutShort::Limit {
            minutes: u32::try_from(self.duration_ms / 60_000).unwrap_or(u32::MAX),
        })
    }
}

/// Why a dictation's recording ended before the person did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "reason", rename_all = "kebab-case")]
pub enum CutShort {
    /// It reached the most a dictation keeps, which is this long (KNEG-602).
    Limit { minutes: u32 },
    /// The microphone was disconnected (KNEG-708).
    MicrophoneLost,
}

impl CutShort {
    /// What the history row says of it.
    #[must_use]
    pub fn note(self) -> String {
        match self {
            Self::Limit { minutes } => format!("Only the first {minutes} minutes were kept."),
            Self::MicrophoneLost => {
                "The microphone stopped before this dictation was finished.".to_owned()
            }
        }
    }
}

/// Turns audio into text.
#[async_trait::async_trait]
pub trait Transcriber: Send + Sync {
    /// A recording has started that will go to `route`. For what takes longer
    /// than anybody wants to wait afterwards. Must not block.
    fn prepare(&self, _route: &Transport) {}

    async fn transcribe(
        &self,
        transport: &Transport,
        wav: Vec<u8>,
    ) -> Result<Transcribed, DictationError>;
}

/// What a transcriber produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcribed {
    pub text: String,
    pub provider: String,
    pub model: Option<String>,
}

/// Optionally tidies a transcript before it is inserted.
#[async_trait::async_trait]
pub trait Cleanup: Send + Sync {
    /// Return the cleaned text, or the original if cleanup is off or fails.
    ///
    /// Deliberately infallible: a cleanup that errors must not lose the
    /// transcript. Returning the raw text is always an acceptable answer.
    async fn clean(&self, text: &str) -> String;

    /// A recording has started, so there will soon be text to clean. For what
    /// takes longer than anybody wants to wait afterwards. Must not block.
    fn prepare(&self) {}
}

/// Puts text at the cursor.
#[async_trait::async_trait]
pub trait Inserter: Send + Sync {
    async fn insert(&self, text: &str) -> Result<InsertionResult, DictationError>;
}

/// What insertion achieved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertionResult {
    /// Whether the user's previous clipboard content was put back.
    pub clipboard_restored: bool,
}

/// Records what happened, if the user wants a history.
#[async_trait::async_trait]
pub trait History: Send + Sync {
    /// Whether history is switched on. Checked before anything is written.
    async fn enabled(&self) -> bool;

    /// Whether the pre-cleanup transcript is kept alongside the cleaned one.
    ///
    /// Asked of the sink rather than held on [`Dictation`], for two reasons.
    /// It is the same kind of question as [`Self::enabled`] -- what this store
    /// keeps -- and it is read per dictation, so switching it on takes effect at
    /// once. It used to be a `bool` fixed when `Dictation` was built and
    /// hardcoded `false` at the only real call site, which made it a capability
    /// with no way in: the field existed, the column existed, the IPC type
    /// carried it, and nothing could ever set it.
    ///
    /// **Defaults to `false`,** so an implementation that does not answer keeps
    /// one copy of what someone said rather than two. Storing a second copy of
    /// a person's speech is the kind of thing to be opted into, not out of.
    async fn keep_raw_text(&self) -> bool {
        false
    }

    /// Persist successful recognition before attempting external input, if
    /// the history implementation can update that same row after insertion.
    async fn stage_delivery(&self, _entry: &HistoryEntry) -> Option<i64> {
        None
    }

    async fn finish_delivery(&self, id: i64, _entry: HistoryEntry) -> Option<i64> {
        Some(id)
    }

    /// Put a retried recording's text on the row its failure wrote.
    ///
    /// `None` when that row is gone or history is off now: clearing history
    /// must not be undone by a later retry.
    async fn recover(&self, _id: i64, _entry: HistoryEntry) -> Option<i64> {
        None
    }

    /// Write a row and return its id.
    async fn record(&self, entry: HistoryEntry) -> Option<i64>;
}

/// One history row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub text: String,
    /// The pre-cleanup transcript, only when the user asked to keep it.
    pub raw_text: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub duration_ms: Option<i64>,
    pub error: Option<String>,
    pub failed: bool,
    /// Why capture stopped early, independently of whether paste succeeded.
    pub cut_short: Option<CutShort>,
}

impl HistoryEntry {
    /// Keep the capture warning visible even when delivery has its own diagnostic.
    #[must_use]
    pub fn with_capture_notice(&self, detail: &str) -> String {
        match self.cut_short {
            Some(why) => format!("{} {detail}", why.note()),
            None => detail.to_owned(),
        }
    }
}

/// Reports state changes so the overlay can follow them.
pub trait StateSink: Send + Sync {
    fn state_changed(&self, state: SessionState);
}

/* ------------------------------------------------------------ the machine */

/// Everything a session needs.
pub struct Dictation {
    recorder: Arc<dyn Recorder>,
    transcriber: Arc<dyn Transcriber>,
    cleanup: Arc<dyn Cleanup>,
    inserter: Arc<dyn Inserter>,
    history: Arc<dyn History>,
    sink: Arc<dyn StateSink>,
    state: std::sync::Mutex<RecordingState>,
    /// One owner may open, finish, or cancel the microphone and publish its resulting state.
    operation: tokio::sync::Mutex<()>,
}

struct RecordingState {
    phase: SessionState,
    generation: u64,
    started_route: Option<Transport>,
    // Kept only until acknowledged or process exit. Never include these in events,
    // diagnostics or settings, and never replace an earlier failure with a later one.
    pending: std::collections::VecDeque<(u64, String, Option<String>)>,
    kept: std::collections::VecDeque<KeptRecording>,
}

/// A recording whose transcription failed, so that it can be tried again
/// (KNEG-706).
///
/// In memory only, like `pending`: nothing said is written to disk because a
/// provider was down. Same rules otherwise, and it leaves in one of three ways:
/// transcribed, discarded, or with the process.
#[derive(Clone)]
struct KeptRecording {
    id: u64,
    capture: Arc<Capture>,
    /// The row that says it failed, when history was on.
    history_id: Option<i64>,
}

/// The most audio kept for another try: over two hours. Past it the oldest go,
/// so a provider that stays down cannot fill the memory.
const MAX_KEPT_BYTES: usize = 256 * 1024 * 1024;

/// How trying a kept recording again ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retried {
    /// The text is waiting in [`Dictation::pending_paste`].
    Transcribed,
    /// The service answered and heard no words. The recording is still kept.
    NothingHeard,
}

impl std::fmt::Debug for Dictation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dictation")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl Dictation {
    pub fn new(
        recorder: Arc<dyn Recorder>,
        transcriber: Arc<dyn Transcriber>,
        cleanup: Arc<dyn Cleanup>,
        inserter: Arc<dyn Inserter>,
        history: Arc<dyn History>,
        sink: Arc<dyn StateSink>,
    ) -> Self {
        Self {
            recorder,
            transcriber,
            cleanup,
            inserter,
            history,
            sink,
            state: std::sync::Mutex::new(RecordingState {
                phase: SessionState::Idle,
                generation: 0,
                started_route: None,
                pending: Default::default(),
                kept: Default::default(),
            }),
            operation: tokio::sync::Mutex::new(()),
        }
    }

    #[must_use]
    pub fn state(&self) -> SessionState {
        self.snapshot().0
    }

    /// Only the main window can retrieve the oldest undelivered dictation.
    /// The id, copyable text and any warning travel together across window reloads.
    /// An acknowledgement from a stale window cannot clear the next item.
    #[must_use]
    pub fn pending_paste(&self, dismiss: Option<u64>) -> Option<(u64, String, Option<String>)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state
            .pending
            .front()
            .is_some_and(|(id, ..)| Some(*id) == dismiss)
        {
            state.pending.pop_front();
        }
        state.pending.front().cloned()
    }

    /// The oldest recording that could not be transcribed, as its id and length
    /// in milliseconds, after throwing `discard` away.
    #[must_use]
    pub fn kept_recording(&self, discard: Option<u64>) -> Option<(u64, u64)> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if discard.is_some() {
            state.kept.retain(|kept| Some(kept.id) != discard);
        }
        state
            .kept
            .front()
            .map(|kept| (kept.id, kept.capture.duration_ms))
    }

    fn keep_recording(&self, capture: Arc<Capture>, history_id: Option<i64>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let id = state.generation;
        state.kept.push_back(KeptRecording {
            id,
            capture,
            history_id,
        });
        while state.kept.len() > 1
            && state
                .kept
                .iter()
                .map(|k| k.capture.wav.len())
                .sum::<usize>()
                > MAX_KEPT_BYTES
        {
            tracing::warn!("dropping the oldest recording kept for another try");
            state.kept.pop_front();
        }
    }

    /// Transcribe a kept recording on `route`.
    ///
    /// The text goes to [`Self::pending_paste`] and not to the cursor: whoever
    /// pressed the button has this application in front of them, not the place
    /// they were dictating into.
    pub async fn retry(&self, id: u64, route: &Transport) -> Result<Retried, DictationError> {
        let _operation = self
            .operation
            .try_lock()
            .map_err(|_| DictationError::Busy)?;
        if self.state().is_busy() {
            return Err(DictationError::Busy);
        }
        let kept = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.kept.iter().find(|kept| kept.id == id).cloned()
        }
        .ok_or(DictationError::NotRecording)?;

        self.set_state(SessionState::Transcribing);
        let result = self.retry_kept(kept, route).await;
        self.set_state(SessionState::Idle);
        result
    }

    async fn retry_kept(
        &self,
        kept: KeptRecording,
        route: &Transport,
    ) -> Result<Retried, DictationError> {
        let transcribed = self
            .transcriber
            .transcribe(route, kept.capture.wav.clone())
            .await?;
        if transcribed.text.trim().is_empty() {
            return Ok(Retried::NothingHeard);
        }
        let text = self.cleanup.clean(&transcribed.text).await;
        #[allow(clippy::cast_possible_wrap)]
        let entry = HistoryEntry {
            text: text.clone(),
            raw_text: self.raw_for_history(&transcribed.text, &text).await,
            provider: Some(transcribed.provider),
            model: transcribed.model,
            duration_ms: Some(kept.capture.duration_ms as i64),
            error: None,
            failed: false,
            cut_short: kept.capture.cut_short(),
        };
        match kept.history_id {
            Some(row) => self.history.recover(row, entry).await,
            None => self.write_history(entry).await,
        };

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.kept.retain(|other| other.id != kept.id);
        state
            .pending
            .push_back((kept.id, text, kept.capture.cut_short().map(CutShort::note)));
        Ok(Retried::Transcribed)
    }

    /// A control taking action after an await must still refer to this recording.
    #[must_use]
    pub fn snapshot(&self) -> (SessionState, u64) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.phase, state.generation)
    }

    fn set_state(&self, next: SessionState) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.phase = next;
            if next == SessionState::Idle {
                state.started_route = None;
            }
        }
        self.sink.state_changed(next);
    }

    /// Start recording.
    pub async fn start(&self) -> Result<(), DictationError> {
        self.start_recording().await.map(|_| ())
    }

    pub async fn start_recording(&self) -> Result<u64, DictationError> {
        self.start_with_route(None).await
    }

    /// Snapshot the selected destination before opening the microphone.
    pub async fn start_recording_on(&self, route: Transport) -> Result<u64, DictationError> {
        self.start_with_route(Some(route)).await
    }

    async fn start_with_route(&self, route: Option<Transport>) -> Result<u64, DictationError> {
        let _operation = self
            .operation
            .try_lock()
            .map_err(|_| DictationError::Busy)?;
        if self.state().is_busy() {
            return Err(DictationError::Busy);
        }

        self.recorder.start().await?;
        // The state is set only after the microphone is actually open, so the
        // overlay never shows "recording" over a failed start.
        let generation = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.phase = SessionState::Recording;
            state.generation = state.generation.wrapping_add(1);
            state.started_route = route.clone();
            state.generation
        };
        self.sink.state_changed(SessionState::Recording);
        self.cleanup.prepare();
        if let Some(route) = &route {
            self.transcriber.prepare(route);
        }
        Ok(generation)
    }

    /// Discard the recording without transcribing.
    pub async fn cancel(&self) -> Outcome {
        let (state, generation) = self.snapshot();
        self.cancel_recording(state.is_recording().then_some(generation))
            .await
    }

    pub async fn cancel_recording(&self, expected: Option<u64>) -> Outcome {
        if matches!(
            self.state(),
            SessionState::Transcribing | SessionState::Inserting
        ) {
            return Outcome::Cancelled;
        }
        let _operation = self.operation.lock().await;
        let (state, generation) = self.snapshot();
        if !state.is_recording() || expected.is_some_and(|id| id != generation) {
            return Outcome::Cancelled;
        }
        self.recorder.cancel().await;
        self.set_state(SessionState::Idle);
        Outcome::Cancelled
    }

    /// Stop recording and run the rest of the pipeline.
    ///
    /// Always returns to [`SessionState::Idle`], on every path, so a failure
    /// cannot leave the session wedged and the hotkey dead.
    pub async fn finish(&self, route: &Transport) -> Outcome {
        self.finish_recording(self.snapshot().1, route).await
    }

    pub async fn finish_recording(&self, generation: u64, route: &Transport) -> Outcome {
        self.finish_using(generation, Some(route)).await
    }

    pub async fn finish_at_recorded_destination(&self, generation: u64) -> Outcome {
        self.finish_using(generation, None).await
    }

    async fn finish_using(&self, generation: u64, supplied: Option<&Transport>) -> Outcome {
        let Ok(_operation) = self.operation.try_lock() else {
            return Outcome::Failed {
                at: SessionState::Idle,
                message: DictationError::Busy.to_string(),
                history_id: None,
            };
        };
        if self.snapshot() != (SessionState::Recording, generation) {
            return Outcome::Failed {
                at: SessionState::Idle,
                message: DictationError::NotRecording.to_string(),
                history_id: None,
            };
        }

        let recorded = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .started_route
            .clone();
        let outcome = if let Some(route) = recorded.as_ref().or(supplied) {
            self.run(route).await
        } else {
            self.recorder.cancel().await;
            Outcome::Failed {
                at: SessionState::Idle,
                message: "No transcription destination was recorded at capture start.".into(),
                history_id: None,
            }
        };
        self.set_state(SessionState::Idle);
        outcome
    }

    async fn run(&self, route: &Transport) -> Outcome {
        let capture = match self.recorder.finish().await {
            Ok(capture) => capture,
            Err(err) => return self.fail(err.to_string(), None, None).await,
        };

        // Not an error -- the audio up to the cap is still transcribed -- but
        // the user should know their recording was cut short, so the result
        // and the history row say so (KNEG-602).
        let cut_short = capture.cut_short();
        if capture.truncated {
            tracing::warn!(
                duration_ms = capture.duration_ms,
                "the recording reached the maximum length and was truncated"
            );
        }

        // Silence from a microphone that went away says nothing about whether
        // anyone spoke.
        if capture.gate.skip && capture.microphone_lost {
            #[allow(clippy::cast_possible_wrap)]
            let duration = capture.duration_ms as i64;
            return self
                .fail(
                    "the microphone was disconnected".to_owned(),
                    Some(duration),
                    None,
                )
                .await;
        }

        // A gate-skipped recording never reaches a provider.
        if capture.gate.skip {
            tracing::info!(
                reason = ?capture.gate.reason,
                duration_ms = capture.duration_ms,
                "no speech detected; nothing was sent"
            );
            return Outcome::NothingToTranscribe {
                reason: capture.gate.reason,
            };
        }

        self.set_state(SessionState::Transcribing);

        let capture = Arc::new(capture);
        let transcribed = match self
            .transcriber
            .transcribe(route, capture.wav.clone())
            .await
        {
            Ok(t) => t,
            Err(err) => {
                #[allow(clippy::cast_possible_wrap)]
                let duration = capture.duration_ms as i64;
                let outcome = self.fail(err.to_string(), Some(duration), None).await;
                if let Outcome::Failed { history_id, .. } = &outcome {
                    self.keep_recording(capture, *history_id);
                }
                return outcome;
            }
        };

        if transcribed.text.trim().is_empty() {
            // The provider answered and heard nothing. Not a failure, and not
            // worth pasting an empty string over the user's selection. Not
            // `NothingToTranscribe` either: the recording was sent (KNEG-576).
            tracing::info!(provider = transcribed.provider, "the transcript was empty");
            return Outcome::NothingHeard;
        }

        let raw = transcribed.text.clone();
        let cleaned = self.cleanup.clean(&transcribed.text).await;

        self.set_state(SessionState::Inserting);

        #[allow(clippy::cast_possible_wrap)]
        let duration = capture.duration_ms as i64;

        let entry = HistoryEntry {
            text: cleaned.clone(),
            raw_text: self.raw_for_history(&raw, &cleaned).await,
            provider: Some(transcribed.provider),
            model: transcribed.model,
            duration_ms: Some(duration),
            error: None,
            failed: false,
            cut_short,
        };
        let enabled = self.history.enabled().await;
        let staged = if enabled {
            self.history.stage_delivery(&entry).await
        } else {
            None
        };
        let insertion = match self.inserter.insert(&cleaned).await {
            Ok(result) => result,
            Err(err) => {
                let cause = match err {
                    DictationError::Insertion(cause) => cause,
                    _ => InsertionFailure::Destination,
                };
                tracing::warn!(?cause, "dictation insertion failed");
                return self
                    .fail(
                        cause.to_string(),
                        Some(duration),
                        Some((entry, enabled, staged)),
                    )
                    .await;
            }
        };
        let history_id = self.delivered(entry, enabled, staged).await;
        Outcome::Inserted {
            text: cleaned,
            clipboard_restored: insertion.clipboard_restored,
            history_id,
            cut_short,
        }
    }

    /// The pre-cleanup transcript, if it is worth keeping.
    ///
    /// Only when the user asked for it *and* cleanup actually changed something;
    /// storing an identical copy is pure duplication of user speech. The second
    /// half of that is why this is worth having at all: a row that carries a raw
    /// text is a row where cleanup demonstrably did something.
    async fn raw_for_history(&self, raw: &str, cleaned: &str) -> Option<String> {
        if raw == cleaned {
            return None;
        }
        self.history.keep_raw_text().await.then(|| raw.to_owned())
    }

    /// Confirm the staged row, or try one write if history was enabled but staging failed.
    async fn delivered(
        &self,
        entry: HistoryEntry,
        enabled: bool,
        staged: Option<i64>,
    ) -> Option<i64> {
        if let Some(id) = staged {
            self.history.finish_delivery(id, entry).await
        } else if enabled {
            self.write_history(entry).await
        } else {
            None
        }
    }

    async fn fail(
        &self,
        mut message: String,
        duration_ms: Option<i64>,
        recovered: Option<(HistoryEntry, bool, Option<i64>)>,
    ) -> Outcome {
        let (undelivered, history_id) = match recovered {
            Some((mut entry, enabled, staged)) => {
                let text = entry.text.clone();
                entry.failed = true;
                entry.error = Some(message.clone());
                message = entry.with_capture_notice(&message);
                (Some(text), self.delivered(entry, enabled, staged).await)
            }
            None => (
                None,
                self.write_history(HistoryEntry {
                    text: String::new(),
                    raw_text: None,
                    provider: None,
                    model: None,
                    duration_ms,
                    error: Some(message.clone()),
                    failed: true,
                    cut_short: None,
                })
                .await,
            ),
        };
        tracing::warn!(has_transcript = undelivered.is_some(), "dictation failed");
        let message = match (undelivered, history_id) {
            (Some(text), None) => {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let id = state.generation;
                state.pending.push_back((id, text, Some(message.clone())));
                format!("Couldn’t paste. {message} Open KnegisWhisper to copy your unsaved transcript before quitting.")
            }
            (Some(_), Some(_)) => {
                format!("Couldn’t paste. {message} Copy your transcript from Dictation history.")
            }
            (None, _) => message,
        };
        Outcome::Failed {
            at: self.state(),
            message,
            history_id,
        }
    }

    /// Write a history row if history is enabled.
    async fn write_history(&self, entry: HistoryEntry) -> Option<i64> {
        if !self.history.enabled().await {
            // Nothing is written "just in case". Disabling history means no row.
            return None;
        }
        self.history.record(entry).await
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    /* ------------------------------------------------------------ the fakes */

    #[derive(Default)]
    struct FakeRecorder {
        started: AtomicUsize,
        cancelled: AtomicUsize,
        capture: Mutex<Option<Capture>>,
        start_fails: bool,
        finish_fails: bool,
        finish_gate: Option<Arc<tokio::sync::Notify>>,
    }

    impl FakeRecorder {
        fn with(gate: GateDecision) -> Self {
            Self {
                capture: Mutex::new(Some(Capture {
                    wav: vec![1, 2, 3],
                    duration_ms: 1_500,
                    gate,
                    truncated: false,
                    microphone_lost: false,
                })),
                ..Default::default()
            }
        }
    }

    fn speech() -> GateDecision {
        GateDecision {
            skip: false,
            reason: GateReason::SpeechDetected,
            peak_rms: 0.2,
            peak_amplitude: 0.5,
            window_count: 30,
            speech_window_count: 25,
            max_consecutive_speech_windows: 20,
        }
    }

    fn silence() -> GateDecision {
        GateDecision {
            skip: true,
            reason: GateReason::Silence,
            peak_rms: 0.0001,
            peak_amplitude: 0.0002,
            window_count: 30,
            speech_window_count: 0,
            max_consecutive_speech_windows: 0,
        }
    }

    #[async_trait::async_trait]
    impl Recorder for FakeRecorder {
        async fn start(&self) -> Result<(), DictationError> {
            if self.start_fails {
                return Err(DictationError::Microphone("device busy".to_owned()));
            }
            self.started.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn finish(&self) -> Result<Capture, DictationError> {
            if let Some(gate) = &self.finish_gate {
                gate.notified().await;
            }
            if self.finish_fails {
                return Err(DictationError::Microphone("stream died".to_owned()));
            }
            self.capture
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| DictationError::Microphone("nothing recorded".to_owned()))
        }

        async fn cancel(&self) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[derive(Default)]
    struct FakeTranscriber {
        prepared: Mutex<Vec<Transport>>,
        routes: Mutex<Vec<Transport>>,
        calls: AtomicUsize,
        text: Mutex<String>,
        fails: AtomicBool,
        wavs: Mutex<Vec<Vec<u8>>>,
    }

    impl FakeTranscriber {
        fn failing() -> Self {
            Self {
                fails: AtomicBool::new(true),
                ..Default::default()
            }
        }

        fn recovers_saying(&self, text: &str) {
            *self.text.lock().unwrap() = text.to_owned();
            self.fails.store(false, Ordering::SeqCst);
        }

        fn saying(text: &str) -> Self {
            Self {
                text: Mutex::new(text.to_owned()),
                ..Default::default()
            }
        }
    }

    #[async_trait::async_trait]
    impl Transcriber for FakeTranscriber {
        fn prepare(&self, route: &Transport) {
            self.prepared.lock().unwrap().push(route.clone());
        }

        async fn transcribe(
            &self,
            transport: &Transport,
            wav: Vec<u8>,
        ) -> Result<Transcribed, DictationError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.routes.lock().unwrap().push(transport.clone());
            self.wavs.lock().unwrap().push(wav);
            if self.fails.load(Ordering::SeqCst) {
                return Err(DictationError::Transcription(
                    "provider returned 500".to_owned(),
                ));
            }
            Ok(Transcribed {
                text: self.text.lock().unwrap().clone(),
                provider: "openai".to_owned(),
                model: Some("whisper-1".to_owned()),
            })
        }
    }

    #[derive(Default)]
    struct FakeCleanup {
        uppercase: bool,
        prepared: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Cleanup for FakeCleanup {
        async fn clean(&self, text: &str) -> String {
            if self.uppercase {
                text.to_uppercase()
            } else {
                text.to_owned()
            }
        }

        fn prepare(&self) {
            self.prepared.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[derive(Default)]
    struct FakeInserter {
        inserted: Mutex<Vec<String>>,
        attempts: AtomicUsize,
        restored: bool,
        fails: bool,
    }

    #[async_trait::async_trait]
    impl Inserter for FakeInserter {
        async fn insert(&self, text: &str) -> Result<InsertionResult, DictationError> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            if self.fails {
                return Err(DictationError::Insertion(InsertionFailure::Destination));
            }
            self.inserted.lock().unwrap().push(text.to_owned());
            Ok(InsertionResult {
                clipboard_restored: self.restored,
            })
        }
    }

    #[derive(Default)]
    struct FakeHistory {
        on: AtomicBool,
        keep_raw: AtomicBool,
        fail_write: bool,
        rows: Mutex<Vec<HistoryEntry>>,
    }

    impl FakeHistory {
        fn enabled() -> Self {
            Self {
                on: AtomicBool::new(true),
                ..Default::default()
            }
        }
    }

    #[async_trait::async_trait]
    impl History for FakeHistory {
        async fn enabled(&self) -> bool {
            self.on.load(Ordering::SeqCst)
        }

        async fn keep_raw_text(&self) -> bool {
            self.keep_raw.load(Ordering::SeqCst)
        }

        async fn recover(&self, id: i64, entry: HistoryEntry) -> Option<i64> {
            let mut rows = self.rows.lock().unwrap();
            let row = rows.get_mut(usize::try_from(id - 1).unwrap())?;
            *row = entry;
            Some(id)
        }

        async fn record(&self, entry: HistoryEntry) -> Option<i64> {
            if self.fail_write {
                return None;
            }
            let mut rows = self.rows.lock().unwrap();
            rows.push(entry);
            Some(rows.len() as i64)
        }
    }

    #[derive(Default)]
    struct FakeSink {
        states: Mutex<Vec<SessionState>>,
    }

    impl StateSink for FakeSink {
        fn state_changed(&self, state: SessionState) {
            self.states.lock().unwrap().push(state);
        }
    }

    struct Harness {
        dictation: Dictation,
        recorder: Arc<FakeRecorder>,
        transcriber: Arc<FakeTranscriber>,
        inserter: Arc<FakeInserter>,
        history: Arc<FakeHistory>,
        sink: Arc<FakeSink>,
    }

    fn harness(
        recorder: FakeRecorder,
        transcriber: FakeTranscriber,
        inserter: FakeInserter,
        history: FakeHistory,
        cleanup: FakeCleanup,
        keep_raw: bool,
    ) -> Harness {
        let recorder = Arc::new(recorder);
        let transcriber = Arc::new(transcriber);
        let inserter = Arc::new(inserter);
        // Set on the sink now that keeping the raw text is the sink's business
        // rather than a value fixed when the session is built. The nineteen
        // callers of `harness` are unchanged, which is the point of putting it
        // here rather than in their argument lists.
        history.keep_raw.store(keep_raw, Ordering::SeqCst);
        let history = Arc::new(history);
        let sink = Arc::new(FakeSink::default());

        let dictation = Dictation::new(
            Arc::clone(&recorder) as Arc<dyn Recorder>,
            Arc::clone(&transcriber) as Arc<dyn Transcriber>,
            Arc::new(cleanup),
            Arc::clone(&inserter) as Arc<dyn Inserter>,
            Arc::clone(&history) as Arc<dyn History>,
            Arc::clone(&sink) as Arc<dyn StateSink>,
        );

        Harness {
            dictation,
            recorder,
            transcriber,
            inserter,
            history,
            sink,
        }
    }

    fn route() -> Transport {
        Transport::Local { languages: vec![] }
    }

    /// A [`History`] that answers nothing but `record`, to exercise the trait's
    /// default rather than `FakeHistory`'s override.
    #[derive(Default)]
    struct BareHistory {
        rows: Mutex<Vec<HistoryEntry>>,
    }

    #[async_trait::async_trait]
    impl History for BareHistory {
        async fn enabled(&self) -> bool {
            true
        }

        async fn record(&self, entry: HistoryEntry) -> Option<i64> {
            let mut rows = self.rows.lock().unwrap();
            rows.push(entry);
            Some(rows.len() as i64)
        }
    }

    /// KNEG-724: a local cleanup model has the length of the recording to load.
    #[tokio::test]
    async fn cleanup_is_told_when_a_recording_starts_and_only_then() {
        for (start_fails, expected) in [(false, 1), (true, 0)] {
            let prepared = Arc::new(AtomicUsize::new(0));
            let h = harness(
                FakeRecorder {
                    start_fails,
                    ..FakeRecorder::with(speech())
                },
                FakeTranscriber::default(),
                FakeInserter::default(),
                FakeHistory::enabled(),
                FakeCleanup {
                    prepared: Arc::clone(&prepared),
                    ..Default::default()
                },
                false,
            );
            assert_eq!(
                h.dictation.start_recording_on(route()).await.is_err(),
                start_fails
            );
            assert_eq!(prepared.load(Ordering::SeqCst), expected);
            let routes = h.transcriber.prepared.lock().unwrap().clone();
            assert_eq!(routes, if start_fails { vec![] } else { vec![route()] });
            if !start_fails {
                assert!(h.dictation.start_recording_on(route()).await.is_err());
                h.dictation.cancel().await;
                assert_eq!(*h.transcriber.prepared.lock().unwrap(), vec![route()]);
                assert_eq!(prepared.load(Ordering::SeqCst), expected);
            }
        }
    }

    /// KNEG-706: a provider that was down used to take the words with it.
    #[tokio::test]
    async fn a_recording_that_failed_is_kept_until_a_retry_transcribes_it() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::failing(),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup {
                uppercase: true,
                ..Default::default()
            },
            false,
        );
        h.dictation.start().await.unwrap();
        let failed = h.dictation.finish(&route()).await;
        assert!(matches!(failed, Outcome::Failed { .. }), "{failed:?}");
        let (id, length) = h.dictation.kept_recording(None).expect("kept");
        assert_eq!(length, 1_500);

        // Still down: still kept, and the session is usable again.
        assert!(h.dictation.retry(id, &route()).await.is_err());
        assert_eq!(h.dictation.kept_recording(None), Some((id, 1_500)));
        assert_eq!(h.dictation.state(), SessionState::Idle);

        // An empty answer is not a transcript, so it does not use it up.
        h.transcriber.recovers_saying("  ");
        assert_eq!(
            h.dictation.retry(id, &route()).await.unwrap(),
            Retried::NothingHeard
        );
        assert_eq!(h.dictation.kept_recording(None), Some((id, 1_500)));

        h.transcriber.recovers_saying("what was said");
        assert_eq!(
            h.dictation.retry(id, &route()).await.unwrap(),
            Retried::Transcribed
        );
        assert_eq!(h.dictation.kept_recording(None), None, "used up");
        assert_eq!(
            h.dictation.pending_paste(None),
            Some((id, "WHAT WAS SAID".to_owned(), None)),
            "cleaned up, and offered for copying"
        );
        assert!(
            h.inserter.inserted.lock().unwrap().is_empty(),
            "a retry never pastes into whatever has focus"
        );
        assert!(
            h.transcriber
                .wavs
                .lock()
                .unwrap()
                .iter()
                .all(|wav| *wav == [1, 2, 3]),
            "every try had the whole recording"
        );
        let rows = h.history.rows.lock().unwrap();
        assert_eq!(rows.len(), 1, "the failed row became the text's own");
        assert!(!rows[0].failed);
        assert_eq!(rows[0].text, "WHAT WAS SAID");
    }

    #[tokio::test]
    async fn kept_recordings_are_offered_oldest_first_and_discarded_by_name() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::failing(),
            FakeInserter::default(),
            FakeHistory::default(),
            FakeCleanup::default(),
            false,
        );
        for _ in 0..2 {
            h.dictation.start().await.unwrap();
            h.dictation.finish(&route()).await;
        }
        let (first, _) = h.dictation.kept_recording(None).unwrap();
        let (second, _) = h.dictation.kept_recording(Some(first)).unwrap();
        assert_ne!(first, second);
        // A stale window naming the first again cannot throw the second away.
        assert_eq!(
            h.dictation.kept_recording(Some(first)).map(|(id, _)| id),
            Some(second)
        );
        assert_eq!(h.dictation.kept_recording(Some(second)), None);
        assert!(matches!(
            h.dictation.retry(second, &route()).await,
            Err(DictationError::NotRecording)
        ));
    }

    #[tokio::test]
    async fn a_retry_waits_for_the_recording_in_progress() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::failing(),
            FakeInserter::default(),
            FakeHistory::default(),
            FakeCleanup::default(),
            false,
        );
        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        let (id, _) = h.dictation.kept_recording(None).unwrap();
        h.dictation.start().await.unwrap();
        assert!(matches!(
            h.dictation.retry(id, &route()).await,
            Err(DictationError::Busy)
        ));
        assert_eq!(h.dictation.state(), SessionState::Recording);
    }

    #[tokio::test]
    async fn a_dictation_that_worked_keeps_no_audio() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );
        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(h.dictation.kept_recording(None), None);
    }

    #[tokio::test]
    async fn a_history_that_does_not_answer_keeps_one_copy() {
        // The trait's default, and it must be the private one. An
        // implementation that forgets to answer should store one copy of what
        // someone said, not two -- a second copy of a person's speech is opted
        // into, never out of.
        let history = BareHistory::default();
        assert!(!history.keep_raw_text().await);
    }

    /* ------------------------------------------------------- the happy path */

    #[tokio::test]
    async fn overlapping_finishes_cannot_clear_a_later_recording_indicator() {
        let release = Arc::new(tokio::sync::Notify::new());
        let mut recorder = FakeRecorder::with(silence());
        recorder.finish_gate = Some(release.clone());
        let h = harness(
            recorder,
            FakeTranscriber::default(),
            FakeInserter::default(),
            FakeHistory::default(),
            FakeCleanup::default(),
            false,
        );
        let first = h.dictation.start_recording().await.unwrap();
        let route = route();
        let finish = h.dictation.finish(&route);
        tokio::pin!(finish);
        tokio::select! { biased; _ = &mut finish => panic!("fixture is paused"), _ = tokio::task::yield_now() => {} };
        assert!(matches!(
            h.dictation.finish(&route).await,
            Outcome::Failed { .. }
        ));
        assert!(h.dictation.start().await.is_err());
        assert_eq!(h.dictation.state(), SessionState::Recording);
        release.notify_one();
        assert!(matches!(finish.await, Outcome::NothingToTranscribe { .. }));
        let second = h.dictation.start_recording().await.unwrap();
        assert_ne!(first, second);
        assert!(matches!(
            h.dictation.finish_recording(first, &route).await,
            Outcome::Failed { .. }
        ));
        h.dictation.cancel_recording(Some(first)).await;
        assert_eq!(h.dictation.state(), SessionState::Recording);
        h.dictation.cancel().await;
        assert_eq!(h.recorder.cancelled.load(Ordering::SeqCst), 1);
        assert_eq!(h.dictation.state(), SessionState::Idle);
    }

    #[tokio::test]
    async fn a_dictation_records_transcribes_inserts_and_is_recorded() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello there"),
            FakeInserter {
                restored: true,
                ..Default::default()
            },
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        assert_eq!(h.dictation.state(), SessionState::Recording);

        let outcome = h.dictation.finish(&route()).await;

        match outcome {
            Outcome::Inserted {
                text,
                clipboard_restored,
                history_id,
                cut_short,
            } => {
                assert_eq!(text, "hello there");
                assert!(clipboard_restored);
                assert_eq!(history_id, Some(1));
                assert_eq!(cut_short, None);
            }
            other => panic!("expected Inserted, got {other:?}"),
        }

        assert_eq!(
            h.inserter.inserted.lock().unwrap().clone(),
            vec!["hello there"]
        );
        assert_eq!(h.dictation.state(), SessionState::Idle);
    }

    #[tokio::test]
    async fn a_dictation_cut_short_says_how_much_was_kept_in_its_result_and_history() {
        // KNEG-602: the cut was written only to the log.
        let recorder = FakeRecorder::with(speech());
        {
            let mut held = recorder.capture.lock().unwrap();
            let capture = held.as_mut().unwrap();
            capture.truncated = true;
            capture.duration_ms = 30 * 60 * 1000;
        }
        let h = harness(
            recorder,
            FakeTranscriber::saying("the first half hour"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );
        h.dictation.start().await.unwrap();
        match h.dictation.finish(&route()).await {
            Outcome::Inserted { cut_short, .. } => {
                assert_eq!(cut_short, Some(CutShort::Limit { minutes: 30 }))
            }
            other => panic!("expected Inserted, got {other:?}"),
        }
        let rows = h.history.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cut_short, Some(CutShort::Limit { minutes: 30 }));
        assert!(!rows[0].failed);
        assert_eq!(
            CutShort::Limit { minutes: 30 }.note(),
            "Only the first 30 minutes were kept."
        );
    }

    /// KNEG-708: a headset unplugged mid-dictation was only written to the log.
    #[tokio::test]
    async fn a_microphone_that_went_away_is_said_with_the_text_it_did_record() {
        let recorder = FakeRecorder::with(speech());
        recorder
            .capture
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .microphone_lost = true;
        let h = harness(
            recorder,
            FakeTranscriber::saying("the first half"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );
        h.dictation.start().await.unwrap();
        match h.dictation.finish(&route()).await {
            Outcome::Inserted {
                text, cut_short, ..
            } => {
                assert_eq!(text, "the first half");
                assert_eq!(cut_short, Some(CutShort::MicrophoneLost));
            }
            other => panic!("expected Inserted, got {other:?}"),
        }
        let rows = h.history.rows.lock().unwrap();
        assert_eq!(rows[0].cut_short, Some(CutShort::MicrophoneLost));
    }

    #[tokio::test]
    async fn silence_from_a_microphone_that_went_away_is_a_failure_not_a_quiet_room() {
        let recorder = FakeRecorder::with(speech());
        {
            let mut held = recorder.capture.lock().unwrap();
            let capture = held.as_mut().unwrap();
            capture.gate.skip = true;
            capture.microphone_lost = true;
        }
        let h = harness(
            recorder,
            FakeTranscriber::saying("never asked"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );
        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;
        assert!(
            matches!(
                outcome,
                Outcome::Failed {
                    at: SessionState::Recording,
                    ..
                }
            ),
            "{outcome:?}"
        );
        assert_eq!(h.transcriber.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_recording_keeps_its_start_destination_when_finished_with_a_different_route() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("fixture"),
            FakeInserter::default(),
            FakeHistory::default(),
            FakeCleanup::default(),
            false,
        );
        let original = route();
        let changed = Transport::HttpBatch {
            provider: "self-hosted".into(),
            endpoint: "https://fixture.invalid".into(),
            model: "fixture".into(),
            language: None,
            auth: kw_transcription_core::route::Auth::none(),
            max_upload_bytes: None,
        };
        let id = h
            .dictation
            .start_recording_on(original.clone())
            .await
            .unwrap();
        h.dictation.finish_recording(id, &changed).await;
        assert_eq!(*h.transcriber.routes.lock().unwrap(), vec![original]);
    }

    #[tokio::test]
    async fn the_state_sequence_is_what_the_overlay_expects() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hi"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;

        assert_eq!(
            h.sink.states.lock().unwrap().clone(),
            vec![
                SessionState::Recording,
                SessionState::Transcribing,
                SessionState::Inserting,
                SessionState::Idle,
            ]
        );
    }

    /* ------------------------------------------------------------- the gate */

    #[tokio::test]
    async fn a_silent_recording_never_reaches_the_provider() {
        // Silence costs money and comes back as a hallucinated transcript.
        let h = harness(
            FakeRecorder::with(silence()),
            FakeTranscriber::saying("should never be called"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;

        assert_eq!(
            outcome,
            Outcome::NothingToTranscribe {
                reason: GateReason::Silence
            }
        );
        assert_eq!(
            h.transcriber.calls.load(Ordering::SeqCst),
            0,
            "the transcriber must not have been called"
        );
        assert!(h.inserter.inserted.lock().unwrap().is_empty());
        // Nothing happened, so nothing is recorded.
        assert!(h.history.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_gate_that_could_not_measure_still_transcribes() {
        // Fails open: the analyser stalling must not discard a real dictation.
        let unavailable = GateDecision {
            skip: false,
            reason: GateReason::Unavailable,
            peak_rms: 0.0,
            peak_amplitude: 0.0,
            window_count: 0,
            speech_window_count: 0,
            max_consecutive_speech_windows: 0,
        };

        let h = harness(
            FakeRecorder::with(unavailable),
            FakeTranscriber::saying("recovered"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(h.transcriber.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_empty_transcript_does_not_paste_over_the_users_selection() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("   "),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;

        assert!(matches!(outcome, Outcome::NothingHeard));
        assert!(
            h.inserter.inserted.lock().unwrap().is_empty(),
            "pasting an empty string would wipe a selection"
        );
    }

    /* ---------------------------------------------------------------- history */

    #[tokio::test]
    async fn disabling_history_writes_nothing_at_all() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("private"),
            FakeInserter::default(),
            FakeHistory::default(), // off
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;

        match outcome {
            Outcome::Inserted { history_id, .. } => assert_eq!(history_id, None),
            other => panic!("{other:?}"),
        }
        assert!(h.history.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_failure_is_still_recorded_so_the_user_can_see_why() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::failing(),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;

        match outcome {
            Outcome::Failed {
                at: SessionState::Transcribing,
                message,
                history_id,
            } => {
                assert!(message.contains("500"));
                assert_eq!(history_id, Some(1));
            }
            other => panic!("{other:?}"),
        }

        let rows = h.history.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].failed);
        assert!(rows[0].error.is_some());
    }

    #[tokio::test]
    async fn a_failed_paste_without_a_row_is_recoverable_until_explicit_dismissal() {
        for history in [
            FakeHistory::default(),
            FakeHistory {
                fail_write: true,
                ..FakeHistory::enabled()
            },
        ] {
            let h = harness(
                FakeRecorder::with(speech()),
                FakeTranscriber::saying("private sentence"),
                FakeInserter {
                    fails: true,
                    ..Default::default()
                },
                history,
                FakeCleanup {
                    uppercase: true,
                    ..Default::default()
                },
                true,
            );
            h.dictation.start().await.unwrap();
            let outcome = h.dictation.finish(&route()).await;
            assert!(matches!(
                outcome,
                Outcome::Failed {
                    history_id: None,
                    ..
                }
            ));
            assert!(!format!("{outcome:?}").contains("PRIVATE SENTENCE"));
            assert!(
                matches!(&outcome, Outcome::Failed {message, ..} if message.contains("partial insertion") && !message.contains("history"))
            );
            assert!(h.history.rows.lock().unwrap().is_empty());
            let (id, text, warning) = h.dictation.pending_paste(None).unwrap();
            assert_eq!(text, "PRIVATE SENTENCE");
            assert!(warning.as_deref().unwrap().contains("partial insertion"));
            assert_eq!(
                h.dictation.pending_paste(Some(id + 1)),
                Some((id, text, warning))
            );
            assert!(h.dictation.pending_paste(Some(id)).is_none());
            assert!(h.dictation.pending_paste(None).is_none());
        }
    }

    fn interrupted_recorder(why: CutShort) -> FakeRecorder {
        let recorder = FakeRecorder::with(speech());
        {
            let mut held = recorder.capture.lock().unwrap();
            let capture = held.as_mut().unwrap();
            match why {
                CutShort::MicrophoneLost => capture.microphone_lost = true,
                CutShort::Limit { minutes } => {
                    capture.truncated = true;
                    capture.duration_ms = u64::from(minutes) * 60_000;
                }
            }
        }
        recorder
    }

    #[tokio::test]
    async fn retrying_an_interrupted_recording_preserves_the_warning_without_pasting() {
        for why in [CutShort::MicrophoneLost, CutShort::Limit { minutes: 30 }] {
            let h = harness(
                interrupted_recorder(why),
                FakeTranscriber::failing(),
                FakeInserter::default(),
                FakeHistory::enabled(),
                FakeCleanup::default(),
                false,
            );
            h.dictation.start().await.unwrap();
            assert!(matches!(
                h.dictation.finish(&route()).await,
                Outcome::Failed { .. }
            ));
            let (id, _) = h.dictation.kept_recording(None).unwrap();
            h.transcriber.recovers_saying("private words");
            assert_eq!(
                h.dictation.retry(id, &route()).await.unwrap(),
                Retried::Transcribed
            );
            assert_eq!(
                h.dictation.pending_paste(None),
                Some((id, "private words".to_owned(), Some(why.note())))
            );
            assert_eq!(h.inserter.attempts.load(Ordering::SeqCst), 0);
            let rows = h.history.rows.lock().unwrap();
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].failed);
            assert_eq!(rows[0].cut_short, Some(why));
        }
    }

    #[tokio::test]
    async fn interrupted_capture_survives_paste_and_history_outcomes() {
        for why in [CutShort::MicrophoneLost, CutShort::Limit { minutes: 30 }] {
            for fails in [false, true] {
                for (history, saved) in [
                    (FakeHistory::enabled(), true),
                    (FakeHistory::default(), false),
                    (
                        FakeHistory {
                            fail_write: true,
                            ..FakeHistory::enabled()
                        },
                        false,
                    ),
                ] {
                    let h = harness(
                        interrupted_recorder(why),
                        FakeTranscriber::saying("private words"),
                        FakeInserter {
                            fails,
                            ..Default::default()
                        },
                        history,
                        FakeCleanup::default(),
                        false,
                    );
                    h.dictation.start().await.unwrap();
                    let result = h.dictation.finish(&route()).await;
                    match result {
                        Outcome::Failed {
                            message,
                            history_id,
                            ..
                        } if fails => {
                            assert_eq!(history_id.is_some(), saved);
                            assert!(message.contains(&why.note()));
                            assert!(message.contains("partial insertion"));
                            assert!(!message.contains("private words"));
                        }
                        Outcome::Inserted {
                            cut_short,
                            history_id,
                            ..
                        } if !fails => {
                            assert_eq!(cut_short, Some(why));
                            assert_eq!(history_id.is_some(), saved);
                        }
                        other => panic!("{other:?}"),
                    }
                    assert_eq!(h.inserter.attempts.load(Ordering::SeqCst), 1);
                    let pending = h.dictation.pending_paste(None);
                    assert_eq!(pending.is_some(), fails && !saved);
                    if let Some((_, text, warning)) = pending {
                        assert_eq!(text, "private words");
                        let warning = warning.unwrap();
                        assert!(warning.contains(&why.note()));
                        assert!(warning.contains("partial insertion"));
                    }
                    let rows = h.history.rows.lock().unwrap();
                    assert_eq!(rows.len(), usize::from(saved));
                    if let Some(row) = rows.first() {
                        assert_eq!(row.text, "private words");
                        assert_eq!(row.cut_short, Some(why));
                        assert_eq!(row.failed, fails);
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn a_failed_paste_keeps_the_transcript_in_history() {
        // The text exists and only the paste failed, so the user must be able to
        // recover what they said rather than losing it.
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("important sentence"),
            FakeInserter {
                fails: true,
                ..Default::default()
            },
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        let outcome = h.dictation.finish(&route()).await;
        assert!(matches!(outcome, Outcome::Failed { .. }));

        assert!(h.dictation.pending_paste(None).is_none());
        let rows = h.history.rows.lock().unwrap();
        assert_eq!(
            rows[0].text, "important sentence",
            "the transcript must survive"
        );
        assert!(rows[0].failed);
    }

    #[tokio::test]
    async fn the_raw_transcript_is_kept_only_when_asked_for_and_only_if_it_differs() {
        // Keeping an identical copy is pure duplication of user speech.
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup {
                uppercase: true,
                ..Default::default()
            },
            true,
        );
        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(
            h.history.rows.lock().unwrap()[0].raw_text.as_deref(),
            Some("hello")
        );

        // Cleanup changed nothing: no raw copy.
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            true,
        );
        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(h.history.rows.lock().unwrap()[0].raw_text, None);

        // Not asked for: no raw copy even though cleanup changed it.
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup {
                uppercase: true,
                ..Default::default()
            },
            false,
        );
        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(h.history.rows.lock().unwrap()[0].raw_text, None);
    }

    /* -------------------------------------------------------------- cleanup */

    #[tokio::test]
    async fn the_cleaned_text_is_what_gets_inserted() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("hello there"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup {
                uppercase: true,
                ..Default::default()
            },
            false,
        );

        h.dictation.start().await.unwrap();
        h.dictation.finish(&route()).await;
        assert_eq!(
            h.inserter.inserted.lock().unwrap().clone(),
            vec!["HELLO THERE"]
        );
    }

    /* ------------------------------------------------------- state discipline */

    #[tokio::test]
    async fn a_second_start_while_recording_is_refused() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("x"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        assert!(matches!(
            h.dictation.start().await,
            Err(DictationError::Busy)
        ));
        assert_eq!(h.recorder.started.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_microphone_start_leaves_the_session_idle() {
        // Otherwise the overlay shows "recording" over a microphone that never
        // opened, and the hotkey is dead until restart.
        let h = harness(
            FakeRecorder {
                start_fails: true,
                ..Default::default()
            },
            FakeTranscriber::default(),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        assert!(h.dictation.start().await.is_err());
        assert_eq!(h.dictation.state(), SessionState::Idle);
        assert!(
            h.sink.states.lock().unwrap().is_empty(),
            "no state was announced"
        );
    }

    #[tokio::test]
    async fn every_failure_path_returns_to_idle() {
        // The session must never wedge; a wedged session is a dead hotkey.
        for (recorder, transcriber, inserter) in [
            (
                FakeRecorder {
                    finish_fails: true,
                    ..Default::default()
                },
                FakeTranscriber::default(),
                FakeInserter::default(),
            ),
            (
                FakeRecorder::with(speech()),
                FakeTranscriber::failing(),
                FakeInserter::default(),
            ),
            (
                FakeRecorder::with(speech()),
                FakeTranscriber::saying("x"),
                FakeInserter {
                    fails: true,
                    ..Default::default()
                },
            ),
        ] {
            let h = harness(
                recorder,
                transcriber,
                inserter,
                FakeHistory::enabled(),
                FakeCleanup::default(),
                false,
            );
            h.dictation.start().await.unwrap();
            h.dictation.finish(&route()).await;
            assert_eq!(h.dictation.state(), SessionState::Idle);
        }
    }

    #[tokio::test]
    async fn finishing_when_not_recording_is_an_error_not_a_transcription() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("x"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        let outcome = h.dictation.finish(&route()).await;
        assert!(matches!(outcome, Outcome::Failed { .. }));
        assert_eq!(h.transcriber.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn cancelling_closes_the_microphone_and_transcribes_nothing() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::saying("never sent"),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );

        h.dictation.start().await.unwrap();
        assert_eq!(h.dictation.cancel().await, Outcome::Cancelled);

        assert_eq!(h.recorder.cancelled.load(Ordering::SeqCst), 1);
        assert_eq!(h.transcriber.calls.load(Ordering::SeqCst), 0);
        assert_eq!(h.dictation.state(), SessionState::Idle);
        assert!(h.history.rows.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancelling_when_idle_is_harmless() {
        let h = harness(
            FakeRecorder::with(speech()),
            FakeTranscriber::default(),
            FakeInserter::default(),
            FakeHistory::enabled(),
            FakeCleanup::default(),
            false,
        );
        assert_eq!(h.dictation.cancel().await, Outcome::Cancelled);
        assert_eq!(h.recorder.cancelled.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn only_the_recording_state_has_the_microphone_open() {
        assert!(SessionState::Recording.is_recording());
        for state in [
            SessionState::Idle,
            SessionState::Transcribing,
            SessionState::Inserting,
        ] {
            assert!(!state.is_recording(), "{state:?}");
        }

        assert!(!SessionState::Idle.is_busy());
        assert!(SessionState::Recording.is_busy());
        assert!(SessionState::Transcribing.is_busy());
    }
}
