//! Media import: turning a local audio/video file, or a URL, into a
//! transcript. The backend half of `Notes > Upload` -- the screen itself, and
//! the claims in `config/integration-manifest.json` and
//! `config/ui-surfaces.json`, belong to a later change.
//!
//! Three entry points, one pipeline underneath -- though only two of them are
//! reachable today; see **URL IMPORT, DORMANT** below:
//!
//! * **Audio** and **video** import both hand the source file to the pinned
//!   `ffmpeg` sidecar, which strips it to 16 kHz mono WAV
//!   ([`kw_audio_core::wav::TARGET_SAMPLE_RATE`]) regardless of whether the
//!   source had a video track. Both picker commands use the same private
//!   staging and conversion pipeline.
//! * **URL** import hands the URL to the pinned `yt-dlp` sidecar, which
//!   fetches it, and then joins the same ffmpeg conversion step.
//!
//! Every import then goes through **the existing transcription route** --
//! [`kw_transcription_core::route::resolve`] against the same
//! `transcription.route` setting dictation uses, executed by the same
//! [`kw_transcription_core::Executor`] dictation uses. An import is
//! transcribed by whatever provider the user already has configured. It does
//! not get a provider of its own, and if the route cannot be resolved (no
//! provider configured, a stale setting, a missing credential) that is
//! reported honestly rather than guessed at.
//!
//! # The network boundary, precisely
//!
//! URL import is the only place in this application where a user-typed URL
//! reaches the network, and this module makes exactly one direct use of
//! [`kw_network_policy`]: [`validate_import_url`] checks the URL -- scheme,
//! the vendor blocklist, and (going further than the generic policy does) a
//! literal private or link-local host -- under
//! [`RequestPurpose::UserTriggeredMediaImport`] and no other purpose, before
//! the URL is ever handed to anything that would fetch it. That check makes
//! no network request of its own.
//!
//! **What that check does not cover: yt-dlp's own fetch.** Once a URL passes
//! validation, fetching it is yt-dlp's job, running as a separate process.
//! yt-dlp has its own HTTP stack, its own DNS resolution, its own redirect
//! handling, and its own per-site extraction logic (some of which fetches
//! several other URLs it discovers along the way) -- none of it observed,
//! validated, or routed through `kw_network_policy`. In particular:
//!
//! * A hostname that resolves to a private address only at the moment yt-dlp
//!   connects (DNS rebinding) is not caught by the up-front literal-host
//!   check, because that check runs before any resolution happens.
//! * A redirect yt-dlp follows internally is not re-validated the way
//!   [`kw_network_policy::NetworkPolicy::download_to_file`] re-validates every
//!   hop for the requests that do go through it (sidecar and model
//!   downloads). That mechanism is real and is proven, for this exact
//!   purpose, by a test in `crates/network-policy/src/lib.rs` -- but yt-dlp's
//!   fetch does not run through it, so that proof does not extend to what
//!   yt-dlp itself does with the URL.
//!
//! Bounding yt-dlp's own traffic is done with flags it enforces itself
//! ([`ytdlp_download_args`]): a filesize cap, a bounded socket timeout,
//! playlist expansion turned off, and its own update/config-file checks
//! turned off. These are best-effort limits on a process this application
//! does not otherwise control, not a claim that they close every avenue --
//! see that function's doc comment for what each one does and does not
//! guarantee.
//!
//! # URL IMPORT, DORMANT
//!
//! Everything above about yt-dlp's own fetch describes a path that is **not
//! currently reachable**. `media_import_url` was withdrawn as a Tauri command
//! and `Notes > Upload` no longer offers a URL field, because the boundary
//! this module can enforce stops at the URL as typed: the up-front check
//! cannot see where a hostname resolves at connect time, nor any redirect or
//! extractor-generated request yt-dlp makes on its own. Until each of those
//! can be checked against the network policy, the entry point stays closed
//! and `media:url-import` is `reachable: false` in
//! `config/integration-manifest.json`, which carries the same reason.
//!
//! The implementation below is kept rather than deleted, so that re-enabling
//! it is a decision about the fetch boundary rather than a rewrite. Each
//! dormant item carries `#[allow(dead_code)]` pointing back at this section;
//! its tests still run. Nothing here is dead in the sense of abandoned --
//! only unregistered.
//!
//! # What is never logged
//!
//! No full URL (a query string can carry a token) and no imported media
//! content. Log lines here carry a sidecar name, a byte count, or a bare host
//! -- never a path with a query string attached, never audio or transcript
//! bytes.

mod conversion;
mod speech;
mod tools;

use conversion::*;
mod process;
use process::*;
mod persistence;
use persistence::*;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};

