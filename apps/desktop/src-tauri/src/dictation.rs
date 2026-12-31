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

mod capture;
pub use capture::*;
mod recognition;
pub use recognition::*;
mod delivery;
pub use delivery::*;
mod routing;
pub use routing::*;

use std::sync::{mpsc, Arc, RwLock};
use ts_rs::TS;

use kw_app_core::dictation::{
    Capture, Cleanup, CutShort, DictationError, History, HistoryEntry, Inserter, InsertionFailure,
    InsertionResult, Recorder, Retried, SessionState, StateSink, Transcribed, Transcriber,
};
use kw_network_policy::{DestinationChange, NetworkPolicy};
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

/// What the floating microphone is told of a dictation cut short: why, and
/// never the text (KNEG-602, KNEG-708).
pub const OVERLAY_NOTICE_EVENT: &str = "overlay-dictation-notice";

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
        crate::persistent_overlay::state_changed(&self.app, state);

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
    pub transcription_ready: kw_transcription_core::sherpa::ready::KeepReady,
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
    /// How cleanup starts that server when it isn't running.
    pub generation_start: Arc<dyn crate::local_llm::StartText>,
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
    incidents: crate::diagnostics::Incidents,
    processing: kw_network_policy::ProcessingPolicy,
    recognition: Arc<RouteTranscriber>,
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
            transcription_ready: local_ready,
            transcription_revive: local_revive,
            transcription_switching: switching,
            transcription_users: local_users,
            generation: local_llm,
            generation_start,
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

        let processing = policy.processing().clone();
        let recognition = Arc::new(
            RouteTranscriber::new(
                policy.clone(),
                Arc::clone(&credentials),
                local_port,
                local_model,
                local_sherpa,
                local_revive,
                local_users,
            )
            .with_db(db.clone())
            .with_ready(local_ready),
        );
        let incidents = crate::diagnostics::Incidents::for_app(&app);
        let session = kw_app_core::dictation::Dictation::new(
            Arc::clone(&recorder) as Arc<dyn Recorder>,
            recognition.clone(),
            Arc::new(ModelCleanup::new(
                policy,
                credentials,
                Arc::clone(&cleanup),
                local_llm,
                generation_start,
            )),
            Arc::new(ClipboardInserter::new()),
            Arc::new(DbHistory::new(db.clone())),
            Arc::new(EventSink::new(app, state)),
        );

        Self {
            incidents,
            session: Arc::new(session),
            processing,
            recognition,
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

    /// Where speech goes now, checked before any is sent or recorded.
    ///
    /// Hold the first half until the session is no longer idle: route writers
    /// use the same gate, so the destination cannot change in between.
    async fn destination(&self) -> Result<(DestinationChange, Transport), String> {
        if let Some(refusal) = start_refusal(self.switching.in_progress()) {
            return Err(refusal);
        }
        let settings = self
            .processing
            .dictation_settings()
            .map_err(|e| e.to_string())?;
        let route = resolve_saved_route(&self.db).await.map_err(|error| {
            self.incidents
                .annotate(crate::diagnostics::Issue::Destination, &error)
        })?;
        self.processing
            .ensure(route.on_device())
            .map_err(|e| e.to_string())?;
        if matches!(route, Transport::Local { .. }) {
            self.recognition
                .check_local_choice(&self.db)
                .await
                .map_err(|error| {
                    self.incidents
                        .annotate(crate::diagnostics::Issue::Destination, &error)
                })?;
        }
        Ok((settings, route))
    }

    /// Transcribe a recording that failed, with the service chosen now.
    /// `false` when it heard no words, and the recording is still kept.
    pub async fn retry(&self, id: u64) -> Result<bool, String> {
        if crate::automation::exiting() {
            return Err("KnegisWhisper is closing.".to_owned());
        }
        let (_settings, route) = self.destination().await?;
        match self.session.retry(id, &route).await {
            Ok(result) => Ok(result == Retried::Transcribed),
            Err(DictationError::NotRecording) => {
                Err("This recording is no longer kept.".to_owned())
            }
            Err(error @ DictationError::Busy) => Err(error.to_string()),
            Err(_) => Err(self.incidents.explain(crate::diagnostics::Issue::Provider)),
        }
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
                let (_starting, route) = self.destination().await?;
                self.session
                    .start_recording_on(route)
                    .await
                    .map(Pressed::Started)
                    .map_err(|err| self.incidents.start_dictation(&err))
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
        let outcome = self
            .session
            .finish_at_recorded_destination(generation)
            .await;
        Ok(self.incidents.finish_dictation(outcome))
    }

    /// Throw away the recording.
    pub async fn cancel(&self) -> kw_app_core::dictation::Outcome {
        self.session.cancel().await
    }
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
) -> Option<(u64, String, Option<String>)> {
    runtime.session.pending_paste(dismiss)
}

/// The oldest recording that could not be transcribed: its id and length in
/// milliseconds. `discard` first throws that one away.
#[tauri::command]
pub fn dictation_kept_recording(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    discard: Option<u64>,
) -> Option<(u64, u64)> {
    runtime.session.kept_recording(discard)
}

/// Transcribe a kept recording. The text then waits in
/// [`dictation_pending_paste`]; `false` when no words were heard.
#[tauri::command]
pub async fn dictation_retry(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    id: u64,
) -> Result<bool, String> {
    runtime.retry(id).await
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
                at: SessionState::Idle,
                message,
                history_id: None,
            }
        }
    };
    let message = overlay_message(&outcome);
    let has_message = message.is_some();
    let told = match message {
        Some(OverlayMessage::Failed(message)) => {
            crate::window_ipc::deliver(app, "overlay", "overlay-dictation-error", &message)
        }
        Some(OverlayMessage::CutShort(why)) => {
            crate::window_ipc::deliver(app, "overlay", OVERLAY_NOTICE_EVENT, &why)
        }
        None => Ok(()),
    };
    match told {
        Ok(()) if has_message => crate::persistent_overlay::message_sent(app),
        Ok(()) => {}
        Err(err) => tracing::warn!(error = %err, "could not report to the overlay"),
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
    /// It was typed, but holds less than was said (KNEG-602). The
    /// dashboard may be on another page or hidden in the tray, and this is
    /// the surface that is in view while dictating.
    CutShort(CutShort),
}

/// Failures and a cut, nothing else: a successful dictation's text stays in
/// the dashboard.
fn overlay_message(outcome: &kw_app_core::dictation::Outcome) -> Option<OverlayMessage> {
    match outcome {
        kw_app_core::dictation::Outcome::Failed { message, .. } => {
            Some(OverlayMessage::Failed(message.clone()))
        }
        kw_app_core::dictation::Outcome::Inserted {
            cut_short: Some(why),
            ..
        } => Some(OverlayMessage::CutShort(*why)),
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
mod tests;
