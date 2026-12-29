//! The `sherpa-onnx-online-websocket-server` lifecycle: the runtime behind the
//! `local-streaming` meeting provider.
//!
//! One supervisor, not a second one. `kw_sidecar::process::start` allocates the
//! port, spawns the child, waits for it to answer and — since `watch_for_death`
//! landed for KNEG-96 — says so when it dies unasked. Everything here is the
//! arguments and the readiness probe.
//!
//! # No download
//!
//! `sherpa-onnx-online-websocket-server` is in the same archive as
//! `sherpa-onnx-offline` and is extracted beside it, so installing a Parakeet
//! model under `Settings > Transcription > Local` already puts this on disk.
//! The `sherpa-stream` entry in `config/sidecars.json` says so in its targets
//! rather than describing a second 24 MB download this code does not do; what it
//! supplies is the port range and the command fragment the reaper needs.
//!
//! # Readiness is a WebSocket handshake, not a TCP connect
//!
//! There is no health endpoint — this is a WebSocket server, not an HTTP one, so
//! [`kw_sidecar::HttpHealth`] does not apply. A bare TCP connect would answer
//! "something is listening", which a half-initialised server also answers. The
//! probe completes a real handshake and closes, which is the same thing the
//! client does a moment later.
//!
//! # What is never logged
//!
//! The server writes recognised text to **stdout**, and `process::start` sends
//! stdout to `Stdio::null()` for exactly that reason — its own comment says so.
//! `--log-file` is pointed at the temp directory rather than left at its default
//! of `./log.txt` beside the executable; the file was measured on 2026-09-01
//! carrying websocketpp transport errors and no recognition output, but "what it
//! writes today" is not a guarantee, and a log this application does not choose
//! the location of is one it cannot make promises about.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kw_provider_registry::SherpaModel;
use kw_sidecar::{process, Catalog, Launch, PidStore, Running, StartTimings};
use kw_storage::paths;

/// The sidecar id in `config/sidecars.json` for the streaming server.
const SIDECAR: &str = "sherpa-stream";

/// The sidecar whose install directory actually holds the binary.
const INSTALLED_BY: &str = "sherpa";

/// The executable, without a platform suffix.
const EXECUTABLE: &str = "sherpa-onnx-online-websocket-server";

/// Which streaming model the meeting provider should use, across restarts.
pub const STREAM_MODEL_KEY: &str = "meetings.streamModel";

/// How long a loaded streaming model is kept warm after its meeting ends.
const IDLE_STOP: Duration = Duration::from_secs(5 * 60);

/// The right to use the streaming server for one meeting. Dropping it, however
/// the meeting ended or failed to start, stops the server after five idle
/// minutes.
///
/// The generation keeps an idle timer belonging to an earlier meeting from
/// stopping the server under a later one.
#[must_use = "the streaming server may stop once this is dropped"]
pub struct StreamLease {
    generation: u64,
    inner: Arc<StreamInner>,
}

impl std::fmt::Debug for StreamLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamLease")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Drop for StreamLease {
    fn drop(&mut self) {
        // The state's lock is async, so a drop can't take it here. A meeting
        // that starts before this task runs has a newer generation, and the
        // release is then ignored.
        tauri::async_runtime::spawn(release(Arc::clone(&self.inner), self.generation));
    }
}

#[derive(Default)]
struct StreamState {
    running: Option<Running>,
    port: Option<u16>,
    model: Option<String>,
    generation: u64,
    /// The generation of the meeting using the server.
    lease: Option<u64>,
}

impl StreamState {
    fn acquire_lease(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.lease = Some(self.generation);
        self.generation
    }

    fn release_lease(&mut self, generation: u64) -> bool {
        if self.lease != Some(generation) {
            return false;
        }
        self.lease = None;
        true
    }

    fn timer_is_current(&self, generation: u64) -> bool {
        self.lease.is_none() && self.generation == generation
    }

    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.lease = None;
    }

    fn forget(&mut self) {
        self.port = None;
        self.model = None;
    }
}

struct StreamInner {
    pids: PidStore,
    state: tokio::sync::Mutex<StreamState>,
}

/// The running streaming server, if there is one.
pub struct SherpaStream {
    catalog: Catalog,
    /// Process state and lease state share one lock. An idle timer must decide
    /// that its generation is still idle and take the process under the same
    /// lock; otherwise a later meeting can acquire between the check and stop.
    inner: Arc<StreamInner>,
}

impl std::fmt::Debug for SherpaStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SherpaStream")
            .field(
                "port",
                &self.inner.state.try_lock().ok().and_then(|s| s.port),
            )
            .finish_non_exhaustive()
    }
}