use kw_network_policy::{NetworkPolicy, RequestPurpose};
use kw_security::CredentialStore;
use kw_sidecar::{Catalog, RealFs, SearchPath};
use kw_storage::Db;
use kw_transcription_core::local::WhisperServer;
use kw_transcription_core::{Executor, Transport};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter as _, Runtime, State};
use ts_rs::TS;

/// The event import and sidecar-install progress is reported on.
pub const PROGRESS_EVENT: &str = "media-import-progress";

/// How much of a failed sidecar's stderr is kept for diagnostics.
const STDERR_TAIL_BYTES: usize = 4096;

/// The two sidecars this module drives. Deliberately a closed enum rather than
/// a catalogue name typed by the frontend: a stringly-typed sidecar id would
/// let a caller ask this command to install `whisper` or `llama` too, which is
/// not what "media import" means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum MediaSidecar {
    Ffmpeg,
    YtDlp,
}

impl MediaSidecar {
    /// The name this sidecar is registered under in `config/sidecars.json`.
    const fn catalog_name(self) -> &'static str {
        match self {
            Self::Ffmpeg => "ffmpeg",
            Self::YtDlp => "yt-dlp",
        }
    }
}

/// What can be said about one media-import sidecar without touching the
/// network.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SidecarStatus {
    pub sidecar: MediaSidecar,
    /// Reused from `local_model` rather than redeclared: the same three
    /// states (installable / not published for this platform / a gap in the
    /// manifest) apply to any sidecar, and `local_llm` already reuses it for
    /// the same reason.
    pub availability: crate::local_model::Availability,
    pub installed: bool,
}

/// Where an imported transcript came from.
///
/// Never the full URL: a query string can carry a token, and this value may
/// end up quoted back into a note. The host is enough to show the user where
/// it came from.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum MediaImportSource {
    Audio,
    Video,
    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    Url {
        host: String,
    },
}

/// A committed imported note, its recording, and the transcription result.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MediaImportResult {
    pub note_id: i64,
    pub recording: kw_notes_core::recordings::NoteRecording,
    pub retained_bytes: u64,
    pub text: String,
    pub provider: String,
    pub model: Option<String>,
    /// The transcript divided into timed utterances, when the engine timed it.
    ///
    /// **Empty means no timings were reported**, not "the recording was one
    /// utterance". Only the local whisper server reports them, and only because
    /// this path asks (`WhisperServer::timed`); a cloud provider answers with
    /// prose, so an import routed to one still has no cues. The screen writes
    /// one segment spanning the recording in that case and says as much.
    pub segments: Vec<ImportedSegment>,
    /// Computed from the converted WAV, not asked of the source file, so it
    /// reflects what was actually transcribed.
    pub duration_ms: u64,
    pub source: MediaImportSource,
}

/// One timed utterance of an imported transcript.
///
/// A local mirror of `kw_transcription_core::local::TimedSegment` because that
/// crate has no `ts-rs` dependency and should not gain one to cross an IPC
/// boundary it knows nothing about. The field names match
/// `kw_notes_core::transcript::Segment`, which is what the screen writes into.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSegment {
    pub text: String,
    /// Seconds from the start of the recording.
    pub timestamp: f64,
    pub end_timestamp: f64,
}

impl From<&kw_transcription_core::local::TimedSegment> for ImportedSegment {
    fn from(segment: &kw_transcription_core::local::TimedSegment) -> Self {
        Self {
            text: segment.text.clone(),
            timestamp: segment.start,
            end_timestamp: segment.end,
        }
    }
}

/// One timed utterance as an import stores it in `notes.transcript`: an
/// [`ImportedSegment`] and its words (KNEG-408).
///
/// Its own type so the words reach the note's rows and not the screen that
/// started the import, which has no use for them: `MediaImportResult` stays
/// as it was. Without words the JSON is byte for byte what an import stored
/// before, and what `kw_notes_core::transcript::Segment` reads.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredImportSegment {
    text: String,
    timestamp: f64,
    end_timestamp: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    words: Vec<kw_notes_core::Word>,
}

impl From<&kw_transcription_core::local::TimedSegment> for StoredImportSegment {
    fn from(segment: &kw_transcription_core::local::TimedSegment) -> Self {
        Self {
            text: segment.text.clone(),
            timestamp: segment.start,
            end_timestamp: segment.end,
            words: crate::transcript_words::stored_words(&segment.words),
        }
    }
}

