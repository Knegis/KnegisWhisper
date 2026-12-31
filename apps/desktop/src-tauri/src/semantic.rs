//! Search by meaning (KNEG-73): the embedding model, its server, the index
//! worker and the commands.
//!
//! Off until the person turns it on and installs the model (BGE-M3, 635 MB,
//! `config/embedding-model.json`). Then a worker embeds every transcript row
//! into `note_row_vectors` (`kw_notes_core::semantic` holds the index and its
//! rules), and the title bar's search asks for the rows closest in meaning.
//!
//! The model runs in the pinned llama.cpp server -- the one local text models
//! already use -- started in embedding mode as a second process on its own
//! loopback port, with its own per-start key, and stopped after a few idle
//! minutes. Nothing leaves the computer: the only network request is the
//! person's own download of the model, through the same verified path local
//! text models use.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use kw_network_policy::managed_peer::ManagedPeer;
use kw_network_policy::NetworkPolicy;
use kw_notes_core::semantic::{self, IndexCounts, MeaningHit};
use kw_security::Secret;
use kw_sidecar::process::{self, HttpHealth, Launch, Running};
use kw_sidecar::{catalog::Catalog, pid::PidStore};
use kw_storage::{paths, Db};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter as _, Manager as _, State};
use tokio::sync::{watch, Mutex, Notify};
use ts_rs::TS;

use crate::local_llm::{download_gguf, gguf_url, DigestCheck, SizeCheck};
use crate::state::AppState;

/// Whether search by meaning is on. Off by default.
pub const SETTING: &str = "search.semantic";
/// The index or the install moved; the screen reads the status again.
pub const EVENT: &str = "semantic-changed";
const SIDECAR: &str = "llama";
/// How close a row must be to be shown, measured on 2026-12-05: unrelated rows
/// scored 0.40 to 0.50 against a question, and the wanted row was in the top
/// two of eight English and Swedish questions at scores from 0.41 to 0.76.
/// Low on purpose: the list is ranked, and a person reads the top few.
const FLOOR: f32 = 0.42;
/// Rows embedded per request.
const BATCH: usize = 32;
/// A row is embedded from its first characters only. bge-m3 reads 8192
/// tokens, but one slot of this server reads 4096, and a row past a few
/// sentences is mostly noise for a question about what was said.
const MAX_CHARS: usize = 2000;
/// The server stops after this long with nothing asked of it.
const IDLE: Duration = Duration::from_secs(300);
/// How often a download's progress is announced.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Why a server start was refused: search by meaning went off meanwhile.
const TURNED_OFF: &str = "Search by meaning was turned off.";

/// The model, from `config/embedding-model.json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pin {
    pub id: String,
    pub name: String,
    pub hf_repo: String,
    pub revision: String,
    pub file_name: String,
    pub sha256: String,
    pub sha256_measured: bool,
    pub size_bytes: u64,
}

/// The pinned model. Parsed once; the file ships with the build.
pub fn pin() -> &'static Pin {
    static PIN: OnceLock<Pin> = OnceLock::new();
    PIN.get_or_init(|| {
        #[allow(clippy::expect_used)]
        serde_json::from_str(include_str!("../../../../config/embedding-model.json"))
            .expect("config/embedding-model.json is checked by a test")
    })
}

fn model_path() -> Result<std::path::PathBuf, String> {
    paths::model_cache_dir()
        .map(|cache| cache.path.join(&pin().file_name))
        .map_err(|e| e.to_string())
}

/// Whether the model file is there. Not without a folder to look in.
fn installed() -> bool {
    model_path().is_ok_and(|path| path.exists())
}

/// What the screen shows.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SemanticStatus {
    pub enabled: bool,
    /// The model file is there.
    pub installed: bool,
    pub model_name: String,
    pub size_bytes: u64,
    /// Bytes written and expected, while it downloads.
    pub installing: Option<(u64, Option<u64>)>,
    /// The last thing that went wrong, until something works again.
    pub error: Option<String>,
    pub counts: IndexCounts,
}

struct Server {
    running: Running,
    port: u16,
    peer: ManagedPeer,
    key: Secret,
}

/// The runtime: one embedding server at most, and the worker's wake-up.
pub struct Semantic {
    catalog: Catalog,
    policy: NetworkPolicy,
    pids: PidStore,
    server: Mutex<Option<Server>>,
    last_used: std::sync::Mutex<Instant>,
    wake: Notify,
    installing: std::sync::Mutex<Option<(u64, Option<u64>)>>,
    error: std::sync::Mutex<Option<String>>,
    counts: IndexCountsKept,
    // The title bar owns one search at a time. This is separate from the
    // persistent index generation and never interrupts background indexing.
    search_turn: watch::Sender<u64>,
}

