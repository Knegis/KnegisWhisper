//! Real implementations of the six seams `kw_app_core::dictation` defines.
//!
//! The state machine in that crate is complete and tested against fakes. This is
//! the other half: the concrete microphone, provider, clipboard, and database
//! behind each trait. Nothing here contains sequence logic — if a decision about
//! *order* ends up in this file, it belongs in `app-core` where it can be tested
//! without a microphone.
//!
//! ## Why the microphone gets a thread
//!
//! `cpal::Stream` is not `Send`: on Windows it holds COM objects bound to the
//! thread that created them. The `Recorder` trait is `Send + Sync`, as it has to
//! be to live in Tauri's managed state. So [`MicRecorder`] owns a plain OS thread
//! that holds the stream and takes commands over a channel, and the trait seam is
//! what makes that invisible to everything upstream of it.
//!
//! That is the seam earning its place rather than a workaround: the state machine
//! never learns that the microphone is thread-bound, and the thread never learns
//! what a dictation is.

use std::sync::{mpsc, Arc, RwLock};
use ts_rs::TS;

use kw_app_core::dictation::{
    Capture, Cleanup, DictationError, History, HistoryEntry, Inserter, InsertionFailure,
    InsertionResult, Recorder, SessionState, StateSink, Transcribed, Transcriber,
};
use kw_network_policy::NetworkPolicy;
use kw_platform::insertion::{SystemClipboard, TextInserter};
use kw_security::CredentialStore;
use kw_storage::{transcriptions, Db};
use kw_transcription_core::local::{LocalTranscriber, WhisperServer};
use kw_transcription_core::{Executor, Transport};
use tauri::{AppHandle, Emitter as _, Manager as _};

/// The event the frontend listens to for dictation state.
pub const STATE_EVENT: &str = "dictation-state";

/// The event a finished dictation is reported on.
pub const OUTCOME_EVENT: &str = "dictation-outcome";

/// What the floating microphone is told of a dictation cut short: the minutes
/// kept, and never the text (KNEG-602).
pub const OVERLAY_NOTICE_EVENT: &str = "overlay-dictation-notice";

/* ------------------------------------------------------------------ recorder */

/// What the microphone thread is asked to do.
enum MicCommand {
    /// Answered with the new capture's level, for the meter (KNEG-371).
    Start {
        device: Option<String>,
        reply: tokio::sync::oneshot::Sender<Result<kw_audio_core::LevelReader, String>>,
    },
    Finish {
        reply: tokio::sync::oneshot::Sender<Result<kw_audio_core::Recording, String>>,
    },
    Cancel {
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
}

/// Hands a started recording's level to whatever shows it.
type OnLevel = Box<dyn Fn(kw_audio_core::LevelReader) + Send + Sync>;

/// Records from the microphone on a dedicated thread.
pub struct MicRecorder {
    commands: mpsc::Sender<MicCommand>,
    /// The input device the user chose, or `None` for the system default.
    device: RwLock<Option<String>>,
    /// Given each recording's level as it starts (KNEG-371). `build` points
    /// it at the Dictation page's meter and the overlay's.
    on_level: Option<OnLevel>,
}

impl std::fmt::Debug for MicRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicRecorder").finish_non_exhaustive()
    }
}

impl MicRecorder {
    /// Start the microphone thread. It lives as long as the application.
    #[must_use]
    pub fn spawn() -> Self {
        Self::spawn_with(
            crate::capture_interlock::CaptureInterlock::shared(),
            |device| kw_audio_core::Capture::start(device).map_err(|error| error.to_string()),
        )
    }

    fn spawn_with(
        gate: Arc<crate::capture_interlock::CaptureInterlock>,
        start: impl FnMut(Option<&str>) -> Result<kw_audio_core::Capture, String> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<MicCommand>();

        std::thread::Builder::new()
            .name("kw-microphone".to_owned())
            .spawn(move || Self::serve(rx, gate, start))
            // A thread we cannot start means dictation cannot work, but it must
            // not stop the application launching: the settings screen is how the
            // user would find out why.
            .map_or_else(
                |err| tracing::error!(error = %err, "could not start the microphone thread"),
                |_| (),
            );

        Self {
            commands: tx,
            device: RwLock::new(None),
            on_level: None,
        }
    }

    /// Give each recording's level to `on_level` as it starts.
    ///
    /// The reader answers `None` once that recording is finished or
    /// cancelled, so whatever it is handed to needs no stop of its own.
    #[must_use]
    pub fn with_on_level(
        mut self,
        on_level: impl Fn(kw_audio_core::LevelReader) + Send + Sync + 'static,
    ) -> Self {
        self.on_level = Some(Box::new(on_level));
        self
    }

    /// Choose the input device. Takes effect on the next recording.
    pub fn set_device(&self, device: Option<String>) {
        if let Ok(mut held) = self.device.write() {
            *held = device;
        }
    }

    pub(crate) fn preferred_device(&self) -> Option<String> {
        self.device.read().ok().and_then(|held| held.clone())
    }

    /// The thread body. Owns the `cpal::Stream` for its whole life.
    fn serve(
        rx: mpsc::Receiver<MicCommand>,
        gate: Arc<crate::capture_interlock::CaptureInterlock>,
        mut start: impl FnMut(Option<&str>) -> Result<kw_audio_core::Capture, String>,
    ) {
        let mut active: Option<kw_audio_core::Capture> = None;
        let mut _microphone_use = None;

        while let Ok(command) = rx.recv() {
            match command {
                MicCommand::Start { device, reply } => {
                    // Dropping any previous capture stops that stream first, so
                    // two starts in a row cannot leave the microphone open.
                    active = None;
                    _microphone_use = None;
                    let lease = match gate.recording() {
                        Ok(lease) => lease,
                        Err(error) => {
                            let _ = reply.send(Err(error));
                            continue;
                        }
                    };
                    let started = start(device.as_deref());
                    let answer = match started {
                        Ok(capture) => {
                            let level = capture.level();
                            active = Some(capture);
                            _microphone_use = Some(lease);
                            Ok(level)
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    if reply.send(answer).is_err() {
                        active = None;
                        _microphone_use = None;
                    }
                }

                MicCommand::Finish { reply } => {
                    let answer = active.take().map_or_else(
                        || Err("the microphone was not open".to_owned()),
                        |capture| Ok(capture.finish()),
                    );
                    _microphone_use = None;
                    let _ = reply.send(answer);
                }

                MicCommand::Cancel { reply } => {
                    // Drop stops the stream, which is what closes the operating
                    // system's own recording indicator.
                    active = None;
                    _microphone_use = None;
                    let _ = reply.send(Ok(()));
                }
            }
        }
    }

    async fn ask<T>(
        &self,
        make: impl FnOnce(tokio::sync::oneshot::Sender<Result<T, String>>) -> MicCommand,
    ) -> Result<T, String> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.commands
            .send(make(reply_tx))
            .map_err(|_| "the microphone thread is not running".to_owned())?;
        reply_rx
            .await
            .map_err(|_| "the microphone thread stopped without answering".to_owned())?
    }
}

#[async_trait::async_trait]
impl Recorder for MicRecorder {
    async fn start(&self) -> Result<(), DictationError> {
        let device = self.preferred_device();
        let level = self
            .ask(|reply| MicCommand::Start { device, reply })
            .await
            .map_err(DictationError::Microphone)?;
        if let Some(on_level) = &self.on_level {
            on_level(level);
        }
        Ok(())
    }

    async fn finish(&self) -> Result<Capture, DictationError> {
        let recording = self
            .ask(|reply| MicCommand::Finish { reply })
            .await
            .map_err(DictationError::Microphone)?;

        // `Recording` already carries the encoded WAV, the gate decision, and
        // the truncation flag, so this is a field copy rather than a conversion.
        Ok(Capture {
            wav: recording.wav,
            duration_ms: recording.duration_ms,
            gate: recording.gate,
            truncated: recording.truncated,
        })
    }

    async fn cancel(&self) {
        let _ = self.ask(|reply| MicCommand::Cancel { reply }).await;
    }
}

/* --------------------------------------------------------------- transcriber */

/// Where the local model server is listening, when one is running.
///
/// Shared with the commands that start and stop it, so a dictation started a
/// moment after the server came up sees it.
pub type LocalPort = Arc<RwLock<Option<u16>>>;

/// Executes a resolved route.
pub struct RouteTranscriber {
    db: Option<Db>,
    policy: NetworkPolicy,
    credentials: Arc<dyn CredentialStore>,
    local_port: LocalPort,
    local_model: Arc<RwLock<Option<String>>>,
    local_sherpa: crate::local_asr::Selection,
    /// How to start the whisper server again when the recorded one has gone.
    ///
    /// Not `Option`: a build that forgets to supply it is a build where a lost
    /// server silently stays lost, which is the defect this field exists to fix.
    /// Making it required means forgetting is a compile error instead.
    revive: Arc<dyn crate::local_model::Revive>,
    /// What a dictation holds while its request is with the whisper server, so
    /// a model change is refused rather than stopping the server under it
    /// (KNEG-414). See `local_model::ServerUsers`.
    users: crate::local_model::ServerUsers,
}

impl std::fmt::Debug for RouteTranscriber {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteTranscriber").finish_non_exhaustive()
    }
}

impl RouteTranscriber {
    #[must_use]
    pub const fn new(
        policy: NetworkPolicy,
        credentials: Arc<dyn CredentialStore>,
        local_port: LocalPort,
        local_model: Arc<RwLock<Option<String>>>,
        local_sherpa: crate::local_asr::Selection,
        revive: Arc<dyn crate::local_model::Revive>,
        users: crate::local_model::ServerUsers,
    ) -> Self {
        Self {
            policy,
            credentials,
            local_port,
            local_model,
            local_sherpa,
            revive,
            users,
            db: None,
        }
    }

    pub fn with_db(mut self, db: Db) -> Self {
        self.db = Some(db);
        self
    }