/// Progress of installing a media-import sidecar, or of running an import
/// once both are ready.
///
/// Shares the shape of `local_model::InstallProgress` and
/// `local_llm::LocalLlmProgress` -- a staged, tagged enum reported on one
/// event -- but is a distinctly named type so it cannot collide with either
/// in the generated TypeScript. `ipc_types` asserts against exactly that
/// collision.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "stage",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum MediaImportProgress {
    /// Installing a sidecar: downloading the pinned archive.
    Downloading {
        sidecar: String,
        written: u64,
        total: Option<u64>,
    },
    /// Installing a sidecar: hashing the download.
    Verifying,
    /// Installing a sidecar: unpacking it.
    Extracting,
    /// Running an import: yt-dlp is fetching the URL.
    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    Fetching,
    /// The install, or the import, finished.
    Done,
}

/// Why an import, or a sidecar install, did not finish.
///
/// Kept apart deliberately: a missing sidecar, a URL the boundary refused, a
/// file ffmpeg could not read, a fetch yt-dlp could not complete, and a
/// transcription provider that failed are five different problems with five
/// different fixes, and collapsing them into one message wastes the time of
/// whoever is trying to fix it.
#[derive(Debug, thiserror::Error)]
pub enum MediaImportError {
    #[error("{0}")]
    Busy(String),
    #[error("Could not retain imported recording: {detail}")]
    Persistence { detail: String },
    #[error("{sidecar} is not available on this platform: {reason}")]
    SidecarUnavailable {
        sidecar: &'static str,
        reason: String,
    },

    #[error("{explain} Install it, then try again.")]
    SidecarNotInstalled { explain: String },

    #[error("could not install {sidecar}: {detail}")]
    SidecarInstall {
        sidecar: &'static str,
        detail: String,
    },

    #[error("that url was refused: {reason}")]
    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    UrlRefused { reason: String },

    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("ffmpeg could not convert this file: {detail}")]
    Conversion { detail: String },

    #[error("yt-dlp could not fetch that url: {detail}")]
    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    Fetch { detail: String },

    #[error("no transcription route is configured: {detail}")]
    RouteUnresolved { detail: String },

    #[error("the configured transcription provider failed: {detail}")]
    Transcription { detail: String },
}

impl MediaImportError {
    fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.display().to_string(),
            source,
        }
    }
}

/* --------------------------------------------------------------- the runtime */

/// Where a whisper server's shared handles live -- see `dictation::LocalPort`.
type LocalPort = Arc<RwLock<Option<u16>>>;

/// The whisper server an import is sent to.
///
/// `.timed()`: an import becomes a note that can be exported as SRT or
/// WebVTT, and without timings that export is one cue spanning the whole
/// recording. Dictation does not ask, because it wants a line of text and the
/// timings cost about 45% more wall clock -- measured, see
/// `kw_transcription_core::local`'s module doc.
///
/// `.speech_first()` whenever the tools are here (KNEG-404): sent whole, the
/// silences in a recording came back as rows stamped tens of seconds from
/// their speech, and noise as invented text. See
/// `kw_transcription_core::speech`.
///
/// A function rather than inline so a test can pin what an import asks for.
fn whisper_for_import(
    policy: NetworkPolicy,
    port: u16,
    model: Option<String>,
    speech: Option<Arc<dyn kw_transcription_core::speech::FindSpeech>>,
) -> WhisperServer {
    let server = WhisperServer::new(policy, port, model).timed();
    match speech {
        Some(finder) => server.speech_first(finder),
        None => server,
    }
}

/// Everything media import needs: the sidecar catalogue, the network policy,
/// and exactly what the existing transcription route needs to run --
/// deliberately the same four things `dictation::RouteTranscriber` holds, so
/// an import is transcribed by the same route a dictation would be, not a
/// second implementation of "send this to a provider".
pub struct MediaImportRuntime {
    catalog: Catalog,
    policy: NetworkPolicy,
    credentials: Arc<dyn CredentialStore>,
    local_port: LocalPort,
    local_model: Arc<RwLock<Option<String>>>,
    /// Which sherpa model is selected. Held for the same reason `local_port` is
    /// -- an import goes through the *same* route dictation does, so it must
    /// reach the same local engine. Resolving one of them to whisper and the
    /// other to sherpa would make `Transport::Local` mean two things.
    local_sherpa: crate::local_asr::Selection,
    /// How to start the whisper server again if it has gone.
    ///
    /// Held for the same reason `local_port` is, and it matters more here than
    /// in dictation: a dictation whose server has died can be spoken again, and
    /// an imported recording generally cannot.
    local_revive: Arc<dyn crate::local_model::Revive>,
    /// What an import needs to find its speech before whisper hears it
    /// (KNEG-404).
    local_speech: crate::local_model::SpeechTools,
    /// What an import holds while it uses the whisper server, during which a
    /// model change is refused (KNEG-414). See `local_model::ServerUsers`.
    local_users: crate::local_model::ServerUsers,
    /// Where downloaded sidecars live. Held rather than read from
    /// `kw_storage::paths` at each use, so a test can point it at an empty
    /// directory -- see [`MediaImportRuntime::rooted`].
    sidecar_root: PathBuf,
    recording_directory: PathBuf,
    db: Db,
    jobs: crate::media_job::ImportJobs,
}