/// The index counts the status shows while a pass or a download runs (KNEG-593).
///
/// Counting reads and hashes every row of every note, and both a pass (after
/// each batch) and a download (four times a second) have the screen re-read
/// the status. So while either runs, a count is kept and each batch's stored
/// rows are added to it; once nothing runs, the next status counts afresh,
/// which also corrects any drift from notes edited meanwhile.
#[derive(Debug, Default)]
struct CountCache {
    /// Passes and downloads running now.
    busy: usize,
    counts: Option<IndexCounts>,
}

impl CountCache {
    fn begin(&mut self) {
        self.busy += 1;
    }

    fn end(&mut self) {
        self.busy = self.busy.saturating_sub(1);
        if self.busy == 0 {
            self.counts = None;
        }
    }

    /// What to show without counting, while something runs and has been counted.
    fn cached(&self) -> Option<IndexCounts> {
        self.counts.filter(|_| self.busy > 0)
    }

    /// Kept only while something runs; otherwise the next status counts again.
    fn remember(&mut self, counts: IndexCounts) {
        if self.busy > 0 {
            self.counts = Some(counts);
        }
    }

    /// A store wrote vectors for `rows` rows that had none current.
    fn stored(&mut self, rows: usize) {
        if let Some(counts) = &mut self.counts {
            counts.indexed = (counts.indexed + rows).min(counts.total);
        }
    }
}

/// [`CountCache`], and the gate that makes a count and a store take turns.
///
/// A count taken while a batch was being stored could already include that
/// batch, which would then be added twice, or miss it, which would then never
/// be added. So counting and storing each hold the gate: a count is always of
/// a state between stores, and every store after it is added. A store waits
/// for at most one count, the first while something runs; after that the
/// status reads the cache and the gate is not touched (the reviews of 9d3c215
/// and f4c7c0e).
#[derive(Debug, Default)]
struct IndexCountsKept {
    cache: std::sync::Mutex<CountCache>,
    gate: tokio::sync::Mutex<()>,
}

impl IndexCountsKept {
    fn cached(&self) -> Option<IndexCounts> {
        self.cache.lock().ok().and_then(|held| held.cached())
    }

    /// The counts to show: kept ones if there are, else `count`, kept while
    /// something runs. `count` is not run when kept counts are there.
    async fn get(
        &self,
        count: impl std::future::Future<Output = Result<IndexCounts, String>>,
    ) -> Result<IndexCounts, String> {
        if let Some(counts) = self.cached() {
            return Ok(counts);
        }
        let _turn = self.gate.lock().await;
        // Another status may have counted while this one waited.
        if let Some(counts) = self.cached() {
            return Ok(counts);
        }
        let counts = count.await?;
        if let Ok(mut held) = self.cache.lock() {
            held.remember(counts);
        }
        Ok(counts)
    }

    /// Run `store`, which says how many rows it stored, in its turn, and add them.
    async fn store(
        &self,
        store: impl std::future::Future<Output = Result<u64, String>>,
    ) -> Result<u64, String> {
        let _turn = self.gate.lock().await;
        let rows = store.await?;
        if let Ok(mut held) = self.cache.lock() {
            held.stored(usize::try_from(rows).unwrap_or(usize::MAX));
        }
        Ok(rows)
    }
}

/// Marks a pass or a download as running for [`CountCache`], until dropped.
struct Counting<'a>(&'a std::sync::Mutex<CountCache>);

impl<'a> Counting<'a> {
    fn begin(cache: &'a std::sync::Mutex<CountCache>) -> Self {
        if let Ok(mut held) = cache.lock() {
            held.begin();
        }
        Self(cache)
    }
}

impl Drop for Counting<'_> {
    fn drop(&mut self) {
        if let Ok(mut held) = self.0.lock() {
            held.end();
        }
    }
}

impl Semantic {
    pub fn new(policy: NetworkPolicy) -> Result<Self, String> {
        Ok(Self {
            catalog: Catalog::shipped().map_err(|e| e.to_string())?,
            policy,
            pids: PidStore::new(&paths::data_dir()),
            server: Mutex::new(None),
            last_used: std::sync::Mutex::new(Instant::now()),
            wake: Notify::new(),
            installing: std::sync::Mutex::new(None),
            error: std::sync::Mutex::new(None),
            counts: IndexCountsKept::default(),
            search_turn: watch::channel(0).0,
        })
    }