    /// The whisper server to send audio to, starting a new one if the
    /// recorded server has gone.
    ///
    /// Called only for [`Transport::Local`]. The health check is a loopback
    /// round trip and the recovery starts a process, and someone dictating to a
    /// cloud provider should pay for neither.
    ///
    /// With the dictation's use of the server, which the caller holds until the
    /// answer is back (KNEG-414). Taken before the port is read: a model change
    /// that is running is waited for, so the port is the new model's, and none
    /// can begin until this dictation is done.
    async fn whisper_server(
        &self,
    ) -> Result<(WhisperServer, crate::local_model::ServerUse), String> {
        let using = self
            .users
            .begin(crate::local_model::ServerUser::Dictation)
            .await;
        let recorded = self.local_port.read().ok().and_then(|held| *held);
        let port = crate::local_model::ensure_whisper(&self.policy, recorded, self.revive.as_ref())
            .await?;

        let model = self.local_model.read().ok().and_then(|held| held.clone());
        Ok((WhisperServer::new(self.policy.clone(), port, model), using))
    }
}

/// Which local engine a `Transport::Local` request should go to.
///
/// One engine, chosen by one rule: a selected sherpa model wins, otherwise the
/// whisper server if it is running, otherwise nothing. A sherpa model that is
/// selected but cannot be built is an error rather than a quiet fall through to
/// whisper -- audio going somewhere the screen did not name is the failure this
/// ordering exists to prevent.
///
/// **`pub(crate)` since 2026-09-01, because a second caller needed the same
/// rule and had been getting a different one.** `meeting.rs`'s whole-recording
/// pass asked `WhisperServer` directly, so on a machine where a sherpa model was
/// selected -- the documented "one local engine" state, and the one this
/// project ships people into -- the pass failed with "the local model server is
/// not running" and every meeting fell back to its live partials. Reusing this
/// is the fix; a second copy of the rule would have been the bug again.
pub(crate) fn local_engine(
    sherpa: &crate::local_asr::Selection,
    whisper: Option<WhisperServer>,
) -> Result<Option<Box<dyn LocalTranscriber>>, String> {
    match crate::local_asr::resolve(sherpa) {
        Some(Ok(offline)) => Ok(Some(Box::new(offline))),
        Some(Err(reason)) => Err(reason),
        None => Ok(whisper.map(|w| Box::new(w) as Box<dyn LocalTranscriber>)),
    }
}

#[async_trait::async_trait]
impl Transcriber for RouteTranscriber {
    async fn transcribe(
        &self,
        transport: &Transport,
        wav: Vec<u8>,
    ) -> Result<Transcribed, DictationError> {
        let executor = Executor::new(&self.policy, self.credentials.as_ref());

        // Resolved only for a local route. The executor consults the local
        // engine in its `Transport::Local` arm and nowhere else, so building one
        // for a dictation bound for a provider bought nothing and cost two
        // things: a loopback health check on every cloud dictation, and — worse
        // — a *cloud* dictation failing outright when a sherpa model was
        // selected but could not be built, because that error was raised before
        // anything looked at the transport.
        //
        // Attached only when an engine is actually available. Without that the
        // executor answers `LocalNotAvailable`, which is the honest state — a
        // local route with no server is not something to paper over.
        //
        // `_using` is the dictation's use of the whisper server. It is bound
        // here, in the function's own scope, because the request is sent
        // below: bound inside the arm it would end before the request did, and
        // a model change could stop the server under it (KNEG-414).
        let (local, _using) = match transport {
            Transport::Local { .. } => {
                let (whisper, using) = if crate::local_asr::resolve(&self.local_sherpa).is_some() {
                    (None, None)
                } else {
                    let (server, using) = self
                        .whisper_server()
                        .await
                        .map_err(DictationError::Transcription)?;
                    (Some(server), Some(using))
                };
                (
                    local_engine(&self.local_sherpa, whisper)
                        .map_err(DictationError::Transcription)?,
                    using,
                )
            }
            _ => (None, None),
        };
        let executor = match &local {
            Some(engine) => executor.with_local(engine.as_ref()),
            None => executor,
        };

        let prompt = if matches!(transport, Transport::Local { .. })
            && crate::local_asr::resolve(&self.local_sherpa).is_none()
        {
            let words = match &self.db {
                Some(db) => kw_storage::dictionary::words(db.pool())
                    .await
                    .map_err(|e| DictationError::Transcription(e.to_string()))?,
                None => Vec::new(),
            };
            kw_transcription_core::vocabulary::prepare("whisper", None, &words).prompt()
        } else {
            None
        };
        let transcript = match executor
            .with_local_prompt(prompt.as_deref())
            .transcribe(transport, wav)
            .await
        {
            Ok(transcript) => transcript,
            // The local model answered and heard no words. That is an empty
            // transcript, which the session reports as "nothing was heard",
            // not a failed dictation with a history row (KNEG-576).
            Err(kw_transcription_core::executor::TranscriptionError::LocalEmpty) => {
                return Ok(Transcribed {
                    text: String::new(),
                    provider: "local".to_owned(),
                    model: None,
                });
            }
            Err(err) => return Err(DictationError::Transcription(err.to_string())),
        };

        Ok(Transcribed {
            text: transcript.text,
            provider: transcript.provider,
            model: transcript.model,
        })
    }
}

/* ------------------------------------------------------------------ cleanup */

/// Tidies a transcript with a reasoning model, when the user has asked for it.
///
/// Holds the policy and the credential store rather than a `Chat`, because
/// `Chat` borrows both and is a two-reference `const fn` to build — cheaper to
/// construct per call than to keep a self-referential struct alive.
pub struct ModelCleanup {
    policy: NetworkPolicy,
    credentials: Arc<dyn CredentialStore>,
    /// Set while cleanup is switched on; holds the route and model to use.
    configured: Arc<RwLock<Option<(kw_reasoning_core::ChatRoute, String)>>>,
    /// Where a local model is listening, if one is.
    ///
    /// Reading it is also what tells the idle timer the server is wanted, so
    /// cleanup running every minute keeps it alive and cleanup switched off
    /// lets it stop.
    local: crate::local_llm::LocalEndpoint,
}

impl std::fmt::Debug for ModelCleanup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelCleanup").finish_non_exhaustive()
    }
}

impl ModelCleanup {
    #[must_use]
    pub const fn new(
        policy: NetworkPolicy,
        credentials: Arc<dyn CredentialStore>,
        configured: Arc<RwLock<Option<(kw_reasoning_core::ChatRoute, String)>>>,
        local: crate::local_llm::LocalEndpoint,
    ) -> Self {
        Self {
            policy,
            credentials,
            configured,
            local,
        }
    }
}

#[async_trait::async_trait]
impl Cleanup for ModelCleanup {
    async fn clean(&self, text: &str) -> String {
        let Some((route, model)) = self.configured.read().ok().and_then(|held| held.clone()) else {
            // Off. The raw transcript is the answer, not a failure.
            return text.to_owned();
        };

        let Ok(registry) = kw_provider_registry::registry() else {
            return text.to_owned();
        };

        let _local_lease = if matches!(route, kw_reasoning_core::ChatRoute::Local) {
            Some(self.local.requests.lock().await)
        } else {
            None
        };

        // Read on every route, because the read is how a use is recorded, but
        // only the local route is handed the server and its key.
        let local = self.local.server();
        let local = local.filter(|_| matches!(route, kw_reasoning_core::ChatRoute::Local));

        // `Chat::cleanup` is already infallible by contract: it returns the
        // original on any failure, because a cleanup that errors must not lose
        // the transcript.
        kw_reasoning_core::Chat::new(&self.policy, self.credentials.as_ref())
            .with_local_server(local)
            .cleanup(registry, &route, &model, text)
            .await
    }
}

/* ----------------------------------------------------------------- inserter */

/// Puts text at the cursor by borrowing the clipboard.
#[derive(Debug)]
pub struct ClipboardInserter {
    inserter:
        Option<TextInserter<SystemClipboard, Box<dyn kw_platform::insertion::PasteKeystroke>>>,
}

impl ClipboardInserter {
    /// Build one, or `None` where this platform has no synthetic paste.
    ///
    /// `None` rather than a no-op: a caller that gets it must tell the user text
    /// insertion will not work here, instead of pasting into the void.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inserter: kw_platform::paste_keystroke().map(|keystroke| {
                TextInserter::new(
                    SystemClipboard,
                    keystroke,
                    kw_platform::insertion::restore_delay(),
                )
            }),
        }
    }

    /// Whether text insertion is possible on this platform at all.
    #[must_use]
    pub const fn is_supported(&self) -> bool {
        self.inserter.is_some()
    }
}

impl Default for ClipboardInserter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Inserter for ClipboardInserter {
    async fn insert(&self, text: &str) -> Result<InsertionResult, DictationError> {
        let Some(inserter) = &self.inserter else {
            return Err(DictationError::Insertion(InsertionFailure::Unsupported));
        };

        let insertion = inserter.insert(text).await.map_err(|err| {
            DictationError::Insertion(match err {
                kw_platform::PlatformError::Clipboard(_) => InsertionFailure::Clipboard,
                kw_platform::PlatformError::PreserveImage
                | kw_platform::PlatformError::DirectInputUnavailable => {
                    InsertionFailure::PreservedImage
                }
                kw_platform::PlatformError::Unsupported(_) => InsertionFailure::Unsupported,
                _ => InsertionFailure::Destination,
            })
        })?;

        Ok(InsertionResult {
            clipboard_restored: matches!(
                insertion.clipboard,
                kw_platform::insertion::ClipboardRestore::Restored
                    | kw_platform::insertion::ClipboardRestore::NothingToRestore
            ),
        })
    }
}

/* ------------------------------------------------------------------ history */

/// Writes history rows, when history is switched on.
#[derive(Debug)]
pub struct DbHistory {
    db: Db,
}