impl std::fmt::Debug for MediaImportRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaImportRuntime").finish_non_exhaustive()
    }
}

impl MediaImportRuntime {
    pub(crate) async fn recover_jobs(&self) -> Result<(), kw_storage::StorageError> {
        self.jobs.recover(&self.db).await
    }
    pub(crate) fn snapshot(&self) -> Option<crate::media_job::ImportSnapshot> {
        self.jobs.snapshot()
    }
    pub(crate) async fn shutdown(&self) {
        self.jobs.close();
        if let Some(snapshot) = self.jobs.snapshot() {
            let _ = self.jobs.cancel(&snapshot.operation_id);
            while self.jobs.snapshot().is_some_and(|s| {
                !matches!(
                    s.stage,
                    crate::media_job::ImportStage::Succeeded
                        | crate::media_job::ImportStage::Failed
                        | crate::media_job::ImportStage::Cancelled
                        | crate::media_job::ImportStage::Interrupted
                )
            }) {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        }
    }

    async fn begin_import(
        &self,
        desktop: bool,
        retry_of: Option<&str>,
    ) -> Result<(crate::media_job::ImportLease, PreparedImport), MediaImportError> {
        let lease = self.jobs.begin().map_err(MediaImportError::Busy)?;
        if desktop {
            kw_storage::jobs::create_attempt(self.db.pool(), lease.id(), retry_of).await
        } else {
            kw_storage::jobs::create(self.db.pool(), lease.id()).await
        }
        .map_err(|e| MediaImportError::Persistence {
            detail: e.to_string(),
        })?;
        let preparation = tokio::select! {
            biased;
            _ = lease.cancelled() => Err(MediaImportError::Busy("import cancelled".into())),
            result = self.prepare() => result,
        };
        let prepared = match preparation {
            Ok(p) => p,
            Err(error) => {
                // The stage is what the local API and the CLI read. A failed write
                // leaves the row at 'preparing' until the next start marks it
                // interrupted, so it is logged rather than dropped (KNEG-614). The
                // import's own error still goes back to the caller either way.
                if lease.is_cancelled() {
                    if let Err(write) =
                        kw_storage::jobs::stage(self.db.pool(), lease.id(), "cancelled", None).await
                    {
                        tracing::warn!(error = %write, job = lease.id(), "could not record that an import was cancelled");
                    }
                    lease.finish_cancelled();
                } else {
                    if let Err(write) = kw_storage::jobs::stage(self.db.pool(), lease.id(), "failed", Some("No speech service is chosen, or the chosen one can't be used. Check Settings > Transcription in the desktop app.")).await {
                        tracing::warn!(error = %write, job = lease.id(), "could not record that an import failed");
                    }
                    lease.finish(&Err(error.to_string()));
                }
                return Err(error);
            }
        };
        let (provider, model) = prepared.identity();
        kw_storage::jobs::route(self.db.pool(), lease.id(), &provider, model.as_deref())
            .await
            .map_err(|e| MediaImportError::Persistence {
                detail: e.to_string(),
            })?;
        lease.route(provider, model);
        Ok((lease, prepared))
    }

    async fn run_import<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        input: ImportInput<'_>,
        source: MediaImportSource,
        lease: crate::media_job::ImportLease,
        prepared: PreparedImport,
    ) -> Result<MediaImportResult, MediaImportError> {
        let result = self
            .import_local_inner(app, input, source, &lease, prepared)
            .await;
        if result.is_err() {
            let cancelled = lease.is_cancelled();
            let stage = if cancelled { "cancelled" } else { "failed" };
            kw_storage::jobs::stage(self.db.pool(), lease.id(), stage,
                if cancelled { None } else { Some("Media import failed. Check the desktop diagnostics and provider configuration.") })
                .await.map_err(|e| MediaImportError::Persistence { detail: e.to_string() })?;
            if cancelled {
                lease.finish_cancelled();
            } else {
                lease.finish(&result.as_ref().cloned().map_err(ToString::to_string));
            }
        } else {
            lease.finish(&result.as_ref().cloned().map_err(ToString::to_string));
        }
        result
    }