    fn set_error(&self, error: Option<String>) {
        if let Ok(mut held) = self.error.lock() {
            *held = error;
        }
    }

    fn touch(&self) {
        if let Ok(mut held) = self.last_used.lock() {
            *held = Instant::now();
        }
    }

    /// The server's port and peer, starting it if it is not running -- unless
    /// the index has moved past `generation`, the one the caller started
    /// under, which means search by meaning was turned off or removed since.
    /// The check is made under the server's lock, which `stop_server` takes
    /// after the teardown moves the generation on: either this start is
    /// refused, or it happens first and the teardown stops it.
    async fn ensure_server(
        &self,
        db: &Db,
        generation: i64,
    ) -> Result<(u16, ManagedPeer, Secret), String> {
        let mut held = self.server.lock().await;
        if semantic::generation(db.pool()).await? != generation {
            return Err(TURNED_OFF.to_owned());
        }
        let health = HttpHealth::new(self.policy.clone(), "/health").require_success();
        if let Some(server) = held.as_ref() {
            if process::Health::is_ready_for(&health, server.port, &server.peer).await {
                self.touch();
                return Ok((server.port, server.peer.clone(), server.key.clone()));
            }
        }
        if let Some(stale) = held.take() {
            let _ = stale.running.stop(&self.pids).await;
        }
        let path = model_path()?;
        if !path.exists() {
            return Err(format!("{} is not installed.", pin().name));
        }
        let (spec, asset) = self.catalog.resolve(SIDECAR).map_err(|e| e.to_string())?;
        let installation = kw_sidecar::locate(
            SIDECAR,
            asset,
            &kw_sidecar::SearchPath {
                bundled: None,
                downloaded: paths::sidecar_dir().path,
            },
            &kw_sidecar::RealFs,
        );
        let executable = installation
            .executable()
            .ok_or_else(|| installation.explain("the local model server"))?
            .to_path_buf();
        let chosen = process::server_port(spec)?;
        let launch = Launch {
            executable,
            args: server_args(&path, chosen),
            port: chosen,
        };
        let (running, secret) = process::start_llama(spec, &launch, &self.pids, &health).await?;
        let peer = running.peer();
        *held = Some(Server {
            running,
            port: chosen,
            peer: peer.clone(),
            key: secret.clone(),
        });
        self.touch();
        Ok((chosen, peer, secret))
    }

    async fn stop_server(&self) {
        if let Some(server) = self.server.lock().await.take() {
            let _ = server.running.stop(&self.pids).await;
        }
    }

    /// Vectors for `texts`, in order, for work started under `generation`.
    async fn embed(
        &self,
        db: &Db,
        generation: i64,
        texts: &[String],
    ) -> Result<Vec<Vec<f32>>, String> {
        let server = self.ensure_server(db, generation).await?;
        self.embed_on(server, texts).await
    }

    async fn embed_on(
        &self,
        (port, peer, key): (u16, ManagedPeer, Secret),
        texts: &[String],
    ) -> Result<Vec<Vec<f32>>, String> {
        let inputs: Vec<String> = texts
            .iter()
            .map(|t| t.chars().take(MAX_CHARS).collect())
            .collect();
        let body = serde_json::json!({ "input": inputs }).to_string();
        let request = self
            .policy
            .loopback_post(port, "/v1/embeddings")
            .map_err(|e| e.to_string())?
            .bearer_auth(key.expose())
            .timeout(Duration::from_secs(120))
            .header("content-type", "application/json")
            .body(body);
        let response = peer.send(request).await.map_err(|e| e.to_string())?;
        let text = kw_network_policy::read_success_text(response, 64 * 1024 * 1024)
            .await
            .map_err(|e| e.to_string())?;
        self.touch();
        parse_embeddings(&text, texts.len())
    }
}