/// The settings key that switches history off.
///
/// On by default, and read per dictation by [`DbHistory::enabled`], so switching
/// it off stops the next thing said from being written down rather than taking
/// effect after a relaunch.
///
/// **Switching it off writes nothing new and removes nothing.** Rows already in
/// the table stay until `history_clear` deletes them. The distinction matters
/// because the two controls sit next to each other on the Dictation screen and
/// sound alike; the screen says which is which, and so does this.
///
/// Until 2026-08-31 nothing could set this key. The gate was honoured on every
/// write and the only way past it was to edit SQLite by hand -- the third
/// instance of the same pattern in this repo, after the four hotkeys that
/// registered and dispatched nowhere and `keep_raw_text` below.
pub const HISTORY_ENABLED_KEY: &str = "history.enabled";

/// The settings key that keeps the pre-cleanup transcript.
///
/// Off by default: it stores a second copy of what someone said, and the point
/// of cleanup is that the tidy version is the one wanted. Switched on, a history
/// row that carries a raw text is proof cleanup changed something -- which is
/// the question a bench check on 2026-08-28 needed a second transcriber to
/// answer, because this setting existed in `kw_app_core` and had no way in.
pub const KEEP_RAW_TEXT_KEY: &str = "history.keepRawText";

impl DbHistory {
    #[must_use]
    pub const fn new(db: Db) -> Self {
        Self { db }
    }
}

pub(crate) async fn read_history_enabled(db: &Db) -> Result<bool, String> {
    kw_storage::settings::get_strict(db.pool(), HISTORY_ENABLED_KEY)
        .await
        .map(|saved| saved.unwrap_or(true))
        .map_err(|error| format!("Could not read the dictation history setting: {error}"))
}

#[async_trait::async_trait]
impl History for DbHistory {
    async fn enabled(&self) -> bool {
        read_history_enabled(&self.db).await.unwrap_or(false)
    }

    async fn keep_raw_text(&self) -> bool {
        // Read per dictation, like `enabled` above, so switching it on applies
        // to the next thing said rather than after a relaunch.
        kw_storage::settings::get_or(self.db.pool(), KEEP_RAW_TEXT_KEY, false)
            .await
            .unwrap_or(false)
    }

    async fn stage_delivery(&self, entry: &HistoryEntry) -> Option<i64> {
        if !self.enabled().await {
            return None;
        }
        let row = transcriptions::NewTranscription {
            text: entry.text.clone(),
            raw_text: entry.raw_text.clone(),
            audio_duration_ms: entry.duration_ms,
            provider: entry.provider.clone(),
            model: entry.model.clone(),
            error_message: Some(
                "Paste was not confirmed. Check the destination before copying this transcript."
                    .into(),
            ),
            error_code: Some(transcriptions::DELIVERY_UNCONFIRMED.to_owned()),
            route_kind: Some("dictation".into()),
            ..Default::default()
        };
        transcriptions::record_dictation(
            self.db.pool(),
            &row,
            transcriptions::Status::Failed,
            HISTORY_ENABLED_KEY,
            KEEP_RAW_TEXT_KEY,
        )
        .await
        .ok()
        .flatten()
    }

    async fn finish_delivery(&self, id: i64, entry: HistoryEntry) -> Option<i64> {
        let (status, message, code) = if entry.failed {
            (transcriptions::Status::Failed, entry.error, None)
        } else {
            (
                transcriptions::Status::Completed,
                entry.kept_minutes.map(kw_app_core::dictation::kept_note),
                entry.kept_minutes.map(|_| transcriptions::CUT_SHORT),
            )
        };
        // Idempotent compare-and-set. Never recreate a row after the user
        // clears history, and never retry the external paste.
        for attempt in 0..2 {
            match transcriptions::finish_delivery(
                self.db.pool(),
                id,
                status,
                message.as_deref(),
                code,
            )
            .await
            {
                Ok(true) => return Some(id),
                Ok(false) => break,
                Err(_) if attempt == 0 => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await
                }
                Err(_) => tracing::warn!("Could not confirm dictation delivery in history"),
            }
        }
        let row = transcriptions::get(self.db.pool(), id)
            .await
            .ok()
            .flatten()?;
        // A failed paste is still recoverable from the unconfirmed row.
        // On success only report an id if the delivery was actually recorded.
        (row.text == entry.text && (entry.failed || row.status == status.as_str())).then_some(id)
    }

    async fn record(&self, entry: HistoryEntry) -> Option<i64> {
        let status = if entry.failed {
            transcriptions::Status::Failed
        } else {
            transcriptions::Status::Completed
        };

        // A dictation cut short says so on its row (KNEG-602). Only on a
        // completed one: a failed row's message is why it failed.
        let cut_short = entry.kept_minutes.filter(|_| !entry.failed);
        let row = transcriptions::NewTranscription {
            text: entry.text,
            raw_text: entry.raw_text,
            has_audio: false,
            audio_duration_ms: entry.duration_ms,
            provider: entry.provider,
            model: entry.model,
            error_message: entry
                .error
                .or_else(|| cut_short.map(kw_app_core::dictation::kept_note)),
            error_code: cut_short.map(|_| transcriptions::CUT_SHORT.to_owned()),
            route_kind: Some("dictation".to_owned()),
        };

        match transcriptions::record_dictation(
            self.db.pool(),
            &row,
            status,
            HISTORY_ENABLED_KEY,
            KEEP_RAW_TEXT_KEY,
        )
        .await
        {
            Ok(id) => id,
            Err(err) => {
                // Not fatal: the text is already at the cursor. Losing the
                // history row is a smaller harm than failing the dictation.
                tracing::error!(error = %err, "could not write the history row");
                None
            }
        }
    }
}

/* --------------------------------------------------------------- state sink */

/// Emits state changes to the frontend and keeps the overlay honest.
///
/// The overlay rule is enforced here rather than left to the UI: whenever the
/// session is recording, the overlay is shown. The local user always knows the
/// microphone is open.
pub struct EventSink {
    app: AppHandle,
    state: Arc<RwLock<SessionState>>,
}

impl std::fmt::Debug for EventSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventSink").finish_non_exhaustive()
    }
}

impl EventSink {
    #[must_use]
    pub const fn new(app: AppHandle, state: Arc<RwLock<SessionState>>) -> Self {
        Self { app, state }
    }
}

impl StateSink for EventSink {
    fn state_changed(&self, state: SessionState) {
        if let Ok(mut held) = self.state.write() {
            *held = state;
        }

        // Reconcile the recording box or persistent microphone from the same
        // authoritative state. An idle floating button is not a recording
        // indicator in diagnostics.
        crate::persistent_overlay::state_changed(&self.app, state.is_recording());

        // The tray is the only indicator that is always on screen, so it says so
        // too. Through `dictating` rather than a setter, because a meeting may
        // also be recording and this runtime knows nothing about that.
        crate::tray::dictating(&self.app, state.is_recording());

        if let Err(err) = self.app.emit(STATE_EVENT, state) {
            tracing::warn!(error = %err, "could not report the dictation state");
        }
    }
}

/* ----------------------------------------------------------------- runtime */

/// The settings key holding the whole transcription route configuration.
///
/// One key rather than ten, because `RouteSettings` already deserialises as a
/// unit and splitting it would mean ten chances for the stored shape and the
/// struct to drift apart.
pub const ROUTE_SETTINGS_KEY: &str = "transcription.route";

async fn read_route_settings(db: &Db) -> Result<kw_transcription_core::RouteSettings, String> {
    kw_storage::settings::get_strict(db.pool(), ROUTE_SETTINGS_KEY)
        .await
        .map(|stored| stored.unwrap_or_default())
        .map_err(|e| format!("Could not read the transcription destination: {e}"))
}

pub(crate) async fn resolve_saved_route(db: &Db) -> Result<Transport, String> {
    let settings = read_route_settings(db).await?;
    let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;
    kw_transcription_core::route::resolve(registry, &settings, &Default::default())
        .map_err(|e| e.to_string())
}

/// The three places local work can go, gathered.
///
/// They travel together and always have: a dictation either goes to the whisper
/// server on this machine or to a provider, and its cleanup either goes to the
/// llama server on this machine or to a provider. Passing them as three
/// parameters made `build` an eight-argument function, which is a shape that
/// invites the next one — and the next one is the sherpa server.
#[derive(Debug, Clone)]
pub struct LocalTargets {
    /// Where the whisper server is listening, if it is.
    pub transcription_port: LocalPort,
    /// Which model that server loaded.
    pub transcription_model: Arc<RwLock<Option<String>>>,
    /// Which sherpa model is selected, if any. Outranks the whisper server --
    /// see `local_asr`'s module doc on why there is only ever one local engine.
    pub transcription_sherpa: crate::local_asr::Selection,
    /// How to start the whisper server again if it has gone. See
    /// `local_model::Revive`.
    pub transcription_revive: Arc<dyn crate::local_model::Revive>,
    /// Whether the user is switching the whisper model, during which a start
    /// is refused. See `local_model::RouteSwitch`.
    pub transcription_switching: crate::local_model::RouteSwitch,
    /// What a dictation holds while the whisper server has its request, during
    /// which a model change is refused. See `local_model::ServerUsers`.
    pub transcription_users: crate::local_model::ServerUsers,
    /// Where the llama server is listening, if it is.
    pub generation: crate::local_llm::LocalEndpoint,
}

/// What a press of the dictation key did (KNEG-388).
///
/// `toggle` answers with an [`Outcome`](kw_app_core::dictation::Outcome), and a
/// start has none, so it answered `Cancelled`. That made "this press opened the
/// microphone" and "this press finished a recording that came to nothing" the
/// same answer, and push-to-talk's release could not tell which it was undoing.
#[derive(Debug)]
pub enum Pressed {
    /// Exit cleanup has begun, so a new recording was silently refused.
    Ignored,
    /// It opened the microphone.
    Started(u64),
    /// It finished the recording that was running.
    Finished(kw_app_core::dictation::Outcome),
}