    pub(crate) async fn submit_upload(
        self: &Arc<Self>,
        app: AppHandle,
        upload: kw_local_api::runtime::Upload,
    ) -> Result<serde_json::Value, kw_local_api::ApiError> {
        let (lease, mut prepared) = self.begin_import(false, None).await.map_err(|e| match e {
            MediaImportError::Busy(_) => kw_local_api::ApiError::new(
                kw_local_api::ErrorCode::Conflict,
                "another import is running",
            ),
            _ => kw_local_api::ApiError::new(
                kw_local_api::ErrorCode::Unavailable,
                "no speech service is chosen, or the chosen one can't be used; check Settings > Transcription in the desktop app",
            ),
        })?;
        prepared.upload_name = Some(upload.name().to_owned());
        let id = lease.id().to_owned();
        let runtime = Arc::clone(self);
        tokio::spawn(async move {
            let _ = runtime
                .run_import(
                    &app,
                    ImportInput::Internal(upload.path()),
                    MediaImportSource::Audio,
                    lease,
                    prepared,
                )
                .await;
            drop(upload);
        });
        let job = kw_storage::jobs::get(self.db.pool(), &id)
            .await
            .map_err(|_| kw_local_api::ApiError::internal())?
            .ok_or_else(kw_local_api::ApiError::internal)?;
        serde_json::to_value(job).map_err(|_| kw_local_api::ApiError::internal())
    }