/// What `llama-server` is started with for embeddings. Pure, so it is asserted.
fn server_args(model: &std::path::Path, port: u16) -> Vec<String> {
    [
        "--model",
        &model.display().to_string(),
        "--port",
        &port.to_string(),
        // Loopback only, spelled out, as the text server does.
        "--host",
        "127.0.0.1",
        "--embedding",
        "--no-webui",
        "--no-slots",
        // One slot: rows are embedded a batch at a time, never in parallel,
        // and one slot gets the whole context.
        "--parallel",
        "1",
        "--ctx-size",
        "4096",
        "--batch-size",
        "4096",
        "--ubatch-size",
        "4096",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

#[derive(Deserialize)]
struct EmbeddingsResponse {
    data: Vec<EmbeddingItem>,
}
#[derive(Deserialize)]
struct EmbeddingItem {
    index: usize,
    embedding: Vec<f32>,
}

/// The vectors of an OpenAI-shaped `/v1/embeddings` answer, put back in input
/// order, or a refusal if there is not exactly one of the same length per input.
fn parse_embeddings(body: &str, expected: usize) -> Result<Vec<Vec<f32>>, String> {
    let mut parsed: EmbeddingsResponse = serde_json::from_str(body)
        .map_err(|_| "The embedding server's answer was not understood.".to_owned())?;
    parsed.data.sort_by_key(|item| item.index);
    let dims = parsed.data.first().map_or(0, |item| item.embedding.len());
    let in_order = parsed
        .data
        .iter()
        .enumerate()
        .all(|(i, item)| item.index == i);
    if parsed.data.len() != expected
        || dims == 0
        || !in_order
        || parsed.data.iter().any(|item| item.embedding.len() != dims)
    {
        return Err("The embedding server answered with the wrong number of vectors.".into());
    }
    Ok(parsed.data.into_iter().map(|item| item.embedding).collect())
}

/// A step's outcome, judged by the generation it began under rather than by
/// the switch as it stands now: `None` if search by meaning was turned off or
/// removed since `began`, whether the step failed or finished -- even if it
/// has been turned on again meanwhile. Otherwise the step's own result.
fn still_current<T>(result: Result<T, String>, began: i64, now: i64) -> Result<Option<T>, String> {
    if now != began {
        return Ok(None);
    }
    result.map(Some)
}

/// Run `step`, begun under generation `began`, and judge how it ended by the
/// generation once it has (`still_current`). Every step of indexing and of a
/// search goes through this, so a database error met while a teardown was
/// writing is a cancellation like any other, not an indexing failure.
async fn judged<T>(
    db: &Db,
    began: i64,
    step: impl std::future::Future<Output = Result<T, String>>,
) -> Result<Option<T>, String> {
    let ended = step.await;
    still_current(ended, began, semantic::generation(db.pool()).await?)
}

/// One batch begun under generation `at`: the pending rows, their vectors
/// from `embed`, stored -- all of it judged by the generation once it ends.
/// `Some(true)` if a batch was stored, `Some(false)` if nothing was pending,
/// `None` if search by meaning was turned off or removed meanwhile.
async fn run_batch<F, Fut>(
    db: &Db,
    at: i64,
    pass: &mut semantic::PendingPass,
    embed: F,
    counts: &IndexCountsKept,
) -> Result<Option<usize>, String>
where
    F: FnOnce(Vec<String>) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Vec<f32>>, String>>,
{
    let model = &pin().id;
    let batch = async {
        let rows = pass.next(db.pool(), BATCH).await?;
        if rows.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = rows.iter().map(|row| row.text.clone()).collect();
        let vectors = embed(texts).await?;
        let made: Vec<_> = rows.into_iter().zip(vectors).collect();
        counts
            .store(async {
                semantic::store(db.pool(), model, at, &made)
                    .await
                    .map_err(String::from)
            })
            .await?;
        Ok(made.len())
    };
    judged(db, at, batch).await
}

async fn enabled(state: &AppState) -> bool {
    kw_storage::settings::get_or(state.db().pool(), SETTING, false)
        .await
        .unwrap_or(false)
}

async fn status_of(state: &AppState, semantic: &Semantic) -> Result<SemanticStatus, String> {
    let counts = semantic
        .counts
        .get(async {
            semantic::counts(state.db().pool(), &pin().id)
                .await
                .map_err(String::from)
        })
        .await?;
    Ok(SemanticStatus {
        enabled: enabled(state).await,
        installed: installed(),
        model_name: pin().name.clone(),
        size_bytes: pin().size_bytes,
        installing: semantic.installing.lock().ok().and_then(|held| *held),
        error: semantic.error.lock().ok().and_then(|held| held.clone()),
        counts,
    })
}

/// Embed whatever is pending, a batch at a time. Returns whether anything was.
async fn index_pending(
    app: &AppHandle,
    state: &AppState,
    semantic: &Semantic,
) -> Result<bool, String> {
    let model = &pin().id;
    let db = state.db();
    let pool = db.pool();
    let began = semantic::generation(pool).await?;
    let pruned = async { semantic::prune(pool, model).await.map_err(String::from) };
    if judged(db, began, pruned).await?.is_none() {
        return Ok(false);
    }
    let mut pass = semantic::PendingPass::new(model);
    let mut any = false;
    let _counting = Counting::begin(&semantic.counts.cache);
    loop {
        // Read before the switch: a switch-off after this point moves the
        // generation on, and the batch then neither starts the server nor
        // stores what it made, and however it ends it is cancelled.
        let at = semantic::generation(pool).await?;
        if !enabled(state).await {
            return Ok(any);
        }
        let embed = |texts: Vec<String>| async move { semantic.embed(db, at, &texts).await };
        match run_batch(db, at, &mut pass, embed, &semantic.counts).await? {
            Some(1..) => {
                any = true;
                let _ = app.emit(EVENT, ());
            }
            // Nothing left, or cancelled.
            Some(0) | None => return Ok(any),
        }
    }
}

/// The worker: indexes while search by meaning is on and the model is there,
/// and stops the server once it has been idle a while.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let semantic = app.state::<Arc<Semantic>>().inner().clone();
            let state = app.state::<AppState>().inner().clone();
            let ready = enabled(&state).await && installed();
            if ready {
                match index_pending(&app, &state, &semantic).await {
                    Ok(indexed) => {
                        semantic.set_error(None);
                        // Once more after the pass, now counted afresh rather
                        // than added up batch by batch (KNEG-593).
                        if indexed {
                            let _ = app.emit(EVENT, ());
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "search by meaning could not index");
                        semantic.set_error(Some(error));
                        let _ = app.emit(EVENT, ());
                    }
                }
            }
            let idle = semantic
                .last_used
                .lock()
                .map(|at| at.elapsed() >= IDLE)
                .unwrap_or(true);
            if !ready || idle {
                semantic.stop_server().await;
            }
            // New notes, edits and the switch wake it; a minute is the backstop.
            let _ = tokio::time::timeout(Duration::from_secs(60), semantic.wake.notified()).await;
        }
    });
}