impl SherpaStream {
    /// Load the catalogue and prepare, without touching the network or disk.
    pub fn new() -> Result<Self, String> {
        let catalog = Catalog::shipped().map_err(|err| err.to_string())?;
        Ok(Self {
            catalog,
            inner: Arc::new(StreamInner {
                pids: PidStore::new(&paths::data_dir()),
                state: tokio::sync::Mutex::new(StreamState::default()),
            }),
        })
    }

    /// Clear bookkeeping left before startup. Only the launcher owns process lifetime.
    pub async fn reap_stale(&self) {
        kw_sidecar::reap::discard_stale_record(&self.inner.pids, SIDECAR);
    }

    /// Start the server on `model_id`, and answer with the port it came up on.
    ///
    /// A healthy process on the same model is reused. A cached port is not
    /// evidence of a live server: the provider can exit between meetings.
    pub async fn start(&self, model_id: &str) -> Result<(u16, StreamLease), String> {
        let mut held = self.inner.state.lock().await;
        if held.model.as_deref() == Some(model_id) && held.running.is_some() {
            let port = held.port.ok_or_else(|| {
                "the streaming server is running without a published port".to_owned()
            })?;
            let alive = match held.running.as_mut() {
                Some(running) => running.is_running().await,
                None => false,
            };
            let ready = alive
                && tokio::time::timeout(
                    Duration::from_secs(2),
                    kw_sidecar::Health::is_ready(&WebSocketHealth, port),
                )
                .await
                .unwrap_or(false);
            if ready {
                return Ok((port, self.lease(&mut held)));
            }
            tracing::warn!(
                port,
                alive,
                "replacing an unavailable streaming server at meeting start"
            );
        }

        let spec = self
            .catalog
            .get(SIDECAR)
            .ok_or_else(|| format!("{SIDECAR} is not in the sidecar catalogue"))?;

        let executable = installed().ok_or_else(|| {
            "the sherpa-onnx runtime is not installed. Install a local model under Settings > \
             Transcription > Local first -- the streaming server ships in the same archive."
                .to_owned()
        })?;

        require_loopback_bind_support(&executable).await?;

        let model = model_named(model_id)?;
        let files = model_files(&model)?;

        let chosen = process::server_port(spec)?;

        let launch = Launch {
            executable,
            args: build_args(&files, chosen, &log_path()?),
            port: chosen,
        };

        // A different model means a different server. Stopped before the new one
        // is started rather than after: two of these hold two copies of a 630 MB
        // model, and the port allocator would happily give the second one a
        // different port and leave the first running.
        held.invalidate();
        process::stop_managed(&mut held.running, &self.inner.pids).await;
        held.forget();

        let running = process::start(
            spec,
            &launch,
            &self.inner.pids,
            &WebSocketHealth,
            StartTimings::default(),
        )
        .await
        .map_err(|err| err.to_string())?;

        // Published only once it has answered a handshake, so a meeting never
        // routes to a server still loading its model.
        held.port = Some(chosen);
        held.model = Some(model_id.to_owned());
        held.running = Some(running);
        Ok((chosen, self.lease(&mut held)))
    }

    fn lease(&self, held: &mut StreamState) -> StreamLease {
        StreamLease {
            generation: held.acquire_lease(),
            inner: Arc::clone(&self.inner),
        }
    }

    /// A lease with no server behind it, for a meeting whose provider is fake.
    #[cfg(test)]
    pub(crate) async fn lease_without_server(&self) -> StreamLease {
        self.lease(&mut *self.inner.state.lock().await)
    }

    #[cfg(test)]
    pub(crate) async fn is_leased(&self) -> bool {
        self.inner.state.lock().await.lease.is_some()
    }
}

/// Release one meeting's use and stop the server after five idle minutes.
async fn release(inner: Arc<StreamInner>, generation: u64) {
    if !inner.state.lock().await.release_lease(generation) {
        return;
    }
    tokio::time::sleep(IDLE_STOP).await;
    let mut held = inner.state.lock().await;
    if !held.timer_is_current(generation) {
        return;
    }

    // The current-generation check and taking the process are one
    // critical section. A new meeting cannot acquire in between them.
    if let Some(running) = held.running.take() {
        tracing::info!(
            idle_minutes = IDLE_STOP.as_secs() / 60,
            "stopping the streaming model server after being idle"
        );
        running.stop(&inner.pids).await.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "could not stop the streaming server cleanly");
        });
    }
    held.forget();
}

/* --------------------------------------------------------------- the pieces */