/// What a start refused for a model switch says, or `None` when nothing is
/// switching. The old server is already stopped by then and the new one is
/// loading, so a recording would be transcribed by whichever the switch has
/// reached when it stops -- and the switch's own page holds its Start for the
/// same reason (KNEG-388).
fn start_refusal(switching: bool) -> Option<String> {
    switching.then(|| {
        "Dictation didn't start: the transcription model is still changing. Try again in a moment."
            .to_owned()
    })
}

/// Whether push-to-talk's release finishes what its press did: only a
/// recording that press started. Anything else -- a refusal, a microphone that
/// would not open, a press that finished a recording -- left the session idle,
/// and a release that toggled would have started a recording nothing ends.
fn release_generation(press: &Result<Pressed, String>) -> Option<u64> {
    match press {
        Ok(Pressed::Started(generation)) => Some(*generation),
        _ => None,
    }
}

/// Only transcription (including cleanup) and insertion can settle by
/// themselves. Recording still needs a key release or another press.
const fn waits_for_exit(state: SessionState) -> bool {
    matches!(state, SessionState::Transcribing | SessionState::Inserting)
}

/// Wait for work already past recording. The caller owns the timeout; an open
/// microphone, including the gap before transcription starts, is not waited for.
async fn until_settled(state: impl Fn() -> SessionState, look_again: std::time::Duration) {
    while waits_for_exit(state()) {
        tokio::time::sleep(look_again).await;
    }
}

/// Exit refuses a press that would start a recording, but still lets a toggle
/// finish an open one. Push-to-talk's release is handled separately.
const fn press_allowed(exiting: bool, state: SessionState) -> bool {
    !exiting || !matches!(state, SessionState::Idle)
}

/// The dictation session, assembled.
pub struct DictationRuntime {
    session: Arc<kw_app_core::dictation::Dictation>,
    recorder: Arc<MicRecorder>,
    db: Db,
    /// See [`start_refusal`].
    switching: crate::local_model::RouteSwitch,
    /// The live cleanup destination, shared with the `ModelCleanup` inside
    /// `session`. Held here so `reasoning::reasoning_set_cleanup` can change it
    /// without a restart — a setting that only takes effect after a relaunch is
    /// not what "Save" means.
    cleanup: crate::reasoning::CleanupSlot,
}

impl std::fmt::Debug for DictationRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DictationRuntime")
            .field("state", &self.session.state())
            .finish_non_exhaustive()
    }
}

impl DictationRuntime {
    /// Assemble the session from the real adapters.
    ///
    /// Built in `setup` rather than in `AppState::open`, because the state sink
    /// needs an `AppHandle` and that does not exist until Tauri has started.
    #[must_use]
    pub fn build(
        app: AppHandle,
        db: Db,
        credentials: Arc<dyn CredentialStore>,
        policy: NetworkPolicy,
        local: LocalTargets,
        cleanup: Arc<RwLock<Option<(kw_reasoning_core::ChatRoute, String)>>>,
    ) -> Self {
        let LocalTargets {
            transcription_port: local_port,
            transcription_model: local_model,
            transcription_sherpa: local_sherpa,
            transcription_revive: local_revive,
            transcription_switching: switching,
            transcription_users: local_users,
            generation: local_llm,
        } = local;

        // Each recording's level goes to the Dictation page and the overlay
        // as an event, and stops with the recording (KNEG-371).
        let recorder = Arc::new(MicRecorder::spawn().with_on_level({
            let app = app.clone();
            move |reader| {
                crate::audio_level::publish(
                    &app,
                    crate::audio_level::LevelSession::Dictation,
                    crate::audio_level::LevelSource::Microphone,
                    reader,
                );
            }
        }));
        let state = Arc::new(RwLock::new(SessionState::Idle));

        let session = kw_app_core::dictation::Dictation::new(
            Arc::clone(&recorder) as Arc<dyn Recorder>,
            Arc::new(
                RouteTranscriber::new(
                    policy.clone(),
                    Arc::clone(&credentials),
                    local_port,
                    local_model,
                    local_sherpa,
                    local_revive,
                    local_users,
                )
                .with_db(db.clone()),
            ),
            Arc::new(ModelCleanup::new(
                policy,
                credentials,
                Arc::clone(&cleanup),
                local_llm,
            )),
            Arc::new(ClipboardInserter::new()),
            Arc::new(DbHistory::new(db.clone())),
            Arc::new(EventSink::new(app, state)),
        );

        Self {
            session: Arc::new(session),
            recorder,
            db,
            switching,
            cleanup,
        }
    }

    /// The shared cleanup destination, for the command that changes it.
    #[must_use]
    pub fn cleanup_slot(&self) -> &crate::reasoning::CleanupSlot {
        &self.cleanup
    }

    /// What the session is doing.
    #[must_use]
    pub fn state(&self) -> SessionState {
        self.session.state()
    }

    /// Let transcription, cleanup, insertion and the history write finish before
    /// exit. Idle is set only after the history write has returned.
    ///
    /// The caller shares its ten-second cleanup limit with this wait. Work that
    /// outlasts it is still lost. Recording is dropped as before, including the
    /// brief gap after key release before Transcribing is set: nothing here can
    /// make an open microphone finish by itself.
    pub async fn settle_for_exit(&self) {
        until_settled(|| self.state(), std::time::Duration::from_millis(25)).await;
    }

    /// Choose the input device for the next recording.
    pub fn set_device(&self, device: Option<String>) {
        self.recorder.set_device(device);
    }

    /// Bring back the saved microphone (KNEG-341). Called once at startup.
    pub async fn restore_device(&self) {
        self.set_device(load_device(&self.db).await);
    }

    /// The input device the next recording will use.
    #[must_use]
    pub fn device(&self) -> Option<String> {
        self.recorder.preferred_device()
    }

    /// Read the stored route configuration.
    async fn route_settings(&self) -> Result<kw_transcription_core::RouteSettings, String> {
        read_route_settings(&self.db).await
    }

    /// Start if idle, finish if recording.
    ///
    /// One entry point because that is what a single hotkey means. A press while
    /// transcribing is ignored rather than queued: the user pressed it again
    /// because nothing had happened yet, and starting a second recording on top
    /// of an in-flight one is never what they wanted. A start while the user is
    /// switching the local model is refused; see [`start_refusal`]. Exit silently
    /// refuses new recordings, but still lets a press finish an open one.
    pub async fn press(&self) -> Result<Pressed, String> {
        let (state, generation) = self.session.snapshot();
        // Use the same state that decides whether this press starts or finishes.
        // A hotkey task queued before exit may only run after cleanup begins.
        if !press_allowed(crate::automation::exiting(), state) {
            tracing::debug!("dictation start ignored while the app is shutting down");
            return Ok(Pressed::Ignored);
        }
        match state {
            SessionState::Idle => {
                if let Some(refusal) = start_refusal(self.switching.in_progress()) {
                    return Err(refusal);
                }
                let route = resolve_saved_route(&self.db).await?;
                self.session
                    .start_recording_on(route)
                    .await
                    .map(Pressed::Started)
                    .map_err(|err| err.to_string())
            }

            SessionState::Recording => self.finish(generation).await.map(Pressed::Finished),

            busy => Err(format!(
                "a dictation is already {}",
                match busy {
                    SessionState::Transcribing => "being transcribed",
                    _ => "being inserted",
                }
            )),
        }
    }

    /// Finish the recording if one is running, and say nothing otherwise: the
    /// release half of push-to-talk, which must never start one (KNEG-388).
    pub async fn finish_if_recording(
        &self,
        generation: u64,
    ) -> Option<Result<kw_app_core::dictation::Outcome, String>> {
        match self.session.snapshot() {
            (SessionState::Recording, id) if id == generation => {
                Some(self.finish(generation).await)
            }
            _ => None,
        }
    }

    /// Finish using the destination captured before opening the microphone.
    async fn finish(&self, generation: u64) -> Result<kw_app_core::dictation::Outcome, String> {
        Ok(self
            .session
            .finish_at_recorded_destination(generation)
            .await)
    }

    /// Throw away the recording.
    pub async fn cancel(&self) -> kw_app_core::dictation::Outcome {
        self.session.cancel().await
    }
}

/// Where a dictation would go right now.
///
/// The *resolved* route rather than the stored setting, because the two are not
/// the same thing: a mode of "local" with no server running, or a provider with
/// no credential, resolves differently from what the setting says. Showing the
/// setting would be showing an intention.
#[derive(Debug, Clone, serde::Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RouteReport {
    /// A short phrase for the UI: `local model`, `openai`, and so on.
    pub destination: String,
    /// Whether the resolved route is the local model server.
    ///
    /// A boolean rather than leaving the screen to match `destination` against
    /// the string `"local model"`: that phrase exists to be read by a person
    /// and rewording it must not silently change what a control does.
    pub is_local: bool,
    /// Whether audio leaves the user's own control on this route. False for
    /// the local model, and also for an `HttpBatch` endpoint on a private host
    /// (`is_private_host`): that audio does leave this machine, for a server
    /// on the user's network, so a screen must not read false as "stays on
    /// this computer" without also checking `is_local` (KNEG-352).
    pub leaves_device: bool,
    /// Present when the route cannot be resolved at all.
    pub problem: Option<String>,
    /// The language a cloud route sends with the audio, as `route::resolve`
    /// settled it from Dictation's languages and each provider's own rule
    /// (xAI and Mistral drop one outside the languages they list, Corti
    /// needs one). `None` where the
    /// provider detects the language itself, on the local route, which reads
    /// the languages on its own, and on a route with a problem (KNEG-370).
    /// Read rather than re-derived, so a screen never repeats those rules.
    pub cloud_language: Option<String>,
}