#[tauri::command]
pub async fn semantic_status(
    state: State<'_, AppState>,
    semantic: State<'_, Arc<Semantic>>,
) -> Result<SemanticStatus, String> {
    status_of(&state, &semantic).await
}

#[tauri::command]
pub async fn semantic_set_enabled(
    state: State<'_, AppState>,
    semantic: State<'_, Arc<Semantic>>,
    enabled: bool,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), SETTING, &enabled)
        .await
        .map_err(|e| e.to_string())?;
    if !enabled {
        // The generation first, then the server: see `ensure_server`.
        semantic::invalidate(state.db().pool()).await?;
        semantic.stop_server().await;
    }
    semantic.wake.notify_one();
    Ok(())
}

/// Download the model, verified against its pinned size and digest, and the
/// llama.cpp server if local text models have not installed it already.
#[tauri::command]
pub async fn semantic_install(
    app: AppHandle,
    semantic: State<'_, Arc<Semantic>>,
) -> Result<(), String> {
    let (spec, asset) = semantic
        .catalog
        .resolve(SIDECAR)
        .map_err(|e| e.to_string())?;
    let sidecars = paths::sidecar_dir();
    let installation = kw_sidecar::locate(
        SIDECAR,
        asset,
        &kw_sidecar::SearchPath {
            bundled: None,
            downloaded: sidecars.path.clone(),
        },
        &kw_sidecar::RealFs,
    );
    // First, so nothing is downloaded that has nowhere to go.
    let dir = paths::model_cache_dir().map_err(|e| e.to_string())?.path;
    let download = crate::activity::Download::begin(&app, "search", "meaning-search").await?;
    let result = async {
        if installation.executable().is_none() {
            kw_sidecar::install::install(
                &semantic.policy,
                spec,
                asset,
                &sidecars.path,
                &mut |_| {},
            )
            .await
            .map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let model = pin();
        // A chunk at a time is thousands of events, and each one has the
        // screen re-read the status; four a second is enough to watch, and
        // the index is counted once for all of them (KNEG-593).
        let mut emitted: Option<Instant> = None;
        let _counting = Counting::begin(&semantic.counts.cache);
        download_gguf(
            &semantic.policy,
            &gguf_url(&model.hf_repo, &model.revision, &model.file_name),
            &dir.join(&model.file_name),
            SizeCheck::of(Some(model.size_bytes), true),
            &DigestCheck::of(Some(&model.sha256), model.sha256_measured),
            &mut |written, total| {
                download.bytes(written, total);
                if let Ok(mut held) = semantic.installing.lock() {
                    *held = Some((written, total));
                }
                if emitted.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) {
                    emitted = Some(Instant::now());
                    let _ = app.emit(EVENT, ());
                }
            },
            &mut || {},
        )
        .await
        .map(|_| ())
    }
    .await;
    if let Ok(mut held) = semantic.installing.lock() {
        *held = None;
    }
    semantic.set_error(result.as_ref().err().cloned());
    semantic.wake.notify_one();
    let _ = app.emit(EVENT, ());
    download.finish(result).await
}