/// The four files a sherpa online transducer needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFiles {
    pub tokens: PathBuf,
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub joiner: PathBuf,
}

/// The command line, pure so it can be read in a test rather than in a spawn.
///
/// Every flag was taken from the real `--help` on 2026-09-01, not from the
/// project's documentation site.
#[must_use]
pub fn build_args(files: &ModelFiles, port: u16, log: &std::path::Path) -> Vec<String> {
    vec![
        "--host=127.0.0.1".to_owned(),
        format!("--port={port}"),
        format!("--tokens={}", files.tokens.display()),
        format!("--encoder={}", files.encoder.display()),
        format!("--decoder={}", files.decoder.display()),
        format!("--joiner={}", files.joiner.display()),
        // Two sockets per meeting, one per capture, and the default is 3. Five
        // leaves headroom for both to decode at once without letting the pool
        // grow unbounded on a machine with many cores.
        "--num-work-threads=5".to_owned(),
        // Away from its default of `./log.txt`, which is beside the executable
        // in the sidecar directory. See the module documentation.
        format!("--log-file={}", log.display()),
    ]
}

/// Refuse to launch server builds that cannot enforce the local-only boundary.
///
/// v1.13.4 does not expose a bind-address option and listens on every interface.
/// Probing the executable keeps that unsafe build from being started while also
/// allowing a patched sidecar with the expected option to restore streaming
/// without weakening this check.
async fn require_loopback_bind_support(executable: &std::path::Path) -> Result<(), String> {
    if loopback_bind_supported(executable).await? {
        Ok(())
    } else {
        Err(
            "the installed streaming server cannot bind to loopback only; refusing to expose \
             its unauthenticated WebSocket service on the network"
                .to_owned(),
        )
    }
}

/// Whether `executable`'s `--help` offers a host option. The one check, made by
/// the guard above before every start and, cached, for the screen below.
async fn loopback_bind_supported(executable: &std::path::Path) -> Result<bool, String> {
    let mut command = tokio::process::Command::new(executable);
    command.arg("--help");
    probe_options(&mut command, Duration::from_secs(5)).await
}

async fn probe_options(
    command: &mut tokio::process::Command,
    budget: Duration,
) -> Result<bool, String> {
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                                         // Cancellation of the outer provider build also reaps this child.
    let output = tokio::time::timeout(budget, command.kill_on_drop(true).output())
        .await
        .map_err(|_| "Timed out checking the streaming server's loopback support.".to_owned())?
        .map_err(|err| format!("could not inspect the streaming server options: {err}"))?;
    let mut help = output.stdout;
    help.extend_from_slice(&output.stderr);
    Ok(help_supports_loopback_bind(&String::from_utf8_lossy(&help)))
}

/// The installed server and the answer it gave, keyed by its path, length and
/// modification time, so that the answer is asked again when it is replaced.
type BindAnswer = (PathBuf, u64, Option<std::time::SystemTime>, bool);
static BIND_ANSWER: std::sync::Mutex<Option<BindAnswer>> = std::sync::Mutex::new(None);

/// For the Meetings page: whether the installed streaming server can be kept
/// to this computer, so that a server the guard will refuse reads as needing
/// setup before Start rather than failing at it (KNEG-485). `None` when no
/// server is installed or its help could not be read. Cached, because the
/// status is read on every page that shows a local model; the guard itself is
/// not, and asks before every start.
pub async fn installed_binds_loopback() -> Option<bool> {
    let executable = installed()?;
    let meta = std::fs::metadata(&executable).ok()?;
    let (length, modified) = (meta.len(), meta.modified().ok());
    if let Ok(held) = BIND_ANSWER.lock() {
        if let Some((path, len, at, answer)) = held.as_ref() {
            if *path == executable && *len == length && *at == modified {
                return Some(*answer);
            }
        }
    }
    let answer = loopback_bind_supported(&executable).await.ok()?;
    if let Ok(mut held) = BIND_ANSWER.lock() {
        *held = Some((executable, length, modified, answer));
    }
    Some(answer)
}

fn help_supports_loopback_bind(help: &str) -> bool {
    help.split_ascii_whitespace()
        .any(|word| word == "--host" || word.starts_with("--host="))
}

/// Where the server's own log goes.
fn log_path() -> Result<PathBuf, String> {
    Ok(paths::audio_temp_dir()
        .map_err(|e| e.to_string())?
        .join("sherpa-stream.log"))
}

/// Find the streaming server, which lives in the `sherpa` sidecar's directory.
fn installed() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        format!("{EXECUTABLE}.exe")
    } else {
        EXECUTABLE.to_owned()
    };
    let path = paths::sidecar_dir().path.join(INSTALLED_BY).join(name);
    path.is_file().then_some(path)
}