/// Describe a resolved route for the screen.
fn route_report(resolved: Result<Transport, kw_transcription_core::RouteError>) -> RouteReport {
    match resolved {
        Ok(Transport::Local { .. }) => RouteReport {
            destination: "local model".to_owned(),
            is_local: true,
            leaves_device: false,
            problem: None,
            cloud_language: None,
        },
        Ok(Transport::ProviderClient {
            provider, language, ..
        }) => RouteReport {
            destination: format!("{provider:?}").to_lowercase(),
            is_local: false,
            leaves_device: true,
            problem: None,
            cloud_language: language,
        },
        Ok(Transport::HttpBatch {
            provider,
            endpoint,
            language,
            ..
        }) => RouteReport {
            // The endpoint matters: a self-hosted route on the user's own
            // network leaves this machine but not their control, and lumping it
            // in with a cloud provider would be misleading either way.
            leaves_device: !kw_network_policy::is_private_host(
                url::Url::parse(&endpoint)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default()
                    .as_str(),
            ),
            destination: provider,
            is_local: false,
            problem: None,
            cloud_language: language,
        },
        Err(err) => RouteReport {
            destination: "nowhere".to_owned(),
            is_local: false,
            leaves_device: false,
            problem: Some(err.to_string()),
            cloud_language: None,
        },
    }
}

/// Save a validated destination from the main settings window.
#[tauri::command]
pub async fn dictation_set_route(
    state: tauri::State<'_, crate::state::AppState>,
    settings: kw_transcription_core::RouteSettings,
) -> Result<(), String> {
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;
    kw_transcription_core::route::resolve(registry, &settings, &Default::default())
        .map_err(|e| e.to_string())?;
    kw_storage::settings::set(state.db().pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|e| e.to_string())
}

/// Describe the resolved transcription route.
#[tauri::command]
pub async fn dictation_route(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<RouteReport, String> {
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;
    let settings = runtime.route_settings().await?;

    Ok(route_report(kw_transcription_core::route::resolve(
        registry,
        &settings,
        &kw_transcription_core::RouteRequest::default(),
    )))
}

/// Send dictations to the local model, or stop doing so.
///
/// Explicit rather than implied by the server running: a server that is up is
/// not the same as a route that points at it, and a button that starts one while
/// silently rewriting the other would be doing two things under one label.
#[tauri::command]
pub async fn dictation_use_local(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    use_local: bool,
) -> Result<(), String> {
    let mut settings = runtime.route_settings().await?;
    settings.use_local_whisper = use_local;
    settings.transcription_mode = Some(if use_local { "local" } else { "providers" }.to_owned());

    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|err| err.to_string())
}

/// Dictation's languages, read by every route but a Parakeet model: local
/// Whisper decodes with them, and a cloud route is sent the one when exactly
/// one is chosen (KNEG-370, `RouteSettings::local_languages`). Imports share
/// them, as they share the route. The command keeps its first name.
#[tauri::command]
pub async fn dictation_local_language(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<Vec<String>, String> {
    Ok(runtime.route_settings().await?.dictation_languages())
}
fn validated_local_languages(languages: Vec<String>) -> Result<Vec<String>, String> {
    if languages.len() > 2 {
        return Err("Choose at most two languages".into());
    }
    let mut seen = std::collections::HashSet::new();
    for language in &languages {
        if !matches!(
            language.as_str(),
            "sv" | "en" | "da" | "no" | "fi" | "de" | "fr" | "es"
        ) || !seen.insert(language)
        {
            return Err("Choose distinct supported dictation languages".into());
        }
    }
    Ok(languages)
}
#[tauri::command]
pub async fn dictation_set_local_language(
    app: tauri::AppHandle,
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    languages: Vec<String>,
) -> Result<(), String> {
    let languages = validated_local_languages(languages)?;
    let mut settings = runtime.route_settings().await?;
    settings.local_language = None;
    settings.local_languages.clone_from(&languages);
    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|e| e.to_string())?;
    app.emit("dictation-languages", &languages)
        .map_err(|e| e.to_string())
}

/// Point dictation at a cloud provider and model.
///
/// Both together, never one at a time. A provider change that left the previous
/// provider's model behind would resolve to a model the new provider does not
/// offer, and `resolve_model` would refuse — correctly, but for a reason the
/// user never chose. The frontend picks the model from the registry's list for
/// that provider, so an id is never typed.
///
/// Switching here also switches the mode off local, because choosing a cloud
/// provider while dictation is routed to a local model would change a setting
/// that has no effect.
#[tauri::command]
pub async fn dictation_set_cloud_provider(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    provider: String,
    model: String,
) -> Result<(), String> {
    if provider == "corti" {
        return Err(kw_transcription_core::clients::CORTI_BATCH_UNAVAILABLE.into());
    }
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;

    // Fail closed on an unknown id rather than storing it and discovering the
    // problem at the end of someone's next dictation.
    let resolved = registry
        .resolve_transcription_model(&provider, &model)
        .map_err(|err| err.to_string())?;

    let mut settings = runtime.route_settings().await?;
    settings.cloud_transcription_provider = Some(provider.clone());
    settings.cloud_transcription_model = Some(resolved);
    settings.use_local_whisper = false;
    settings.transcription_mode = Some("providers".to_owned());

    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|err| err.to_string())
}

/* ---------------------------------------------------------------- commands */

/// What the session is doing, for the settings screen.
#[tauri::command]
pub fn dictation_state(runtime: tauri::State<'_, Arc<DictationRuntime>>) -> SessionState {
    runtime.state()
}