/// Turn search by meaning off and free its space: the server stops, the
/// index and the model file are deleted. Notes are untouched.
#[tauri::command]
pub async fn semantic_remove(
    app: AppHandle,
    state: State<'_, AppState>,
    semantic: State<'_, Arc<Semantic>>,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), SETTING, &false)
        .await
        .map_err(|e| e.to_string())?;
    // Clearing moves the generation on, so a batch in flight neither restarts
    // the server nor fills the index again; then the server, whose model file
    // Windows would not delete while it is open.
    semantic::clear(state.db().pool()).await?;
    semantic.stop_server().await;
    let path = model_path()?;
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Could not delete the model: {e}"))?;
    }
    semantic.set_error(None);
    let _ = app.emit(EVENT, ());
    Ok(())
}

fn advance_search(turn: &watch::Sender<u64>, previous: Option<u64>) -> u64 {
    let mut next = 0;
    turn.send_if_modified(|current| {
        if previous.is_some_and(|id| id != *current) {
            return false;
        }
        *current = current.wrapping_add(1);
        next = *current;
        true
    });
    next
}

/// Reserve a turn before dispatching an asynchronous search. A cancellation
/// names its own turn so late cleanup cannot cancel the next query.
#[tauri::command]
pub fn semantic_search_reset(semantic: State<'_, Arc<Semantic>>, previous: Option<u64>) -> u64 {
    advance_search(&semantic.search_turn, previous)
}

async fn search_until_changed(
    mut turn: watch::Receiver<u64>,
    request_id: u64,
    search: impl std::future::Future<Output = Result<Vec<MeaningHit>, String>>,
) -> Result<Vec<MeaningHit>, String> {
    if *turn.borrow() != request_id {
        return Ok(Vec::new());
    }
    tokio::select! {
        biased;
        _ = turn.changed() => Ok(Vec::new()),
        result = search => result,
    }
}