/// Look one streaming model up in the registry.
fn model_named(id: &str) -> Result<SherpaModel, String> {
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;
    let model = registry
        .local_asr
        .sherpa
        .iter()
        .find(|m| m.id == id)
        .cloned()
        .ok_or_else(|| format!("no local model called {id:?} is in the registry"))?;

    if !model.streaming {
        // Refused rather than started. An offline transducer handed to the
        // streaming server produces a server that starts, accepts a socket and
        // transcribes nothing -- the failure this whole module is arranged to
        // avoid.
        return Err(format!(
            "{} is an offline model. The streaming server needs a streaming one.",
            model.name
        ));
    }
    Ok(model)
}

/// The four files, or a refusal naming what is missing.
fn model_files(model: &SherpaModel) -> Result<ModelFiles, String> {
    let dir = kw_transcription_core::sherpa_models::model_dir(&models_root()?, model);
    let found = kw_transcription_core::sherpa::discover_transducer_files(&dir)
        .map_err(|err| format!("the files for {} could not be read: {err}", model.id))?;

    Ok(ModelFiles {
        tokens: found.tokens,
        encoder: found.encoder,
        decoder: found.decoder,
        joiner: found.joiner,
    })
}

/// Where sherpa models are kept. The same root `local_asr` installs into.
fn models_root() -> Result<PathBuf, String> {
    paths::model_cache_dir()
        .map(|cache| cache.path.join("sherpa"))
        .map_err(|e| e.to_string())
}

/* ------------------------------------------------------------------- health */

/// Ready when a WebSocket handshake completes.
///
/// Not a TCP connect: something listening and something able to speak the
/// protocol are different claims, and the second is the one a meeting depends
/// on. Not an HTTP GET either — there is no health endpoint, and a bare GET
/// against a WebSocket server is a 400 that would read as unhealthy forever.
struct WebSocketHealth;

#[async_trait::async_trait]
impl kw_sidecar::Health for WebSocketHealth {
    async fn is_ready(&self, port: u16) -> bool {
        let Ok(peer) = kw_network_policy::managed_peer::ManagedPeer::for_port(port) else {
            return false;
        };
        self.is_ready_for(port, &peer).await
    }