    pub(crate) async fn cancel_job(
        &self,
        id: &str,
    ) -> Result<serde_json::Value, kw_local_api::ApiError> {
        let job = kw_storage::jobs::get(self.db.pool(), id)
            .await
            .map_err(|_| kw_local_api::ApiError::internal())?
            .ok_or_else(|| kw_local_api::ApiError::not_found("job"))?;
        if job.stage == "cancelled" {
            return serde_json::to_value(job).map_err(|_| kw_local_api::ApiError::internal());
        }
        self.jobs.cancel(id).map_err(|_| {
            kw_local_api::ApiError::new(
                kw_local_api::ErrorCode::Conflict,
                "job is saving or already finished",
            )
        })?;
        Ok(serde_json::json!({"id": id, "cancellation_requested": true}))
    }
    /// Load the catalogue and hold the handles a transcription needs, without
    /// touching the network.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        policy: NetworkPolicy,
        credentials: Arc<dyn CredentialStore>,
        local_port: LocalPort,
        local_model: Arc<RwLock<Option<String>>>,
        local_sherpa: crate::local_asr::Selection,
        local_revive: Arc<dyn crate::local_model::Revive>,
        local_speech: crate::local_model::SpeechTools,
        local_users: crate::local_model::ServerUsers,
        db: Db,
    ) -> Result<Self, String> {
        Self::rooted(
            policy,
            credentials,
            local_port,
            local_model,
            local_sherpa,
            local_revive,
            local_speech,
            local_users,
            db,
            kw_storage::paths::sidecar_dir().path,
        )
    }

    /// [`Self::new`], with the directory downloaded sidecars live in supplied
    /// rather than read from the environment.
    ///
    /// Injected for the reason `binary_locator::locate` takes its search inputs
    /// as parameters: a test that reads the real install directory is a test
    /// about the machine. These two used to assert "nothing was downloaded in
    /// this test" against the real path, which held only while nobody had ever
    /// used the feature -- and stopped holding the moment a bench check on
    /// 2026-08-28 installed ffmpeg through the screen. A suite that fails
    /// because the application was used is a suite nobody can trust.
    #[allow(clippy::too_many_arguments)]
    fn rooted(
        policy: NetworkPolicy,
        credentials: Arc<dyn CredentialStore>,
        local_port: LocalPort,
        local_model: Arc<RwLock<Option<String>>>,
        local_sherpa: crate::local_asr::Selection,
        local_revive: Arc<dyn crate::local_model::Revive>,
        local_speech: crate::local_model::SpeechTools,
        local_users: crate::local_model::ServerUsers,
        db: Db,
        sidecar_root: PathBuf,
    ) -> Result<Self, String> {
        let catalog = Catalog::shipped().map_err(|err| err.to_string())?;
        Ok(Self {
            catalog,
            policy,
            credentials,
            local_port,
            local_model,
            local_sherpa,
            local_revive,
            local_speech,
            local_users,
            db,
            sidecar_root,
            recording_directory: kw_notes_core::recordings::recording_dir(),
            jobs: crate::media_job::ImportJobs::default(),
        })
    }

    /// Convert `input` with ffmpeg, read the result, and transcribe it.
    ///
    /// Keep the scratch WAV through transcription so a successful import can
    /// copy it into owned storage. The caller removes scratch on either outcome.
    async fn convert_and_transcribe<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        ffmpeg: &Path,
        input: &Path,
        scratch: &Path,
        lease: Option<&crate::media_job::ImportLease>,
    ) -> Result<(kw_transcription_core::Transcript, u64), MediaImportError> {
        let prepared = self.prepare().await?;
        self.convert_prepared(app, ffmpeg, input, scratch, lease, prepared)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn convert_prepared<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        ffmpeg: &Path,
        input: &Path,
        scratch: &Path,
        lease: Option<&crate::media_job::ImportLease>,
        prepared: PreparedImport,
    ) -> Result<(kw_transcription_core::Transcript, u64), MediaImportError> {
        if let Some(lease) = lease {
            let (provider, model) = prepared.identity();
            lease.route(provider, model);
            lease.stage(crate::media_job::ImportStage::Converting);
            kw_storage::jobs::stage(self.db.pool(), lease.id(), "converting", None)
                .await
                .map_err(|e| MediaImportError::Persistence {
                    detail: e.to_string(),
                })?;
        }
        let _ = app;

        let output = scratch.join("converted.wav");
        let free = crate::recording_attach::available_bytes(scratch)
            .map_err(|e| MediaImportError::io(scratch, e))?;
        let limit = conversion_limit(free)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // ffmpeg truncates the supplied output with -y. Establish its private
            // inode before the subprocess can write the first decoded sample.
            std::fs::File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&output)
                .map_err(|error| MediaImportError::io(&output, error))?;
        }
        let args = ffmpeg_convert_args(input, &output, limit);
        let outcome = run_cancellable_sidecar(ffmpeg, &args, lease)
            .await
            .map_err(|source| MediaImportError::io(ffmpeg, source))?;

        if !outcome.success || !output.is_file() {
            return Err(MediaImportError::Conversion {
                detail: if outcome.stderr_tail.trim().is_empty() {
                    "ffmpeg exited without producing an output file. The source may not be a \
                     readable audio or video file."
                        .to_owned()
                } else {
                    outcome.stderr_tail
                },
            });
        }

        use tokio::io::AsyncReadExt as _;
        let decoded = tokio::fs::File::open(&output)
            .await
            .map_err(|e| MediaImportError::io(&output, e))?;
        if decoded
            .metadata()
            .await
            .map_err(|e| MediaImportError::io(&output, e))?
            .len()
            >= limit
        {
            return Err(MediaImportError::Conversion {
                detail: "decoded media reached the conversion storage limit".into(),
            });
        }
        let mut wav = Vec::new();
        decoded
            .take(limit)
            .read_to_end(&mut wav)
            .await
            .map_err(|source| MediaImportError::io(&output, source))?;
        if wav.len() as u64 >= limit {
            return Err(MediaImportError::Conversion {
                detail: "decoded media reached the conversion storage limit".into(),
            });
        }
        if wav.len() <= WAV_HEADER_LEN {
            return Err(MediaImportError::Conversion {
                detail: "the converted file has no audio in it. The source may have no audio \
                         track."
                    .to_owned(),
            });
        }
        let duration_ms = wav_duration_ms(wav.len());

        if let Some(lease) = lease {
            lease.stage(crate::media_job::ImportStage::Transcribing);
            kw_storage::jobs::stage(self.db.pool(), lease.id(), "transcribing", None)
                .await
                .map_err(|e| MediaImportError::Persistence {
                    detail: e.to_string(),
                })?;
        }
        let transcript = if let Some(lease) = lease {
            tokio::select! {
                biased;
                _ = lease.cancelled() => return Err(MediaImportError::Busy("import cancelled".into())),
                result = self.transcribe(wav, prepared) => result?,
            }
        } else {
            self.transcribe(wav, prepared).await?
        };
        Ok((transcript, duration_ms))
    }

    /// Exercise internally staged inputs through the normal progress pipeline.
    #[cfg(all(test, feature = "tauri-test"))]
    async fn import_local_file<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        path: &Path,
        source: MediaImportSource,
    ) -> Result<MediaImportResult, MediaImportError> {
        let (lease, prepared) = self.begin_import(true, None).await?;
        self.run_import(app, ImportInput::Internal(path), source, lease, prepared)
            .await
    }

    async fn import_picked<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        input: Arc<crate::picked_input::PickedInput>,
        source: MediaImportSource,
        retry_of: Option<&str>,
    ) -> Result<MediaImportResult, MediaImportError> {
        let (lease, prepared) = self.begin_import(true, retry_of).await?;
        self.run_import(app, ImportInput::Picked(input), source, lease, prepared)
            .await
    }

    async fn import_local_inner<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        input: ImportInput<'_>,
        source: MediaImportSource,
        lease: &crate::media_job::ImportLease,
        prepared: PreparedImport,
    ) -> Result<MediaImportResult, MediaImportError> {
        let scratch = new_scratch_dir(lease.id())?;
        let _cleanup = ScratchCleanup(scratch.clone());
        let (input, selected) = match input {
            ImportInput::Internal(path) => (check_importable_file(path)?, path.to_path_buf()),
            ImportInput::Picked(file) => {
                let selected = file.path.clone();
                let dest = scratch.clone();
                let staged = tokio::task::spawn_blocking(move || file.stage_media(&dest))
                    .await
                    .map_err(|e| MediaImportError::io(&selected, std::io::Error::other(e)))?
                    .map_err(|e| MediaImportError::io(&selected, e))?;
                (staged, selected)
            }
        };
        let ffmpeg = self.locate_executable(MediaSidecar::Ffmpeg)?;
        let original = prepared
            .upload_name
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or(selected);
        let outcome = self
            .convert_prepared(app, &ffmpeg, &input, &scratch, Some(lease), prepared)
            .await;
        let result = match outcome {
            Ok((transcript, _)) => {
                lease.begin_saving().map_err(MediaImportError::Busy)?;
                kw_storage::jobs::stage(self.db.pool(), lease.id(), "saving", None)
                    .await
                    .map_err(|e| MediaImportError::Persistence {
                        detail: e.to_string(),
                    })?;
                save_import_job(
                    &self.db,
                    transcript,
                    source,
                    &original,
                    &scratch.join("converted.wav"),
                    &self.recording_directory,
                    Some(lease.id()),
                )
                .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = std::fs::remove_dir_all(&scratch) {
            tracing::warn!(%error, "could not remove media import scratch directory");
        }
        result
    }

    /// Import media fetched from a URL by the yt-dlp sidecar. See the module
    /// doc for exactly what protection applies to the fetch and what does
    /// not.
    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    pub async fn import_url<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        url: &str,
    ) -> Result<MediaImportResult, MediaImportError> {
        let validated = validate_import_url(url)?;
        let host = validated.host_str().unwrap_or("").to_owned();

        let ytdlp = self.locate_executable(MediaSidecar::YtDlp)?;
        let ffmpeg = self.locate_executable(MediaSidecar::Ffmpeg)?;

        let scratch = new_scratch_dir(&uuid::Uuid::new_v4().to_string())?;

        let outcome = self
            .fetch_and_transcribe(app, &ytdlp, &ffmpeg, url, &scratch)
            .await;
        let result = match outcome {
            Ok((transcript, _)) => {
                save_import(
                    &self.db,
                    transcript,
                    MediaImportSource::Url { host },
                    Path::new("download.wav"),
                    &scratch.join("converted.wav"),
                    &self.recording_directory,
                )
                .await
            }
            Err(error) => Err(error),
        };
        let _ = std::fs::remove_dir_all(&scratch);
        result
    }

    #[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
    async fn fetch_and_transcribe<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        ytdlp: &Path,
        ffmpeg: &Path,
        url: &str,
        scratch: &Path,
    ) -> Result<(kw_transcription_core::Transcript, u64), MediaImportError> {
        emit_progress(app, MediaImportProgress::Fetching);

        let template = scratch.join(format!("{DOWNLOAD_PREFIX}.%(ext)s"));
        let args = ytdlp_download_args(url, &template);
        let outcome = run_sidecar_process(ytdlp, &args)
            .await
            .map_err(|source| MediaImportError::io(ytdlp, source))?;

        if !outcome.success {
            return Err(MediaImportError::Fetch {
                detail: if outcome.stderr_tail.trim().is_empty() {
                    "yt-dlp exited with an error and produced no diagnostics".to_owned()
                } else {
                    outcome.stderr_tail
                },
            });
        }

        let downloaded = pick_downloaded_file(scratch, DOWNLOAD_PREFIX)?;
        self.convert_and_transcribe(app, ffmpeg, &downloaded, scratch, None)
            .await
    }
}