/// The rows closest in meaning to `query`. Empty, not an error, while search
/// by meaning is off or the model is missing: the title bar asks on every
/// search and shows nothing then.
#[tauri::command]
pub async fn semantic_search(
    state: State<'_, AppState>,
    semantic: State<'_, Arc<Semantic>>,
    query: String,
    limit: Option<usize>,
    request_id: u64,
) -> Result<Vec<MeaningHit>, String> {
    let query = query.trim();
    let limit = limit.unwrap_or(5).min(10);
    let turn = semantic.search_turn.subscribe();
    if *turn.borrow() != request_id || limit == 0 || query.chars().count() < 3 {
        return Ok(Vec::new());
    }
    let pool = state.db().pool();
    let at = semantic::generation(pool).await?;
    if !enabled(&state).await || !installed() || turn.has_changed().unwrap_or(true) {
        return Ok(Vec::new());
    }
    // Turned off or removed while it asked: nothing to show, as when it was off.
    let asked = async {
        // Let any shared server startup finish and register its process.
        // Only this query's request and read-only search may be dropped.
        let server = semantic.ensure_server(state.db(), at).await?;
        search_until_changed(turn, request_id, async {
            let vectors = semantic.embed_on(server, &[query.to_owned()]).await?;
            let vector = vectors
                .first()
                .ok_or("The embedding server returned no vector.")?;
            semantic::search(pool, &pin().id, vector, limit, FLOOR)
                .await
                .map_err(String::from)
        })
        .await
    };
    Ok(judged(state.db(), at, asked).await?.unwrap_or_default())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_search_can_be_cancelled_before_dispatch_or_while_it_runs() {
        let (turn, _) = watch::channel(0);
        let first = advance_search(&turn, None);
        let second = advance_search(&turn, None);
        let never = async { Err("a superseded search started".to_owned()) };
        assert!(search_until_changed(turn.subscribe(), first, never)
            .await
            .unwrap()
            .is_empty());

        // A late cancellation must leave the current request and its errors alone.
        let current = turn.subscribe();
        advance_search(&turn, Some(first));
        let failure =
            search_until_changed(current, second, async { Err("current".to_owned()) }).await;
        assert_eq!(failure.unwrap_err(), "current");

        for cancel in [false, true] {
            let id = advance_search(&turn, None);
            let mut polled = false;
            let work = async {
                polled = true;
                advance_search(&turn, cancel.then_some(id));
                std::future::pending().await
            };
            let done = tokio::time::timeout(
                Duration::from_secs(2),
                search_until_changed(turn.subscribe(), id, work),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(polled);
            assert!(done.is_empty());
        }
    }

    #[test]
    fn the_pin_reads_and_is_a_commit_and_a_digest() {
        let pin = pin();
        assert_eq!(pin.revision.len(), 40);
        assert_eq!(pin.sha256.len(), 64);
        assert!(pin.file_name.ends_with(".gguf"));
        assert!(gguf_url(&pin.hf_repo, &pin.revision, &pin.file_name).contains(&pin.revision));
    }

    #[test]
    fn a_step_begun_before_a_switch_off_is_cancelled_however_it_ended() {
        // The review of e01b96b: judged by the switch as it is now, an old
        // batch's failure read as a failure once the switch was on again,
        // and a search that finished after a switch-off returned its hits.
        let ok: Result<u8, String> = Ok(1);
        let failed: Result<u8, String> = Err("refused".into());
        assert_eq!(still_current(ok.clone(), 4, 4), Ok(Some(1)));
        assert_eq!(still_current(failed.clone(), 4, 4), Err("refused".into()));
        assert_eq!(
            still_current(ok, 4, 5),
            Ok(None),
            "finished after a switch-off"
        );
        assert_eq!(
            still_current(failed, 4, 6),
            Ok(None),
            "failed, and on again since"
        );
    }

    /// A database with one note of two transcript rows.
    async fn one_note() -> Db {
        let db = Db::open_in_memory().await.unwrap();
        sqlx::query("INSERT INTO notes(title, note_type, transcript) VALUES ('Weekly', 'meeting', ?)")
            .bind(r#"[{"timestamp":0,"text":"Release moves to Thursday."},{"timestamp":5,"text":"The budget is approved."}]"#)
            .execute(db.pool())
            .await
            .unwrap();
        db
    }

    async fn vectors(db: &Db) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM note_row_vectors")
            .fetch_one(db.pool())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_batch_whose_store_fails_across_a_switch_off_is_cancelled() {
        // The reviews of 29ae31a and f5dd3af: a database error in a batch's
        // own steps read as an indexing failure, and the test before this one
        // never ran those steps. Here store meets SQLite's own error: the
        // embedder drops the table it writes to.
        let made = |texts: Vec<String>| vec![vec![1.0_f32, 0.5]; texts.len()];
        let no_cache = IndexCountsKept::default();

        // As usual: stored, and then nothing is pending.
        let db = one_note().await;
        let mut pass = semantic::PendingPass::new(&pin().id);
        let at = semantic::generation(db.pool()).await.unwrap();
        let fine = |texts: Vec<String>| async move { Ok(made(texts)) };
        assert_eq!(
            run_batch(&db, at, &mut pass, fine, &no_cache).await,
            Ok(Some(2))
        );
        assert_eq!(vectors(&db).await, 2);
        let none = |_: Vec<String>| async { Ok(Vec::new()) };
        assert_eq!(
            run_batch(&db, at, &mut pass, none, &no_cache).await,
            Ok(Some(0))
        );

        // The same failure with no switch-off: reported.
        let db = one_note().await;
        let mut pass = semantic::PendingPass::new(&pin().id);
        let pool = db.pool().clone();
        let at = semantic::generation(&pool).await.unwrap();
        let breaks = |texts: Vec<String>| async move {
            sqlx::query("DROP TABLE note_row_vectors")
                .execute(&pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(made(texts))
        };
        let failed = run_batch(&db, at, &mut pass, breaks, &no_cache).await;
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e == "Could not access note storage. Please retry."),
            "{failed:?}"
        );

        // Switched off while it embedded, and on again before it ended: cancelled.
        let db = one_note().await;
        let mut pass = semantic::PendingPass::new(&pin().id);
        let pool = db.pool().clone();
        let at = semantic::generation(&pool).await.unwrap();
        let off_then_breaks = |texts: Vec<String>| async move {
            semantic::invalidate(&pool).await?;
            sqlx::query("DROP TABLE note_row_vectors")
                .execute(&pool)
                .await
                .map_err(|e| e.to_string())?;
            Ok(made(texts))
        };
        assert_eq!(
            run_batch(&db, at, &mut pass, off_then_breaks, &no_cache).await,
            Ok(None)
        );
    }

    #[test]
    fn the_index_is_counted_once_while_something_runs_and_afresh_after() {
        let counted = IndexCounts {
            indexed: 10,
            total: 100,
        };
        let mut cache = CountCache::default();
        // Nothing running: never kept, so every status counts.
        cache.remember(counted);
        assert_eq!(cache.cached(), None);

        // A pass: counted once, then each batch added, never past the total.
        cache.begin();
        assert_eq!(cache.cached(), None);
        cache.remember(counted);
        cache.stored(32);
        assert_eq!(
            cache.cached(),
            Some(IndexCounts {
                indexed: 42,
                total: 100
            })
        );
        cache.stored(500);
        assert_eq!(
            cache.cached(),
            Some(IndexCounts {
                indexed: 100,
                total: 100
            })
        );

        // A download alongside it: still kept until both have ended.
        cache.begin();
        cache.end();
        assert!(cache.cached().is_some());
        cache.end();
        assert_eq!(cache.cached(), None);

        // An end with nothing running does not underflow.
        cache.end();
        cache.remember(counted);
        assert_eq!(cache.cached(), None);
    }

    #[tokio::test]
    async fn a_count_and_a_store_take_turns_so_the_count_is_kept_and_the_batch_added_once() {
        // The reviews of 9d3c215 and f4c7c0e: a count that overlapped a store
        // either counted the batch twice or never, and discarding such counts
        // could leave a large library recounted all pass long.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let kept = IndexCountsKept::default();
        let _counting = Counting::begin(&kept.cache);
        let recounts = AtomicUsize::new(0);
        let release = tokio::sync::Notify::new();
        let stored = AtomicUsize::new(0);

        let count = || async {
            recounts.fetch_add(1, Ordering::SeqCst);
            Ok(IndexCounts {
                indexed: 10,
                total: 100,
            })
        };
        let (shown, store, ()) = tokio::join!(
            // The first count holds its turn until released.
            kept.get(async {
                let counts = count().await;
                release.notified().await;
                counts
            }),
            // A batch arriving meanwhile waits for it.
            async {
                tokio::task::yield_now().await;
                kept.store(async {
                    stored.fetch_add(1, Ordering::SeqCst);
                    Ok(32)
                })
                .await
            },
            // Released only once the store has had every chance to run.
            async {
                for _ in 0..10 {
                    tokio::task::yield_now().await;
                    assert_eq!(stored.load(Ordering::SeqCst), 0, "the store ran mid-count");
                }
                release.notify_one();
            },
        );
        assert_eq!(
            shown,
            Ok(IndexCounts {
                indexed: 10,
                total: 100
            })
        );
        assert_eq!(store, Ok(32));

        // Kept, with the batch added once; later statuses do not count again.
        for _ in 0..3 {
            assert_eq!(
                kept.get(count()).await,
                Ok(IndexCounts {
                    indexed: 42,
                    total: 100
                })
            );
        }
        assert_eq!(recounts.load(Ordering::SeqCst), 1);

        // A store that fails adds nothing.
        assert!(kept.store(async { Err("disk".to_owned()) }).await.is_err());
        assert_eq!(
            kept.cached(),
            Some(IndexCounts {
                indexed: 42,
                total: 100
            })
        );
    }

    #[test]
    fn a_running_mark_ends_when_dropped() {
        let cache = std::sync::Mutex::new(CountCache::default());
        {
            let _counting = Counting::begin(&cache);
            cache.lock().unwrap().remember(IndexCounts {
                indexed: 1,
                total: 2,
            });
            assert!(cache.lock().unwrap().cached().is_some());
        }
        assert_eq!(cache.lock().unwrap().cached(), None);
    }

    #[test]
    fn the_server_is_loopback_embedding_only() {
        let args = server_args(std::path::Path::new("m.gguf"), 8230);
        let after = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        assert_eq!(after("--host").as_deref(), Some("127.0.0.1"));
        assert_eq!(after("--port").as_deref(), Some("8230"));
        assert!(args.iter().any(|a| a == "--embedding"));
        assert_eq!(after("--parallel").as_deref(), Some("1"));
    }

    #[test]
    fn embeddings_come_back_in_input_order_or_not_at_all() {
        let body =
            r#"{"data":[{"index":1,"embedding":[0.0,1.0]},{"index":0,"embedding":[1.0,0.0]}]}"#;
        assert_eq!(
            parse_embeddings(body, 2).unwrap(),
            vec![vec![1.0, 0.0], vec![0.0, 1.0]]
        );
        assert!(parse_embeddings(body, 3).is_err(), "one vector per input");
        assert!(parse_embeddings(
            r#"{"data":[{"index":0,"embedding":[1.0]},{"index":1,"embedding":[1.0,2.0]}]}"#,
            2
        )
        .is_err());
        assert!(parse_embeddings(
            r#"{"data":[{"index":0,"embedding":[1.0]},{"index":0,"embedding":[2.0]}]}"#,
            2
        )
        .is_err());
        assert!(parse_embeddings("not json", 1).is_err());
    }
}
