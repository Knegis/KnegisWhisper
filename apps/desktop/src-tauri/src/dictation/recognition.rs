//! Route-specific transcription, local model borrowing and optional text cleanup.

use super::*;

/// Where the local model server is listening, when one is running.
///
/// Shared with the commands that start and stop it, so a dictation started a
/// moment after the server came up sees it.
pub type LocalPort = Arc<RwLock<Option<u16>>>;

/// How long a finished dictation waits while the speech engine changes its model
/// or is replaced. A model loads within a minute. Replacing the engine takes as
/// long as its download, which has no limit on its time (KNEG-731), so the
/// recording is then kept for another try.
const CHANGE_WAIT: std::time::Duration = std::time::Duration::from_secs(300);

/// Executes a resolved route.
pub struct RouteTranscriber {
    db: Option<Db>,
    policy: NetworkPolicy,
    credentials: Arc<dyn CredentialStore>,
    local_port: LocalPort,
    local_model: Arc<RwLock<Option<String>>>,
    local_sherpa: crate::local_asr::Selection,
    ready: Option<kw_transcription_core::sherpa::ready::KeepReady>,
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
            ready: None,
        }
    }

    pub fn with_db(mut self, db: Db) -> Self {
        self.db = Some(db);
        self
    }

    pub fn with_ready(mut self, ready: kw_transcription_core::sherpa::ready::KeepReady) -> Self {
        self.ready = Some(ready);
        self
    }

    /// Cheap readiness check for global shortcuts as well as button presses.
    /// Never hash gigabytes or start a new server on the hotkey path.
    pub(super) async fn check_local_choice(&self, db: &Db) -> Result<(), String> {
        if let Some(selected) = crate::local_asr::resolve(&self.local_sherpa) {
            if kw_storage::paths::model_cache_dir().is_err() {
                return Err(crate::local_model::NO_MODEL_FOLDER.into());
            }
            return selected.map(|_| ());
        }
        if self
            .local_port
            .read()
            .ok()
            .is_some_and(|port| port.is_some())
        {
            return Ok(());
        }
        crate::local_model::check_remembered(db).await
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
    /// that is running is waited for, up to [`CHANGE_WAIT`], so the port is the
    /// new model's, and none can begin until this dictation is done.
    pub(super) async fn whisper_server(
        &self,
    ) -> Result<(WhisperServer, crate::local_model::ServerUse), String> {
        let using = self
            .users
            .begin_within(crate::local_model::ServerUser::Dictation, CHANGE_WAIT)
            .await
            .ok_or("The speech engine was still being replaced after five minutes.")?;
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
    fn prepare(&self, route: &Transport) {
        if !matches!(route, Transport::Local { .. }) {
            return;
        }
        let Some(ready) = self.ready.clone() else {
            return;
        };
        let selected = Arc::clone(&self.local_sherpa);
        tokio::task::spawn_blocking(move || {
            if let Some(Ok(engine)) = crate::local_asr::resolve(&selected) {
                ready.prepare(&engine);
            }
        });
    }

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
                // Only dictation borrows a waiting CLI. Meetings use `local_engine`.
                let local = if let Some(engine) = crate::local_asr::resolve(&self.local_sherpa) {
                    let engine = engine.map_err(DictationError::Transcription)?;
                    let engine = match &self.ready {
                        Some(ready) => engine.keep_ready(ready.clone()),
                        None => engine,
                    };
                    (Some(Box::new(engine) as Box<dyn LocalTranscriber>), None)
                } else {
                    let (server, using) = self
                        .whisper_server()
                        .await
                        .map_err(DictationError::Transcription)?;
                    (
                        Some(Box::new(server) as Box<dyn LocalTranscriber>),
                        Some(using),
                    )
                };
                local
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
    starter: Arc<dyn crate::local_llm::StartText>,
}

/// How long a finished dictation waits for the local text model, which may be
/// loading or busy with a summary. After that the text goes in as it was said.
const LOCAL_WAIT: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 300 } else { 10_000 });

type Lease = tokio::sync::OwnedMutexGuard<()>;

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
        starter: Arc<dyn crate::local_llm::StartText>,
    ) -> Self {
        Self {
            policy,
            credentials,
            configured,
            local,
            starter,
        }
    }

    fn configured(&self) -> Option<(kw_reasoning_core::ChatRoute, String)> {
        self.configured.read().ok().and_then(|held| held.clone())
    }

    /// Bring the server up, on a task of its own: one that takes longer than a
    /// dictation waits is then up for the next. The lease comes back with it,
    /// and is held until then so nothing uses a server that is still loading.
    fn bring_up(&self, lease: Lease, model: String) -> tokio::task::JoinHandle<Option<Lease>> {
        let starter = Arc::clone(&self.starter);
        tokio::spawn(async move {
            match starter.start(&model).await {
                Ok(()) => Some(lease),
                Err(error) => {
                    tracing::warn!(%error, "could not start the local text model for cleanup");
                    None
                }
            }
        })
    }

    /// The local server and the right to use it, or `None` when it can't be
    /// had within [`LOCAL_WAIT`].
    async fn local_server(&self, model: String) -> Option<(Lease, kw_reasoning_core::LocalServer)> {
        let ready = async {
            let lease = self.local.request_lease().await;
            let lease = self.bring_up(lease, model).await.ok()??;
            // The read is how a use is recorded.
            Some((lease, self.local.server()?))
        };
        tokio::time::timeout(LOCAL_WAIT, ready).await.ok()?
    }
}

#[async_trait::async_trait]
impl Cleanup for ModelCleanup {
    /// Load the local model while the person speaks, so that it is there when
    /// they finish.
    fn prepare(&self) {
        let Some((kw_reasoning_core::ChatRoute::Local, model)) = self.configured() else {
            return;
        };
        // Held means that a server is up, or on its way.
        if let Some(lease) = self.local.free_lease() {
            // A use, so that it doesn't stop for idleness meanwhile.
            let _ = self.local.server();
            drop(self.bring_up(lease, model));
        }
    }

    async fn clean(&self, text: &str) -> String {
        let Some((route, model)) = self.configured() else {
            // Off. The raw transcript is the answer, not a failure.
            return text.to_owned();
        };

        let Ok(registry) = kw_provider_registry::registry() else {
            return text.to_owned();
        };

        // Only the local route is handed the server and its key.
        let (_lease, local) = if matches!(route, kw_reasoning_core::ChatRoute::Local) {
            let Some((lease, server)) = self.local_server(model.clone()).await else {
                tracing::warn!("cleanup skipped: the local text model was not ready in time");
                return text.to_owned();
            };
            (Some(lease), Some(server))
        } else {
            (None, None)
        };

        // `Chat::cleanup` is already infallible by contract: it returns the
        // original on any failure, because a cleanup that errors must not lose
        // the transcript.
        kw_reasoning_core::Chat::new(&self.policy, self.credentials.as_ref())
            .with_local_server(local)
            .cleanup(registry, &route, &model, text)
            .await
    }
}