fn emit_progress<R: Runtime>(app: &AppHandle<R>, progress: MediaImportProgress) {
    if let Err(err) = app.emit(PROGRESS_EVENT, progress) {
        tracing::debug!(error = %err, "could not report media import progress");
    }
}

/* --------------------------------------------------------------- commands */

/// Report ffmpeg's and yt-dlp's availability and install state.
#[tauri::command]
pub async fn media_import_status(
    runtime: State<'_, Arc<MediaImportRuntime>>,
) -> Result<Vec<SidecarStatus>, String> {
    Ok(vec![
        runtime.sidecar_status(MediaSidecar::Ffmpeg),
        runtime.sidecar_status(MediaSidecar::YtDlp),
    ])
}

/// Install one media-import sidecar. Explicit: nothing downloads on its own.
#[tauri::command]
pub async fn media_import_install_sidecar<R: Runtime>(
    app: AppHandle<R>,
    runtime: State<'_, Arc<MediaImportRuntime>>,
    sidecar: MediaSidecar,
) -> Result<(), String> {
    let download = crate::activity::Download::begin(&app, "media", sidecar.catalog_name()).await?;
    let result = runtime
        .install_sidecar(&app, sidecar)
        .await
        .map_err(|err| err.to_string());
    download.finish(result).await
}