    async fn is_ready_for(
        &self,
        port: u16,
        peer: &kw_network_policy::managed_peer::ManagedPeer,
    ) -> bool {
        let address = format!("ws://{}:{port}/", std::net::Ipv4Addr::LOCALHOST);
        let Ok(stream) = peer.connect().await else {
            return false;
        };
        match tokio_tungstenite::client_async(address, stream).await {
            Ok((socket, _)) => {
                // Closed rather than dropped, so the readiness probe does not
                // leave the server holding a decoder for a session that never
                // sent anything.
                let mut socket = socket;
                let _ = socket.close(None).await;
                true
            }
            Err(_) => false,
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

    fn files() -> ModelFiles {
        ModelFiles {
            tokens: PathBuf::from("/m/tokens.txt"),
            encoder: PathBuf::from("/m/encoder.onnx"),
            decoder: PathBuf::from("/m/decoder.onnx"),
            joiner: PathBuf::from("/m/joiner.onnx"),
        }
    }

    #[test]
    fn the_arguments_are_the_ones_the_real_help_declares() {
        // Read off `sherpa-onnx-online-websocket-server --help` on 2026-09-01,
        // not off the documentation site. A flag this server does not know is
        // not ignored -- sherpa's option parser exits.
        let args = build_args(&files(), 8_250, std::path::Path::new("/tmp/s.log"));
        assert!(args.contains(&"--host=127.0.0.1".to_owned()), "{args:?}");
        assert!(args.contains(&"--port=8250".to_owned()), "{args:?}");
        assert!(args.iter().any(|a| a.starts_with("--tokens=")));
        assert!(args.iter().any(|a| a.starts_with("--encoder=")));
        assert!(args.iter().any(|a| a.starts_with("--decoder=")));
        assert!(args.iter().any(|a| a.starts_with("--joiner=")));
        for arg in &args {
            assert!(arg.starts_with("--"), "{arg} is not a flag");
        }
    }

    #[test]
    fn the_log_is_pointed_somewhere_this_application_chose() {
        // Left at its default the server writes `./log.txt` beside its own
        // executable, in the sidecar directory. Measured carrying only
        // transport errors, but a log whose location we do not choose is one we
        // cannot make promises about.
        let args = build_args(&files(), 8_250, std::path::Path::new("/tmp/s.log"));
        let log = args
            .iter()
            .find(|a| a.starts_with("--log-file="))
            .expect("the log file is always specified");
        assert_eq!(log, "--log-file=/tmp/s.log");
    }

    #[test]
    fn a_server_without_a_host_option_is_not_treated_as_loopback_safe() {
        assert!(!help_supports_loopback_bind(
            "Options:\n  --port=6006  The port on which the server will listen."
        ));
        assert!(help_supports_loopback_bind(
            "Options:\n  --host=127.0.0.1  The address on which to listen."
        ));
    }

    #[test]
    fn slow_help_fixture() {
        if std::env::var_os("KW_TEST_SLOW_HELP").is_some() {
            std::thread::sleep(Duration::from_secs(4));
        }
    }

    #[tokio::test]
    async fn a_stalled_help_probe_returns_before_activation_and_does_not_block_status() {
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "sherpa_stream::tests::slow_help_fixture"])
            .env("KW_TEST_SLOW_HELP", "1");
        let before = std::time::Instant::now();
        let probe = probe_options(&mut command, Duration::from_millis(400));
        let heartbeat = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            before.elapsed()
        };
        let (result, elapsed) = tokio::join!(probe, heartbeat);
        assert!(result.unwrap_err().contains("Timed out"));
        assert!(elapsed < Duration::from_secs(1));
        assert!(before.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_asked_for_its_options_is_not_an_answer() {
        // A regular file cannot contain an executable child.
        let missing = std::env::current_exe().unwrap().join("missing.exe");
        assert!(loopback_bind_supported(&missing).await.is_err());
        assert!(require_loopback_bind_support(&missing).await.is_err());
    }

    #[test]
    fn the_catalogue_has_the_streaming_sidecar_on_its_own_port_range() {
        let catalog = Catalog::shipped().expect("the shipped catalogue parses");
        let spec = catalog.get(SIDECAR).expect("sherpa-stream is declared");

        let range = spec
            .port_range()
            .expect("a server sidecar declares a port range");
        assert_eq!(range.first, 8_250);

        // Not overlapping the two servers that already exist, because two
        // sidecars sharing a range is a port collision that only appears when
        // both are running.
        for other in ["whisper", "llama"] {
            let theirs = catalog
                .get(other)
                .and_then(kw_sidecar::manifest::SidecarSpec::port_range)
                .expect("a range");
            assert!(
                range.first > theirs.last || range.last < theirs.first,
                "{SIDECAR} overlaps {other}"
            );
        }
    }

    #[test]
    fn an_offline_model_is_refused_rather_than_started() {
        // A Parakeet model handed to the streaming server produces a server
        // that starts, accepts a socket and transcribes nothing.
        let err = model_named("parakeet-unified-en-0.6b").expect_err("offline is refused");
        assert!(err.contains("offline"), "{err}");

        // And the streaming one is accepted, so the test is not passing
        // because every id is refused.
        let model = model_named("nemotron-speech-streaming-en-0.6b")
            .expect("a streaming model is accepted");
        assert!(model.streaming);
    }

    #[test]
    fn an_unknown_model_names_itself_in_the_refusal() {
        let err = model_named("not-a-model").expect_err("unknown is refused");
        assert!(err.contains("not-a-model"), "{err}");
    }

    #[test]
    fn a_released_lease_arms_only_its_own_generation() {
        let mut state = StreamState::default();
        let first = state.acquire_lease();
        assert!(state.release_lease(first));
        assert!(state.timer_is_current(first));

        let second = state.acquire_lease();
        assert!(!state.timer_is_current(first));
        assert!(!state.release_lease(first), "a stale release is ignored");
        assert_eq!(state.lease, Some(second));
    }

    #[test]
    fn an_explicit_stop_invalidates_an_armed_idle_timer() {
        let mut state = StreamState::default();
        let lease = state.acquire_lease();
        assert!(state.release_lease(lease));
        state.invalidate();
        assert!(!state.timer_is_current(lease));
    }

    #[tokio::test]
    async fn dropping_a_lease_gives_it_back_and_never_a_later_meetings() {
        let stream = SherpaStream::new().unwrap();
        let first = stream.lease_without_server().await;
        let second = stream.lease_without_server().await;

        // Run to its end rather than spawned, so there is nothing to wait for.
        release(Arc::clone(&stream.inner), first.generation).await;
        drop(first);
        assert!(
            stream.is_leased().await,
            "the later meeting keeps its lease"
        );

        drop(second);
        tokio::time::timeout(Duration::from_secs(5), async {
            while stream.is_leased().await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("dropping the lease gives it back");
    }
}