/// Start or finish a dictation.
#[tauri::command]
pub async fn dictation_toggle(
    app: AppHandle,
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<kw_app_core::dictation::Outcome, String> {
    toggle_and_report(&app, &runtime).await
}

/// The overlay displays failures and a cut-short notice, both through
/// [`report`]; successful dictated text stays in the dashboard.
#[tauri::command]
pub async fn overlay_toggle(
    app: AppHandle,
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<(), String> {
    toggle_and_report(&app, &runtime).await.map(|_| ())
}

/// A toggle from a button, with a finish reported as a hotkey's is.
///
/// Button finishes used to go unreported: Dictation threw the returned outcome
/// away and the floating microphone kept only a failure, so a dictation cut
/// short and finished by a button said so nowhere but in history (the review
/// of 3b47e70, KNEG-602). Now every finish reaches the same windows, whatever
/// ended it. A press that could not proceed is still the caller's error. A
/// start has no outcome of its own and answers `Cancelled`, as does a press
/// ignored during exit, so the command's answer and its TypeScript type are
/// unchanged.
async fn toggle_and_report(
    app: &AppHandle,
    runtime: &DictationRuntime,
) -> Result<kw_app_core::dictation::Outcome, String> {
    match runtime.press().await? {
        Pressed::Ignored | Pressed::Started(_) => Ok(kw_app_core::dictation::Outcome::Cancelled),
        Pressed::Finished(outcome) => {
            report(app, Ok(outcome.clone()));
            Ok(outcome)
        }
    }
}

/// Main window only. Read without consuming so reloading or hiding the UI is safe.
#[tauri::command]
pub fn dictation_pending_paste(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    dismiss: Option<u64>,
) -> Option<(u64, String)> {
    runtime.session.pending_paste(dismiss)
}

/// Abandon the recording.
#[tauri::command]
pub async fn dictation_cancel(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<kw_app_core::dictation::Outcome, String> {
    Ok(runtime.cancel().await)
}

/// The microphones this machine offers.
#[tauri::command]
pub fn input_devices() -> Result<Vec<kw_audio_core::InputDevice>, String> {
    kw_audio_core::input_devices().map_err(|err| err.to_string())
}

/// Choose the microphone for the next recording.
#[tauri::command]
pub async fn dictation_set_device(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    device: Option<String>,
) -> Result<(), String> {
    // Saved before it is applied, so a choice the screen shows as made is one
    // the next launch will also have (KNEG-341). Written here rather than in a
    // helper so `tools/settings-audit` can see this command writes the key.
    let device = chosen_device(device);
    let pool = runtime.db.pool();
    match &device {
        Some(name) => kw_storage::settings::set(pool, INPUT_DEVICE_KEY, name).await,
        None => kw_storage::settings::remove(pool, INPUT_DEVICE_KEY).await,
    }
    .map_err(|err| format!("the microphone choice could not be saved: {err}"))?;
    runtime.set_device(device);
    Ok(())
}

/// A chosen microphone's name, or `None` for the system default; a blank name
/// is the default too.
fn chosen_device(device: Option<String>) -> Option<String> {
    device
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The microphone dictation and meetings record from, by its device name;
/// absent for the system default (KNEG-341).
///
/// Until this the choice lived only in memory, so a headset chosen once was
/// silently back to the system default after every restart. One key for both
/// tasks: a meeting reads it at Start ([`load_device`]). A device that is not
/// connected when recording starts falls back to the system default
/// (`kw_audio_core::Capture::start`), and the screens say so beforehand.
pub const INPUT_DEVICE_KEY: &str = "audio.inputDevice";

/// The saved microphone, or `None` for the system default. An unreadable
/// value is the default too: recording from the default is better than not
/// recording.
pub async fn load_device(db: &kw_storage::Db) -> Option<String> {
    kw_storage::settings::get::<String>(db.pool(), INPUT_DEVICE_KEY)
        .await
        .ok()
        .flatten()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The microphone the next recording will use, or `None` for the system default.
/// Read back so the screen can show the choice rather than assume one -- the
/// select was uncontrolled and showed "System default" whatever was chosen.
#[tauri::command]
pub fn dictation_device(runtime: tauri::State<'_, Arc<DictationRuntime>>) -> Option<String> {
    runtime.device()
}

/// Whether text insertion works on this platform at all.
///
/// Answered up front so the settings screen can say so, rather than the user
/// finding out at the end of their first dictation.
#[tauri::command]
pub fn insertion_supported() -> bool {
    ClipboardInserter::new().is_supported()
}

/// The key of a push-to-talk hold coming up.
///
/// **Why a channel rather than a second call to `toggle`.** The obvious
/// implementation of push-to-talk is "the release calls `toggle` too, and
/// `toggle` already finishes a recording". It has a race that only a short hold
/// reaches, and push-to-talk is made of short holds: `toggle` decides by reading
/// `state()`, and the press only sets `Recording` **after** the microphone is
/// actually open. Two independently spawned tasks have no order between them, so
/// a release arriving during that window finds `Idle` and either does nothing —
/// leaving the microphone open with nobody to close it — or starts a second
/// recording, depending on which of the two wrong things it does.
///
/// So the hold is **one task**, which starts, waits here for the key to come up,
/// and finishes. There is no ordering left to get wrong, because there is only
/// one order. A fresh channel per press rather than a long-lived flag, so a
/// release belonging to an earlier hold cannot end a later one. And the task
/// waits only when its press started a recording: the release finishes, it
/// never starts (KNEG-388, [`release_generation`]).
///
/// **Reasoned, not measured.** Nothing here has driven two spawned tasks into
/// that window on purpose; the argument is that the window exists and the design
/// removes it, which is cheaper than proving how often it is hit.
static HOLD_RELEASE: std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>> =
    std::sync::Mutex::new(None);

/// Drive a dictation from the global hotkey.
///
/// Spawned rather than awaited: this is called from the shortcut plugin's
/// synchronous callback and from the hook thread, both of which must return
/// promptly or every keystroke on the machine waits. The outcome is emitted, not
/// returned, because there is nobody here to return it to.
///
/// `what` comes from `shortcuts::act`, which is where the toggle-versus-hold
/// decision is made and tested. This function does not re-derive it.
pub fn on_hotkey(app: &AppHandle, what: crate::shortcuts::Act) {
    use crate::shortcuts::Act;

    // The release half touches no state but the gate, so it is handled before
    // the runtime is looked up: a release that arrives after the session has
    // gone away still has to wake the task waiting on it.
    if matches!(what, Act::EndHold) {
        release_the_hold();
        return;
    }

    let Some(runtime) = app
        .try_state::<Arc<DictationRuntime>>()
        .map(|s| Arc::clone(&s))
    else {
        tracing::error!("a dictation hotkey fired before the session was ready");
        return;
    };

    let held = match what {
        Act::BeginHold => Some(arm_the_hold()),
        Act::Toggle => None,
        // Decided by `shortcuts::act`, which never routes these here. Matched
        // rather than caught by a wildcard so a fifth `Act` has to be thought
        // about at this call site too.
        Act::EndHold | Act::Nothing => return,
    };

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let press = runtime.press().await;
        let generation = release_generation(&press);
        report_press(&app, press);

        // Push-to-talk's second half, in the same task as its first. By the time
        // this is reached the microphone is either open or it failed, so the
        // state read below is settled -- which is the whole point of not
        // spawning the release separately.
        //
        // Only a recording this press started is finished. The release used to
        // call `toggle` whatever the press had done, so a press that was
        // refused, could not open the microphone, or finished a recording left
        // the session idle and the release *started* one that nothing would
        // end (KNEG-388).
        if let (Some(mut held), Some(generation)) = (held, generation) {
            // `Err` means the sender was dropped, which happens when a later
            // press replaced it. Treated as a release: a hold whose gate has
            // gone is a hold nothing will ever end, and leaving the microphone
            // open is the worse of the two mistakes.
            let _ = held.wait_for(|released| *released).await;
            // `None` when something else, the floating microphone, already
            // ended it during the hold: then there is nothing left to finish.
            if let Some(outcome) = runtime.finish_if_recording(generation).await {
                report(&app, outcome);
            }
        }
    });
}

/// Emit what a press did. A start emits nothing: the session's state event
/// already says the microphone is open, and the `Cancelled` a start used to
/// report read "Last dictation result: Cancelled." on Settings › Shortcuts for
/// as long as the recording ran. A start refused during exit is silent too.
fn report_press(app: &AppHandle, press: Result<Pressed, String>) {
    match press {
        Ok(Pressed::Ignored | Pressed::Started(_)) => {}
        Ok(Pressed::Finished(outcome)) => report(app, Ok(outcome)),
        Err(message) => report(app, Err(message)),
    }
}

/// Emit whatever a toggle came back with, success or failure.
fn report(app: &AppHandle, outcome: Result<kw_app_core::dictation::Outcome, String>) {
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(message) => {
            tracing::warn!("the dictation could not proceed");
            kw_app_core::dictation::Outcome::Failed {
                message,
                history_id: None,
            }
        }
    };
    let told = match overlay_message(&outcome) {
        Some(OverlayMessage::Failed(message)) => {
            crate::window_ipc::deliver(app, "overlay", "overlay-dictation-error", &message)
        }
        Some(OverlayMessage::CutShort(minutes)) => {
            crate::window_ipc::deliver(app, "overlay", OVERLAY_NOTICE_EVENT, &minutes)
        }
        None => Ok(()),
    };
    if let Err(err) = told {
        tracing::warn!(error = %err, "could not report to the floating microphone");
    }
    if let Err(err) = crate::window_ipc::deliver(app, "main", OUTCOME_EVENT, &outcome) {
        tracing::warn!(error = %err, "could not report the dictation outcome");
    }
}

/// What the floating microphone hears of a finished dictation.
#[derive(Debug, PartialEq, Eq)]
enum OverlayMessage {
    /// Why it failed.
    Failed(String),
    /// It was typed, but only this many minutes were kept (KNEG-602). The
    /// dashboard may be on another page or hidden in the tray, and this is
    /// the surface that is in view while dictating.
    CutShort(u32),
}

/// Failures and a cut, nothing else: a successful dictation's text stays in
/// the dashboard.
fn overlay_message(outcome: &kw_app_core::dictation::Outcome) -> Option<OverlayMessage> {
    match outcome {
        kw_app_core::dictation::Outcome::Failed { message, .. } => {
            Some(OverlayMessage::Failed(message.clone()))
        }
        kw_app_core::dictation::Outcome::Inserted {
            kept_minutes: Some(minutes),
            ..
        } => Some(OverlayMessage::CutShort(*minutes)),
        _ => None,
    }
}

/// Open a fresh gate for one hold and return the end the task waits on.
fn arm_the_hold() -> tokio::sync::watch::Receiver<bool> {
    let (tx, rx) = tokio::sync::watch::channel(false);
    let mut held = HOLD_RELEASE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *held = Some(tx);
    rx
}

/// Tell whichever hold is in progress that its key came up.
///
/// Runs on the hook thread, so it does no work beyond a lock and a send. If
/// nothing is holding, this is a release with no press — which the watcher
/// should never produce, and doing nothing about it is the right answer if it
/// somehow does.
///
/// Also called by `shortcuts::Hooks::install` when the hook is being torn down
/// and replaced. That is not a courtesy: the key that would have ended the hold
/// is watched by the hook that is about to stop existing, so the release will
/// never arrive. Somebody changing a setting while holding the dictation key
/// would otherwise be left recording with nothing to stop it until they pressed
/// the new binding.
pub(crate) fn release_the_hold() {
    let held = HOLD_RELEASE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(sender) = held.as_ref() {
        let _ = sender.send(true);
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
    #[test]
    fn local_languages_validate_count_codes_and_duplicates() {
        assert!(super::validated_local_languages(vec![]).unwrap().is_empty());
        assert!(super::validated_local_languages(vec!["sv".into(), "en".into()]).is_ok());
        assert!(super::validated_local_languages(vec!["sv".into(), "sv".into()]).is_err());
        assert!(
            super::validated_local_languages(vec!["sv".into(), "en".into(), "de".into()]).is_err()
        );
        assert!(super::validated_local_languages(vec!["invalid".into()]).is_err());
    }
    use super::*;

    /* ---------------------------------------- settling on exit (KNEG-568) */

    #[test]
    fn exit_waits_only_for_transcription_and_insertion() {
        assert!(!waits_for_exit(SessionState::Idle));
        assert!(!waits_for_exit(SessionState::Recording));
        assert!(waits_for_exit(SessionState::Transcribing));
        assert!(waits_for_exit(SessionState::Inserting));
    }

    #[tokio::test]
    async fn idle_and_recording_do_not_delay_exit() {
        use std::future::Future as _;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll, Waker};

        for state in [SessionState::Idle, SessionState::Recording] {
            let looks = AtomicUsize::new(0);
            let mut wait = Box::pin(until_settled(
                || {
                    looks.fetch_add(1, Ordering::SeqCst);
                    state
                },
                std::time::Duration::from_millis(1),
            ));
            assert_eq!(
                wait.as_mut().poll(&mut Context::from_waker(Waker::noop())),
                Poll::Ready(())
            );
            assert_eq!(looks.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn exit_waits_through_transcription_and_insertion_until_idle() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let looks = AtomicUsize::new(0);
        until_settled(
            || match looks.fetch_add(1, Ordering::SeqCst) {
                0 | 1 => SessionState::Transcribing,
                2 | 3 => SessionState::Inserting,
                _ => SessionState::Idle,
            },
            std::time::Duration::from_millis(1),
        )
        .await;
        assert_eq!(looks.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn exit_refuses_a_start_but_allows_a_press_that_finishes() {
        for state in [
            SessionState::Idle,
            SessionState::Recording,
            SessionState::Transcribing,
            SessionState::Inserting,
        ] {
            assert!(press_allowed(false, state));
        }
        assert!(!press_allowed(true, SessionState::Idle));
        assert!(press_allowed(true, SessionState::Recording));
    }

    /* ------------------------------------ the language a route sends (KNEG-370) */

    #[test]
    fn the_route_report_names_the_language_sent_only_on_a_cloud_route() {
        use kw_transcription_core::{Auth, ProviderClientKind, RouteError};

        let local = route_report(Ok(Transport::Local {
            languages: vec!["sv".into()],
        }));
        assert!(local.is_local);
        assert_eq!(local.cloud_language, None, "local Whisper is not sent one");

        let batch = route_report(Ok(Transport::HttpBatch {
            provider: "openai".into(),
            endpoint: "https://api.openai.com/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            auth: Auth::none(),
            max_upload_bytes: None,
            language: Some("sv".into()),
        }));
        assert_eq!(batch.destination, "openai");
        assert_eq!(batch.cloud_language.as_deref(), Some("sv"));

        let detecting = route_report(Ok(Transport::HttpBatch {
            provider: "openai".into(),
            endpoint: "https://api.openai.com/v1/audio/transcriptions".into(),
            model: "whisper-1".into(),
            auth: Auth::none(),
            max_upload_bytes: None,
            language: None,
        }));
        assert_eq!(detecting.cloud_language, None);

        let client = route_report(Ok(Transport::ProviderClient {
            provider: ProviderClientKind::Corti,
            model: Some("corti-transcribe".into()),
            language: Some("en".into()),
            max_upload_bytes: None,
            corti: None,
        }));
        assert_eq!(client.destination, "corti");
        assert_eq!(client.cloud_language.as_deref(), Some("en"));

        let failed = route_report(Err(RouteError::SelfHostedNotConfigured));
        assert!(failed.problem.is_some());
        assert_eq!(
            failed.cloud_language, None,
            "nothing is sent on a failed route"
        );
    }

    /* ------------------------------- a press during a model switch (KNEG-388) */

    #[test]
    fn a_start_is_refused_in_plain_words_while_the_model_is_switching() {
        assert_eq!(start_refusal(false), None);
        let refusal = start_refusal(true).expect("a switch in progress refuses the start");
        assert_eq!(
            refusal,
            "Dictation didn't start: the transcription model is still changing. Try again in a moment."
        );
    }

    #[test]
    fn a_push_to_talk_release_finishes_only_what_its_press_started() {
        // Before KNEG-388 the release toggled whatever state it found: a press
        // that was refused, failed to open the microphone, or finished a
        // recording left the session idle, and the release started a new one
        // that nothing would end.
        assert_eq!(release_generation(&Ok(Pressed::Started(7))), Some(7));
        assert!(release_generation(&Ok(Pressed::Ignored)).is_none());
        assert!(release_generation(&Ok(Pressed::Finished(
            kw_app_core::dictation::Outcome::Cancelled
        )))
        .is_none());
        assert!(release_generation(&Err(start_refusal(true).unwrap_or_default())).is_none());
        assert!(release_generation(&Err("could not open the microphone".to_owned())).is_none());
    }

    /* ------------------------------- the microphone, kept across restarts (KNEG-341) */

    #[tokio::test]
    async fn a_chosen_microphone_is_read_back_as_the_command_writes_it() {
        // `dictation_set_device` writes the trimmed name, or removes the key.
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let pool = db.pool();
        assert_eq!(
            load_device(&db).await,
            None,
            "never chosen is the system default"
        );

        kw_storage::settings::set(pool, INPUT_DEVICE_KEY, &"Headset (Jabra Evolve2 65)")
            .await
            .unwrap();
        assert_eq!(
            load_device(&db).await.as_deref(),
            Some("Headset (Jabra Evolve2 65)")
        );

        kw_storage::settings::remove(pool, INPUT_DEVICE_KEY)
            .await
            .unwrap();
        assert_eq!(load_device(&db).await, None, "back to the system default");
    }

    #[test]
    fn a_blank_microphone_name_is_the_system_default() {
        assert_eq!(chosen_device(Some("   ".to_owned())), None);
        assert_eq!(chosen_device(None), None);
        assert_eq!(
            chosen_device(Some(" USB Mic ".to_owned())).as_deref(),
            Some("USB Mic")
        );
    }

    /* --------------------------------------------- which local engine */

    #[test]
    fn a_selected_sherpa_model_never_falls_through_to_whisper() {
        // The rule two callers now share, and the reason sharing it was worth
        // doing: `meeting.rs`'s whole-recording pass had its own version that
        // knew only about `WhisperServer`, so on a machine with a Parakeet
        // model selected -- the documented one-local-engine state -- the pass
        // failed and every meeting note silently became the live partials.
        // Found by a person reading a saved note, not by anything here.
        use std::sync::{Arc, RwLock};

        let policy = || kw_network_policy::NetworkPolicy::new().expect("a policy");
        let server = || WhisperServer::new(policy(), 1, None);

        let nothing: crate::local_asr::Selection = Arc::new(RwLock::new(None));
        assert!(local_engine(&nothing, None)
            .expect("no engine at all is a state, not an error")
            .is_none());
        assert!(
            local_engine(&nothing, Some(server()))
                .expect("whisper alone is fine")
                .is_some(),
            "with no sherpa selection the whisper server is the engine"
        );

        // The assertion that matters. A selected model that cannot be built is
        // an error **even when whisper is available**, because audio going
        // somewhere the screen did not name is worse than a refusal.
        let broken: crate::local_asr::Selection =
            Arc::new(RwLock::new(Some("not-a-model".to_owned())));
        let err = local_engine(&broken, None).expect_err("a broken selection is an error");
        assert!(err.contains("not-a-model"), "{err}");
        assert!(
            local_engine(&broken, Some(server())).is_err(),
            "a broken sherpa selection must not quietly become a whisper dictation"
        );
    }

    #[tokio::test]
    async fn interrupted_input_reopens_once_only_when_history_is_enabled() {
        let entry = HistoryEntry {
            text: "Fiktiv text åäö".into(),
            raw_text: None,
            duration_ms: Some(2000),
            provider: Some("local".into()),
            model: None,
            error: None,
            failed: false,
            kept_minutes: None,
        };
        for (enabled, acknowledged, cleared) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, true, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("history.db");
            let db = Db::open(&path).await.unwrap();
            kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &enabled)
                .await
                .unwrap();
            let history = DbHistory::new(db.clone());
            let staged = history.stage_delivery(&entry).await;
            assert_eq!(staged.is_some(), enabled);
            if cleared {
                transcriptions::clear(db.pool()).await.unwrap();
            }
            if acknowledged {
                let result = history
                    .finish_delivery(staged.unwrap(), entry.clone())
                    .await;
                assert_eq!(result.is_some(), !cleared);
            }
            db.close().await;
            for _ in 0..2 {
                let db = Db::open(&path).await.unwrap();
                let rows = transcriptions::recent(db.pool(), 10, None).await.unwrap();
                if enabled && !cleared {
                    assert_eq!(rows.len(), 1);
                    let row = rows.first().unwrap();
                    assert_eq!(row.text, entry.text);
                    assert_eq!(row.raw_text, None);
                    assert_eq!(
                        row.error_code.as_deref(),
                        (!acknowledged).then_some(transcriptions::DELIVERY_UNCONFIRMED)
                    );
                } else {
                    assert!(rows.is_empty());
                }
                db.close().await;
            }
        }
    }

    #[tokio::test]
    async fn a_rejected_delivery_confirmation_never_claims_an_unconfirmed_success() {
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());
        let mut entry = HistoryEntry {
            text: "Fiktiv text åäö".into(),
            raw_text: None,
            duration_ms: None,
            provider: None,
            model: None,
            error: None,
            failed: false,
            kept_minutes: None,
        };
        let id = history.stage_delivery(&entry).await.unwrap();
        sqlx::query(
            "CREATE TRIGGER reject_delivery BEFORE UPDATE ON transcriptions
            BEGIN SELECT RAISE(FAIL, 'test persistence failure'); END;",
        )
        .execute(db.pool())
        .await
        .unwrap();
        assert_eq!(history.finish_delivery(id, entry.clone()).await, None);
        entry.failed = true;
        assert_eq!(history.finish_delivery(id, entry).await, Some(id));
        let rows = transcriptions::recent(db.pool(), 10, None).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows.first().unwrap().error_code.as_deref(),
            Some(transcriptions::DELIVERY_UNCONFIRMED)
        );
        assert_eq!(rows.first().unwrap().text, "Fiktiv text åäö");
    }

    #[tokio::test]
    async fn history_is_on_unless_switched_off() {
        // A user who has never opened settings expects to find what they just
        // dictated. The command layer defaults to `true` for the same key, and
        // the two defaults have to stay equal or the screen reports the
        // opposite of what the sink is doing.
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());
        assert!(history.enabled().await);

        kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &false)
            .await
            .unwrap();
        // Read per dictation, so the next one is not written down -- no
        // relaunch. Until 2026-08-31 this was the only way to get here, because
        // nothing in the application could write the key.
        assert!(!history.enabled().await);

        kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &true)
            .await
            .unwrap();
        // Back on. A switch that only goes one way is not a switch, and the one
        // this replaced went neither.
        assert!(history.enabled().await);

        kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &"invalid")
            .await
            .unwrap();
        assert!(read_history_enabled(&db).await.is_err());
        assert!(!history.enabled().await);
    }

    #[tokio::test]
    async fn saved_route_preserves_local_choice_and_stops_on_read_failure() {
        let db = Db::open_in_memory().await.unwrap();
        assert!(resolve_saved_route(&db).await.is_ok());
        kw_storage::settings::set(
            db.pool(),
            ROUTE_SETTINGS_KEY,
            &serde_json::json!({"transcriptionMode": "local"}),
        )
        .await
        .unwrap();
        assert!(matches!(
            resolve_saved_route(&db).await,
            Ok(Transport::Local { .. })
        ));
        kw_storage::settings::set(db.pool(), ROUTE_SETTINGS_KEY, &"invalid")
            .await
            .unwrap();
        assert!(resolve_saved_route(&db).await.is_err());
        db.pool().close().await;
        assert!(resolve_saved_route(&db).await.is_err());
    }

    #[tokio::test]
    async fn switching_history_off_removes_nothing_already_written() {
        // The claim the Dictation screen makes in words next to the toggle, and
        // the whole difference between it and Clear history. Off stops new
        // rows; it is not a delete.
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());

        let id = history
            .record(HistoryEntry {
                text: "said before it was switched off".to_owned(),
                raw_text: None,
                provider: None,
                model: None,
                duration_ms: None,
                error: None,
                failed: false,
                kept_minutes: None,
            })
            .await
            .expect("an id");

        kw_storage::settings::set(db.pool(), HISTORY_ENABLED_KEY, &false)
            .await
            .unwrap();

        assert!(!history.enabled().await);
        let row = transcriptions::get(db.pool(), id).await.unwrap();
        assert_eq!(
            row.map(|r| r.text).as_deref(),
            Some("said before it was switched off"),
        );
    }

    #[tokio::test]
    async fn the_pre_cleanup_transcript_is_not_kept_unless_asked_for() {
        // The default, and the reason it is the default: switching it on stores
        // a second copy of what someone said. Before this setting existed the
        // answer was `false` with no way to change it, which is how a bench
        // check ended up needing a second transcriber to find out whether
        // cleanup had done anything.
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());
        assert!(!history.keep_raw_text().await);

        kw_storage::settings::set(db.pool(), KEEP_RAW_TEXT_KEY, &true)
            .await
            .unwrap();
        // Read per dictation, so the next one keeps it -- no relaunch.
        assert!(history.keep_raw_text().await);
    }

    #[tokio::test]
    async fn a_recorded_entry_round_trips_with_its_status() {
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());

        let id = history
            .record(HistoryEntry {
                text: "hello there".to_owned(),
                raw_text: None,
                provider: Some("local".to_owned()),
                model: Some("tiny".to_owned()),
                duration_ms: Some(1500),
                error: None,
                failed: false,
                kept_minutes: None,
            })
            .await
            .expect("an id");

        let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(row.text, "hello there");
        assert_eq!(row.status, "completed");
        assert_eq!(row.route_kind.as_deref(), Some("dictation"));
        assert!(!row.has_audio);
    }

    #[tokio::test]
    async fn a_failure_is_recorded_as_failed_with_its_reason() {
        // The row is how a user finds out why nothing was inserted.
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());

        let id = history
            .record(HistoryEntry {
                text: String::new(),
                raw_text: None,
                provider: Some("openai".to_owned()),
                model: None,
                duration_ms: Some(900),
                error: Some("provider returned 429".to_owned()),
                failed: true,
                kept_minutes: None,
            })
            .await
            .expect("an id");

        let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.error_message.as_deref(), Some("provider returned 429"));
    }

    #[tokio::test]
    async fn a_dictation_cut_short_says_so_on_its_row_and_a_failure_keeps_its_reason() {
        // KNEG-602.
        let db = Db::open_in_memory().await.unwrap();
        let history = DbHistory::new(db.clone());
        let entry = |failed: bool| HistoryEntry {
            text: "the first half hour".to_owned(),
            raw_text: None,
            provider: None,
            model: None,
            duration_ms: Some(30 * 60 * 1000),
            error: failed.then(|| "provider returned 413".to_owned()),
            failed,
            kept_minutes: Some(30),
        };

        let id = history.record(entry(false)).await.unwrap();
        let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(row.status, "completed");
        assert_eq!(row.error_code.as_deref(), Some(transcriptions::CUT_SHORT));
        assert_eq!(
            row.error_message.as_deref(),
            Some("Only the first 30 minutes were kept.")
        );

        let id = history.record(entry(true)).await.unwrap();
        let row = transcriptions::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.error_code, None);
        assert_eq!(row.error_message.as_deref(), Some("provider returned 413"));
    }

    #[test]
    fn the_floating_microphone_hears_a_failure_or_a_cut_and_never_a_dictations_text() {
        use kw_app_core::dictation::Outcome;
        let inserted = |kept_minutes| Outcome::Inserted {
            text: "private words".to_owned(),
            clipboard_restored: true,
            history_id: None,
            kept_minutes,
        };
        assert_eq!(
            overlay_message(&inserted(Some(30))),
            Some(OverlayMessage::CutShort(30))
        );
        assert_eq!(overlay_message(&inserted(None)), None);
        assert_eq!(
            overlay_message(&Outcome::Failed {
                message: "no key".to_owned(),
                history_id: None
            }),
            Some(OverlayMessage::Failed("no key".to_owned()))
        );
        assert_eq!(overlay_message(&Outcome::NothingHeard), None);
        assert_eq!(overlay_message(&Outcome::Cancelled), None);
    }

    #[tokio::test]
    async fn history_never_claims_to_have_kept_audio() {
        // Nothing on the dictation path retains the recording, so `has_audio`
        // must not say otherwise -- a row claiming audio that is not there sends
        // the user looking for a file that never existed.
        let db = Db::open_in_memory().await.unwrap();
        let id = DbHistory::new(db.clone())
            .record(HistoryEntry {
                text: "x".to_owned(),
                raw_text: None,
                provider: None,
                model: None,
                duration_ms: None,
                error: None,
                failed: false,
                kept_minutes: None,
            })
            .await
            .unwrap();

        assert!(
            !transcriptions::get(db.pool(), id)
                .await
                .unwrap()
                .unwrap()
                .has_audio
        );
    }

    #[test]
    fn insertion_reports_whether_this_platform_can_do_it_at_all() {
        // On Windows this is supported; elsewhere it is honestly not, and the
        // settings screen has to be able to say so rather than failing at the
        // end of a dictation.
        let inserter = ClipboardInserter::new();
        assert_eq!(inserter.is_supported(), cfg!(target_os = "windows"));
    }

    #[tokio::test]
    async fn an_unsupported_platform_refuses_insertion_without_promising_a_history_row() {
        if ClipboardInserter::new().is_supported() {
            return;
        }
        let err = ClipboardInserter::new().insert("hello").await.unwrap_err();
        assert!(matches!(
            err,
            DictationError::Insertion(InsertionFailure::Unsupported)
        ));
        assert!(!err.to_string().contains("history"));
    }

    #[tokio::test]
    async fn cleanup_returns_the_transcript_unchanged_when_it_is_switched_off() {
        // Off is the default, and the raw transcript is the right answer rather
        // than an error.
        let policy = NetworkPolicy::new().unwrap();
        let credentials: Arc<dyn CredentialStore> =
            Arc::new(kw_security::MemoryCredentialStore::new());
        let cleanup = ModelCleanup::new(
            policy,
            credentials,
            Arc::new(RwLock::new(None)),
            crate::local_llm::LocalEndpoint::default(),
        );

        assert_eq!(cleanup.clean("um, hello there").await, "um, hello there");
    }

    #[tokio::test]
    async fn the_microphone_thread_answers_even_with_no_microphone() {
        let gate = Arc::default();
        let recorder = MicRecorder::spawn_with(gate, |_| Err("invented missing microphone".into()));
        let answer = tokio::time::timeout(std::time::Duration::from_secs(2), recorder.start())
            .await
            .unwrap();
        assert!(matches!(answer, Err(DictationError::Microphone(_))));
        recorder.cancel().await;
    }

    #[tokio::test]
    async fn microphone_check_refuses_dictation_before_the_capture_factory_runs() {
        let gate = Arc::new(crate::capture_interlock::CaptureInterlock::default());
        let checking = gate.check().unwrap();
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let recorder = MicRecorder::spawn_with(Arc::clone(&gate), {
            let opened = Arc::clone(&opened);
            move |_| {
                opened.store(true, std::sync::atomic::Ordering::Release);
                Err("invented missing microphone".into())
            }
        });
        assert!(recorder.start().await.is_err());
        assert!(!opened.load(std::sync::atomic::Ordering::Acquire));
        drop(checking);
        assert!(recorder.start().await.is_err());
        assert!(opened.load(std::sync::atomic::Ordering::Acquire));
    }

    /// Explicit opt-in hardware smoke; the ordinary thread reply proof above uses a fake factory.
    #[tokio::test]
    #[ignore = "opens the real microphone"]
    async fn a_real_microphone_thread_answers_or_reports_open_failure() {
        let recorder = MicRecorder::spawn();
        let answer = tokio::time::timeout(std::time::Duration::from_secs(10), recorder.start())
            .await
            .expect("microphone driver answered");
        match answer {
            Ok(()) => recorder.cancel().await,
            Err(error) => assert!(matches!(error, DictationError::Microphone(_))),
        }
    }

    /// A recording that starts hands its level to the meter once, and that
    /// level ends with the recording (KNEG-371). Like the test above it opens
    /// the real default microphone where there is one, and is ignored for
    /// the same reason; on a machine with none, the start fails and nothing
    /// is handed over.
    #[tokio::test]
    #[ignore = "opens the real microphone"]
    async fn a_started_recording_hands_its_level_over_and_it_ends_with_the_recording() {
        let handed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = MicRecorder::spawn().with_on_level({
            let handed = Arc::clone(&handed);
            move |reader| handed.lock().unwrap().push(reader)
        });

        if recorder.start().await.is_err() {
            assert!(handed.lock().unwrap().is_empty(), "no recording, no level");
            return;
        }
        let reader = {
            let handed = handed.lock().unwrap();
            assert_eq!(handed.len(), 1, "one level per recording started");
            handed[0].clone()
        };
        assert!(reader.take().is_some(), "the recording is running");

        recorder.cancel().await;
        // `cancel` is a message to the microphone thread, which drops the
        // capture when it reads it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while reader.take().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the level outlived the cancelled recording"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn finishing_without_starting_is_an_error_rather_than_a_hang() {
        let recorder = MicRecorder::spawn();
        let err = recorder.finish().await.unwrap_err();
        assert!(err.to_string().contains("not open"), "{err}");
    }

    #[tokio::test]
    async fn cancelling_twice_is_harmless() {
        let recorder = MicRecorder::spawn();
        recorder.cancel().await;
        recorder.cancel().await;
    }

    #[test]
    fn the_chosen_device_reads_back() {
        let recorder = MicRecorder::spawn();
        assert_eq!(recorder.preferred_device(), None);
        recorder.set_device(Some("USB mic".to_owned()));
        assert_eq!(recorder.preferred_device(), Some("USB mic".to_owned()));
    }
}