/// Import a local audio file.
///
/// **`path` is refused unless a real OS dialog returned it.** The renderer
/// supplies a plain string here, so the string alone proves nothing; it must be
/// one [`crate::commands::pick_import_file`] recorded, and still lead to the
/// file that was chosen. Without that check a compromised renderer could name
/// any local file and, with a cloud transcription provider configured, watch
/// its contents leave the machine. See [`crate::commands::DialogGrants`] and
/// `docs/SECURITY.md`'s Webview section.
#[tauri::command]
pub async fn media_import_audio<R: Runtime>(
    app: AppHandle<R>,
    runtime: State<'_, Arc<MediaImportRuntime>>,
    grants: State<'_, crate::commands::DialogGrants>,
    path: String,
    retry_of: Option<String>,
) -> Result<MediaImportResult, String> {
    let granted = grants.authorise(&path)?;
    let picked = Arc::downgrade(&granted);
    let runtime = Arc::clone(runtime.inner());
    let imported = tokio::spawn(async move {
        runtime
            .import_picked(&app, granted, MediaImportSource::Audio, retry_of.as_deref())
            .await
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|err| err.to_string())?;
    grants.release(&picked);
    Ok(imported)
}

/// Import a local video file. Only the label differs from audio import --
/// ffmpeg strips any video track either way, and the same dialog grant is
/// required.
#[tauri::command]
pub async fn media_import_video<R: Runtime>(
    app: AppHandle<R>,
    runtime: State<'_, Arc<MediaImportRuntime>>,
    grants: State<'_, crate::commands::DialogGrants>,
    path: String,
    retry_of: Option<String>,
) -> Result<MediaImportResult, String> {
    let granted = grants.authorise(&path)?;
    let picked = Arc::downgrade(&granted);
    let runtime = Arc::clone(runtime.inner());
    let imported = tokio::spawn(async move {
        runtime
            .import_picked(&app, granted, MediaImportSource::Video, retry_of.as_deref())
            .await
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|err| err.to_string())?;
    grants.release(&picked);
    Ok(imported)
}

enum ImportInput<'a> {
    Internal(&'a Path),
    Picked(Arc<crate::picked_input::PickedInput>),
}

struct ScratchCleanup(PathBuf);
impl Drop for ScratchCleanup {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "could not clean import scratch directory");
            }
        }
    }
}
/// A local engine for an import, and the import's use of the whisper server
/// when that is the engine.
type LocalEngine = (
    Option<Box<dyn kw_transcription_core::local::LocalTranscriber>>,
    Option<crate::local_model::ServerUse>,
);

struct PreparedImport {
    upload_name: Option<String>,
    transport: Transport,
    local: Option<Box<dyn kw_transcription_core::local::LocalTranscriber>>,
    /// The import's use of the whisper server, from reading its port in
    /// `prepare` until `transcribe` has its answer (KNEG-414). It travels with
    /// the import, so every way an import ends -- done, failed, cancelled --
    /// drops it.
    server_use: Option<crate::local_model::ServerUse>,
}
impl PreparedImport {
    fn identity(&self) -> (String, Option<String>) {
        match &self.transport {
            Transport::Local { .. } => (
                "local".into(),
                self.local.as_ref().and_then(|e| e.model_name()),
            ),
            Transport::HttpBatch {
                provider, model, ..
            } => (provider.clone(), Some(model.clone())),
            Transport::ProviderClient {
                provider, model, ..
            } => (format!("{provider:?}").to_lowercase(), model.clone()),
        }
    }
}
#[tauri::command]
pub fn media_import_snapshot(
    runtime: State<'_, Arc<MediaImportRuntime>>,
) -> Option<crate::media_job::ImportSnapshot> {
    runtime.jobs.snapshot()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod retained_import_tests;
