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

/* -------------------------------------------------------------- pure helpers */
//
// Everything below this line takes and returns ordinary types -- no
// `AppHandle`, no `State`. Naming a Tauri-dependent function as a value in a
// test kills the whole test binary on Windows, so the parts worth unit
// testing are kept free of Tauri entirely, the same way `meeting.rs`,
// `updater.rs` and `calendar.rs` do.

/// Validate a user-typed URL against the network boundary, under
/// [`RequestPurpose::UserTriggeredMediaImport`] and no other purpose.
///
/// Goes one step further than [`kw_network_policy::validate`] on its own:
/// that function permits any host over `https`, including a private or
/// link-local one, because most purposes have no reason to special-case a
/// host string and `https` to an internal address is nobody's SSRF vector
/// *through this function*. URL import is different -- "fetch whatever is at
/// this address" is exactly the shape yt-dlp's generic extractor takes, so a
/// private-looking host is refused outright here rather than left to the
/// process that is about to fetch it.
///
/// This is a string check on the URL as typed, made once, before anything is
/// spawned. It does not, and cannot, prove anything about where a hostname
/// resolves at the moment yt-dlp connects to it, or about any redirect yt-dlp
/// follows on its own -- see the module doc.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
fn validate_import_url(url: &str) -> Result<url::Url, MediaImportError> {
    let parsed = kw_network_policy::validate(url, RequestPurpose::UserTriggeredMediaImport)
        .map_err(|err| MediaImportError::UrlRefused {
            reason: err.to_string(),
        })?;

    let host = parsed
        .host_str()
        .ok_or_else(|| MediaImportError::UrlRefused {
            reason: "the url has no host".to_owned(),
        })?;

    if kw_network_policy::is_private_host(host) {
        return Err(MediaImportError::UrlRefused {
            reason: format!(
                "{host} looks like a private or link-local address; URL import only fetches \
                 addresses on the public internet"
            ),
        });
    }

    Ok(parsed)
}

const MAX_CONVERTED_BYTES: u64 = 512 * 1024 * 1024;

fn conversion_limit(free_bytes: u64) -> Result<u64, MediaImportError> {
    let limit = free_bytes
        .saturating_sub(64 * 1024 * 1024)
        .min(MAX_CONVERTED_BYTES);
    if limit <= 44 {
        return Err(MediaImportError::Conversion {
            detail: "insufficient disk space for decoded audio".into(),
        });
    }
    Ok(limit)
}

/// The demuxers an imported file may be read with: the containers behind
/// every extension the import dialog and the upload route accept (`mov`
/// covers mp4, m4a and m4v; `ogg` covers opus; `asf` covers wma).
const MEDIA_FORMAT_WHITELIST: &str = "wav,mp3,mov,matroska,webm,ogg,flac,aac,asf,avi,aiff";

/// The ffmpeg arguments that convert any readable audio or video file to 16
/// kHz mono WAV.
///
/// `-vn` drops any video stream. Harmless when there was never one -- a plain
/// audio file passes through untouched by it -- which is exactly why audio
/// and video import share one conversion path.
///
/// The input cannot select playlist demuxers or network protocols, whether it
/// came from the upload route or the import dialog: a file named `.mp4` can
/// hold an HLS or DASH playlist, and the dialog's filter checks only the name.
fn ffmpeg_convert_args(input: &Path, output: &Path, limit: u64) -> Vec<String> {
    vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-y".to_owned(),
        "-protocol_whitelist".to_owned(),
        "file,pipe".to_owned(),
        "-format_whitelist".to_owned(),
        MEDIA_FORMAT_WHITELIST.to_owned(),
        "-i".to_owned(),
        input.display().to_string(),
        "-vn".to_owned(),
        "-ac".to_owned(),
        "1".to_owned(),
        "-ar".to_owned(),
        kw_audio_core::wav::TARGET_SAMPLE_RATE.to_string(),
        "-f".to_owned(),
        "wav".to_owned(),
        "-fs".to_owned(),
        limit.to_string(),
        output.display().to_string(),
    ]
}

/// The largest file yt-dlp will keep. Best-effort: yt-dlp can only enforce
/// this against a size the remote server declares in advance, and a server
/// that does not declare one is not capped by this flag at all.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
const YT_DLP_MAX_FILESIZE: &str = "500M";

/// How long yt-dlp will wait on a stalled connection before giving up.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
const YT_DLP_SOCKET_TIMEOUT_SECS: u32 = 30;

/// The yt-dlp arguments for fetching `url` to `output_template`.
///
/// `output_template` should end in a fixed prefix and `.%(ext)s`, so the
/// caller can find the one file this produces by prefix without trusting
/// anything yt-dlp printed. Passed as a real argv entry, not through a shell,
/// so nothing in `url` needs escaping.
///
/// What each flag does and does not guarantee:
/// * `-f bestaudio/best` prefers an audio-only stream, so there is nothing
///   for yt-dlp to merge and no second ffmpeg (yt-dlp's own, not this
///   application's pinned one) gets invoked to merge it.
/// * `--max-filesize` and `--socket-timeout` bound yt-dlp's own transfer.
///   Real, but best-effort against a server that does not declare a size
///   upfront.
/// * `--no-playlist` fetches the one item the URL names, not a whole
///   playlist it might belong to.
/// * `--no-update` and `--no-config` stop yt-dlp from checking for its own
///   updates or reading a config file this application did not write.
/// * `--restrict-filenames` keeps the produced filename plain ASCII, which
///   matters because native binaries on this machine (ffmpeg included) can
///   choke on a path with unusual characters in it.
///
/// None of these touch DNS resolution, redirect-following, or certificate
/// validation inside yt-dlp's own fetch -- see the module doc.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
fn ytdlp_download_args(url: &str, output_template: &Path) -> Vec<String> {
    vec![
        "--no-playlist".to_owned(),
        "--no-update".to_owned(),
        "--no-config".to_owned(),
        "--restrict-filenames".to_owned(),
        "-f".to_owned(),
        "bestaudio/best".to_owned(),
        "--max-filesize".to_owned(),
        YT_DLP_MAX_FILESIZE.to_owned(),
        "--socket-timeout".to_owned(),
        YT_DLP_SOCKET_TIMEOUT_SECS.to_string(),
        "-o".to_owned(),
        output_template.display().to_string(),
        url.to_owned(),
    ]
}

/// The fixed base name yt-dlp is asked to write its download as, so the
/// produced file can be found by prefix rather than by parsing anything
/// yt-dlp printed.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
const DOWNLOAD_PREFIX: &str = "downloaded";

/// The byte length of the canonical WAV header
/// ([`kw_audio_core::wav`]'s `HEADER_LEN`, not exported, so restated as the
/// fixed constant it is).
const WAV_HEADER_LEN: usize = 44;

/// How long a 16 kHz mono 16-bit WAV of `byte_len` bytes plays for.
fn wav_duration_ms(byte_len: usize) -> u64 {
    let data_len = byte_len.saturating_sub(WAV_HEADER_LEN) as u64;
    let samples = data_len / 2;
    samples.saturating_mul(1000) / u64::from(kw_audio_core::wav::TARGET_SAMPLE_RATE)
}

/// The last `max` bytes of `bytes`, without indexing directly (this workspace
/// warns on it, and `-D warnings` makes that an error).
fn tail_bytes(bytes: &[u8], max: usize) -> &[u8] {
    let start = bytes.len().saturating_sub(max);
    bytes.get(start..).unwrap_or(bytes)
}

/// Check an internally staged upload before converting it. Native picker
/// imports read from a held file handle through `PickedInput::stage_media`.
fn check_importable_file(path: &Path) -> Result<PathBuf, MediaImportError> {
    if !path.is_file() {
        return Err(MediaImportError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "not a file"),
        ));
    }
    Ok(path.to_path_buf())
}

/// yt-dlp's own markers for a download that has not finished yet. A file
/// bearing one of these must never be mistaken for the finished download,
/// even if yt-dlp's exit code were somehow misleading -- a partially fetched
/// file must not be presented as a complete import.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
const INCOMPLETE_DOWNLOAD_SUFFIXES: [&str; 2] = [".part", ".ytdl"];

/// Find the one file a sidecar left behind in `dir` whose name starts with
/// `prefix`.
///
/// Zero matches and more than one are both reported rather than guessed at:
/// zero means the process did not produce what it claimed to, and more than
/// one means this function's assumption about the output shape is wrong --
/// either way, picking one silently would risk transcribing the wrong file.
/// A file still carrying one of [`INCOMPLETE_DOWNLOAD_SUFFIXES`] is excluded
/// outright rather than counted as a match.
#[allow(dead_code)] // dormant: see URL IMPORT, DORMANT in the module doc.
fn pick_downloaded_file(dir: &Path, prefix: &str) -> Result<PathBuf, MediaImportError> {
    let mut matches: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|source| MediaImportError::io(dir, source))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(prefix)
                        && !INCOMPLETE_DOWNLOAD_SUFFIXES
                            .iter()
                            .any(|suffix| name.ends_with(suffix))
                })
        })
        .collect();

    match matches.len() {
        0 => Err(MediaImportError::Fetch {
            detail: "yt-dlp finished but left no downloaded file behind".to_owned(),
        }),
        1 => Ok(matches.remove(0)),
        found => Err(MediaImportError::Fetch {
            detail: format!("yt-dlp finished but left {found} files behind, expected exactly one"),
        }),
    }
}

/// What running a one-shot sidecar process produced.
struct ProcessOutcome {
    success: bool,
    /// Bounded to [`STDERR_TAIL_BYTES`]. Never logged wholesale -- surfaced
    /// only in the error a caller sees when the process failed.
    stderr_tail: String,
}

/// Run `executable` to completion and report whether it succeeded.
///
/// No health check and no long-lived handle: unlike the loopback servers
/// `kw_sidecar::process` manages, ffmpeg and yt-dlp are one-shot children that
/// exit when they are done. Standard input is closed so neither can block
/// waiting for it; standard output is discarded (yt-dlp writes titles and
/// filenames there, never logged); standard error is kept, bounded, for when
/// something needs explaining.
async fn run_sidecar_process(
    executable: &Path,
    args: &[String],
) -> std::io::Result<ProcessOutcome> {
    run_cancellable_sidecar(executable, args, None).await
}

async fn run_cancellable_sidecar(
    executable: &Path,
    args: &[String],
    lease: Option<&crate::media_job::ImportLease>,
) -> std::io::Result<ProcessOutcome> {
    let mut command = tokio::process::Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW. A console flashing up during an import would be
        // its own bug report, the same reason `kw_sidecar::process` sets it.
        command.creation_flags(0x0800_0000);
    }

    use tokio::io::AsyncReadExt as _;
    command.stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("missing stderr pipe"))?;
    let reader = tokio::spawn(async move {
        let mut tail = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let count = stderr.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            tail.extend_from_slice(buffer.get(..count).unwrap_or_default());
            if tail.len() > STDERR_TAIL_BYTES {
                tail.drain(..tail.len() - STDERR_TAIL_BYTES);
            }
        }
        Ok::<_, std::io::Error>(tail)
    });
    let cancelled = async {
        match lease {
            Some(lease) => lease.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    let status = tokio::select! {
        biased;
        _ = cancelled => {
            let _ = child.start_kill();
            child.wait().await
        }
        status = child.wait() => status,
    };
    let stderr = reader.await.map_err(std::io::Error::other)??;
    let status = status?;
    Ok(ProcessOutcome {
        success: status.success()
            && !lease.is_some_and(crate::media_job::ImportLease::is_cancelled),
        stderr_tail: String::from_utf8_lossy(tail_bytes(&stderr, STDERR_TAIL_BYTES)).into_owned(),
    })
}

/// A fresh, empty scratch directory for one import, under the same
/// native-binary-safe root ffmpeg's model cache uses.
fn new_scratch_dir(id: &str) -> Result<PathBuf, MediaImportError> {
    let root = kw_storage::paths::audio_temp_dir().map_err(|source| {
        MediaImportError::io(std::path::Path::new("private audio scratch"), source)
    })?;
    let dir = root.join("import").join(id);
    kw_storage::paths::ensure_private_directory(&dir)
        .map_err(|source| MediaImportError::io(&dir, source))?;
    Ok(dir)
}

/// Turn a [`kw_sidecar::SidecarError`] from resolving a catalogue entry into
/// the honest reason this sidecar cannot be used here -- not published for
/// this platform, or a gap in the manifest. Distinct from "not installed",
/// which means it could be used here and simply has not been downloaded yet.
fn describe_unavailable(sidecar: MediaSidecar, err: kw_sidecar::SidecarError) -> MediaImportError {
    MediaImportError::SidecarUnavailable {
        sidecar: sidecar.catalog_name(),
        reason: err.to_string(),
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
    ) -> Result<(crate::media_job::ImportLease, PreparedImport), MediaImportError> {
        let lease = self.jobs.begin().map_err(MediaImportError::Busy)?;
        if desktop {
            kw_storage::jobs::create_desktop(self.db.pool(), lease.id()).await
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
                    if let Err(write) = kw_storage::jobs::stage(self.db.pool(), lease.id(), "failed", Some("Configured transcription route is unavailable. Check the desktop settings.")).await {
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
        let (lease, mut prepared) = self.begin_import(false).await.map_err(|e| match e {
            MediaImportError::Busy(_) => kw_local_api::ApiError::new(
                kw_local_api::ErrorCode::Conflict,
                "another import is running",
            ),
            _ => kw_local_api::ApiError::new(
                kw_local_api::ErrorCode::Unavailable,
                "configured transcription route is unavailable; check desktop settings",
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

    fn search_path(&self) -> SearchPath {
        SearchPath {
            bundled: None,
            downloaded: self.sidecar_root.clone(),
        }
    }

    fn is_installed(&self, sidecar: MediaSidecar) -> bool {
        let name = sidecar.catalog_name();
        self.catalog.resolve(name).ok().is_some_and(|(_, asset)| {
            kw_sidecar::locate(name, asset, &self.search_path(), &RealFs).is_installed()
        })
    }

    /// What can be said about one sidecar without a download.
    #[must_use]
    pub fn sidecar_status(&self, sidecar: MediaSidecar) -> SidecarStatus {
        SidecarStatus {
            sidecar,
            availability: crate::local_model::Availability::of(
                &self.catalog,
                sidecar.catalog_name(),
            ),
            installed: self.is_installed(sidecar),
        }
    }

    /// Find the installed executable, or explain honestly why there is none:
    /// not published for this platform, or published but not downloaded.
    fn locate_executable(&self, sidecar: MediaSidecar) -> Result<PathBuf, MediaImportError> {
        let name = sidecar.catalog_name();
        let (_, asset) = self
            .catalog
            .resolve(name)
            .map_err(|err| describe_unavailable(sidecar, err))?;

        let installation = kw_sidecar::locate(name, asset, &self.search_path(), &RealFs);
        installation
            .executable()
            .map(Path::to_path_buf)
            .ok_or_else(|| MediaImportError::SidecarNotInstalled {
                explain: installation.explain(name),
            })
    }

    /// Download, verify and unpack a media-import sidecar, reporting progress
    /// on [`PROGRESS_EVENT`].
    pub async fn install_sidecar<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        sidecar: MediaSidecar,
    ) -> Result<(), MediaImportError> {
        let name = sidecar.catalog_name();
        let (spec, asset) = self
            .catalog
            .resolve(name)
            .map_err(|err| describe_unavailable(sidecar, err))?;

        let root = kw_storage::paths::sidecar_dir().path;

        kw_sidecar::install(&self.policy, spec, asset, &root, &mut |progress| {
            emit_progress(
                app,
                match progress {
                    kw_sidecar::Progress::Downloading { written, total } => {
                        MediaImportProgress::Downloading {
                            sidecar: name.to_owned(),
                            written,
                            total,
                        }
                    }
                    kw_sidecar::Progress::Verifying => MediaImportProgress::Verifying,
                    kw_sidecar::Progress::Extracting => MediaImportProgress::Extracting,
                },
            );
        })
        .await
        .map_err(|err| MediaImportError::SidecarInstall {
            sidecar: name,
            detail: err.to_string(),
        })?;

        emit_progress(app, MediaImportProgress::Done);
        Ok(())
    }

    /// The whisper server to send an import to, starting a new one if the
    /// recorded server has gone.
    ///
    /// The same rule dictation follows, and for a stronger reason: an import is
    /// often the only copy of a recording, so failing it against a dead port
    /// spends something that cannot be spent twice.
    ///
    /// With the import's use of the server (KNEG-414), taken before the port
    /// is read: a model change that is running is waited for, and none can
    /// begin until the import lets go of it.
    async fn whisper_server(
        &self,
    ) -> Result<(WhisperServer, crate::local_model::ServerUse), MediaImportError> {
        let using = self
            .local_users
            .begin(crate::local_model::ServerUser::Import)
            .await;
        let recorded = self.local_port.read().ok().and_then(|held| *held);
        let port =
            crate::local_model::ensure_whisper(&self.policy, recorded, self.local_revive.as_ref())
                .await
                .map_err(|detail| MediaImportError::Transcription { detail })?;

        let model = self.local_model.read().ok().and_then(|held| held.clone());
        Ok((
            whisper_for_import(
                self.policy.clone(),
                port,
                model,
                self.local_speech
                    .finder(kw_audio_core::vad::Context::NoteRecording),
            ),
            using,
        ))
    }

    /// The local engine for an import: the same one dictation would use, and
    /// the import's use of the whisper server when that is the engine.
    async fn local_engine(&self) -> Result<LocalEngine, MediaImportError> {
        match crate::local_asr::resolve(&self.local_sherpa) {
            Some(Ok(offline)) => Ok((Some(Box::new(offline)), None)),
            Some(Err(detail)) => Err(MediaImportError::RouteUnresolved { detail }),
            None => {
                let (server, using) = self.whisper_server().await?;
                Ok((
                    Some(
                        Box::new(server) as Box<dyn kw_transcription_core::local::LocalTranscriber>
                    ),
                    Some(using),
                ))
            }
        }
    }

    /// Resolve where a transcription would go right now -- the same setting
    /// and the same resolver dictation uses. Not cached: settings can change
    /// between imports.
    async fn route_transport(&self) -> Result<Transport, MediaImportError> {
        crate::dictation::resolve_saved_route(&self.db)
            .await
            .map_err(|detail| MediaImportError::RouteUnresolved { detail })
    }

    /// Send `wav` down the existing transcription route. Not a second path to
    /// a provider: the same [`Executor`] and the same resolved [`Transport`]
    /// a dictation would use.
    async fn prepare(&self) -> Result<PreparedImport, MediaImportError> {
        let transport = self.route_transport().await?;
        let (local, server_use) = if matches!(transport, Transport::Local { .. }) {
            self.local_engine().await?
        } else {
            (None, None)
        };
        Ok(PreparedImport {
            transport,
            local,
            server_use,
            upload_name: None,
        })
    }

    async fn transcribe(
        &self,
        wav: Vec<u8>,
        prepared: PreparedImport,
    ) -> Result<kw_transcription_core::Transcript, MediaImportError> {
        // `_using` lives to the end of this function, so the import holds the
        // server until its request is answered (KNEG-414).
        let PreparedImport {
            transport,
            local,
            server_use: _using,
            ..
        } = prepared;
        let executor = Executor::new(&self.policy, self.credentials.as_ref());
        let executor = match &local {
            Some(engine) => executor.with_local(engine.as_ref()),
            None => executor,
        };

        // Byte count only -- see `Executor::post_multipart`'s own logging,
        // which this inherits. Never the audio, never the transcript.
        tracing::info!(bytes = wav.len(), "importing media for transcription");

        executor
            .transcribe(&transport, wav)
            .await
            .map_err(|err| MediaImportError::Transcription {
                detail: err.to_string(),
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
        let (lease, prepared) = self.begin_import(true).await?;
        self.run_import(app, ImportInput::Internal(path), source, lease, prepared)
            .await
    }

    async fn import_picked<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        input: Arc<crate::picked_input::PickedInput>,
        source: MediaImportSource,
    ) -> Result<MediaImportResult, MediaImportError> {
        let (lease, prepared) = self.begin_import(true).await?;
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

/// Persist only after transcription succeeds; a failed transaction owns no file.
async fn save_import(
    db: &Db,
    transcript: kw_transcription_core::Transcript,
    source: MediaImportSource,
    original: &Path,
    converted: &Path,
    directory: &Path,
) -> Result<MediaImportResult, MediaImportError> {
    save_import_job(db, transcript, source, original, converted, directory, None).await
}

async fn save_import_job(
    db: &Db,
    transcript: kw_transcription_core::Transcript,
    source: MediaImportSource,
    original: &Path,
    converted: &Path,
    directory: &Path,
    job: Option<&str>,
) -> Result<MediaImportResult, MediaImportError> {
    let mut pending =
        crate::recording_attach::prepare_copy(db, converted.to_owned(), directory.to_owned())
            .await
            .map_err(|detail| MediaImportError::Persistence { detail })?;
    let original_name = original
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let title = original
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let duration_ms = (pending.duration * 1000.0).round() as u64;
    let segments: Vec<ImportedSegment> = transcript.segments.iter().map(Into::into).collect();
    let saved_segments: Vec<StoredImportSegment> = if transcript.segments.is_empty() {
        vec![StoredImportSegment {
            text: transcript.text.clone(),
            timestamp: 0.0,
            end_timestamp: pending.duration,
            words: Vec::new(),
        }]
    } else {
        transcript.segments.iter().map(Into::into).collect()
    };
    let note = kw_notes_core::notes::NewNote {
        title,
        content: String::new(),
        note_type: Some("import".to_owned()),
        transcript: Some(serde_json::to_string(&saved_segments).map_err(|e| {
            MediaImportError::Persistence {
                detail: e.to_string(),
            }
        })?),
        audio_duration_seconds: Some(pending.duration),
        // From the route the transcript came back from (KNEG-368).
        transcribed_by: crate::transcribed_by::route(&transcript.provider)
            .as_ref()
            .and_then(kw_notes_core::TranscribedBy::to_json),
        ..Default::default()
    };
    let retained_bytes = std::fs::metadata(&pending.path)
        .map_err(|e| MediaImportError::io(&pending.path, e))?
        .len();
    // Even cancellation during the commit must leave a published WAV intact.
    // Startup can remove an abandoned copy using its reservation.
    pending.committed = true;
    let saved = kw_notes_core::notes::create_with_recording_job(
        db.pool(),
        &note,
        &pending.key,
        pending.duration,
        &original_name,
        job,
    )
    .await;
    let (note_id, recording) = match saved {
        Ok(saved) => saved,
        Err(_) => {
            // A committed insert consumes its reservation. Even on a lost
            // reply keep the WAV until SQLite confirms the result.
            let row =
                kw_notes_core::recordings::ownership::attached_note(db.pool(), &pending.key).await;
            pending.committed = !matches!(row, Ok(None));
            let Some(note_id) = row.ok().flatten() else {
                return Err(MediaImportError::Persistence {
                    detail:
                        "Could not confirm the imported note. Check Activity before trying again."
                            .into(),
                });
            };
            let recording = kw_notes_core::recordings::get(db.pool(), note_id)
                .await
                .ok()
                .flatten()
                .filter(|recording| recording.storage_key == pending.key)
                .ok_or_else(|| MediaImportError::Persistence {
                    detail: "The imported recording changed. Check the saved note.".into(),
                })?;
            (note_id, recording)
        }
    };
    Ok(MediaImportResult {
        note_id,
        recording,
        retained_bytes,
        text: transcript.text,
        provider: transcript.provider,
        model: transcript.model,
        segments,
        duration_ms,
        source,
    })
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
    runtime
        .install_sidecar(&app, sidecar)
        .await
        .map_err(|err| err.to_string())
}

/// Import a local audio file.
///
/// **`path` is refused unless a real OS dialog returned it.** The renderer
/// supplies a plain string here, so the string alone proves nothing; the
/// canonical form of it must be one [`crate::commands::pick_import_file`]
/// recorded. Without that check a compromised renderer could name any local
/// file and, with a cloud transcription provider configured, watch its
/// contents leave the machine. See [`crate::commands::DialogGrants`] and
/// `docs/SECURITY.md`'s Webview section.
#[tauri::command]
pub async fn media_import_audio<R: Runtime>(
    app: AppHandle<R>,
    runtime: State<'_, Arc<MediaImportRuntime>>,
    grants: State<'_, crate::commands::DialogGrants>,
    path: String,
) -> Result<MediaImportResult, String> {
    let granted = grants.authorise(&path)?;
    let runtime = Arc::clone(runtime.inner());
    tokio::spawn(async move {
        runtime
            .import_picked(&app, granted, MediaImportSource::Audio)
            .await
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|err| err.to_string())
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
) -> Result<MediaImportResult, String> {
    let granted = grants.authorise(&path)?;
    let runtime = Arc::clone(runtime.inner());
    tokio::spawn(async move {
        runtime
            .import_picked(&app, granted, MediaImportSource::Video)
            .await
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|err| err.to_string())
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
mod tests {
    use super::*;

    /// A runtime whose sidecar directory is empty and belongs to this test.
    ///
    /// Returned with the `TempDir` alive, because dropping it deletes the
    /// directory and every assertion about "nothing is installed" would then be
    /// true for the wrong reason.
    async fn runtime() -> (MediaImportRuntime, tempfile::TempDir) {
        let root = tempfile::tempdir().unwrap();
        let rt = MediaImportRuntime::rooted(
            NetworkPolicy::new().unwrap(),
            Arc::new(kw_security::MemoryCredentialStore::new()),
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(None)),
            // No sherpa model selected: these tests are about import, not about
            // which local engine an import lands on.
            Arc::new(RwLock::new(None)),
            // Nor about reviving one. No port is recorded above, so nothing
            // here should ever ask.
            Arc::new(crate::local_model::RefusesToRevive),
            crate::local_model::SpeechTools::new(None, root.path(), root.path().join("scratch")),
            crate::local_model::ServerUsers::default(),
            Db::open_in_memory().await.unwrap(),
            root.path().to_path_buf(),
        )
        .unwrap();
        (rt, root)
    }

    #[test]
    fn an_import_asks_for_timings_and_finds_its_speech_first_when_it_can() {
        let finder: Arc<dyn kw_transcription_core::speech::FindSpeech> =
            Arc::new(kw_transcription_core::speech::SpeechFinder::new(
                "vad.exe".into(),
                "silero.bin".into(),
                kw_audio_core::vad::VadConfig::default(),
                "scratch".into(),
            ));
        let server = whisper_for_import(NetworkPolicy::new().unwrap(), 8178, None, Some(finder));
        assert!(server.asks_for_timings());
        assert!(server.finds_speech_first());
        // Without the tools, whole, as before -- never a failed import.
        let whole = whisper_for_import(NetworkPolicy::new().unwrap(), 8178, None, None);
        assert!(whole.asks_for_timings());
        assert!(!whole.finds_speech_first());
    }

    #[cfg(feature = "tauri-test")]
    #[tokio::test]
    async fn failed_import_exposes_error_and_releases_app_wide_slot() {
        let (runtime, root) = runtime().await;
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let missing = root.path().join("missing.wav");
        let lease = runtime.jobs.begin().unwrap();
        assert!(runtime
            .import_local_file(app.handle(), &missing, MediaImportSource::Audio)
            .await
            .unwrap_err()
            .to_string()
            .contains("Another media import"));
        drop(lease);
        let first_id = runtime.jobs.snapshot().unwrap().operation_id;
        assert!(runtime
            .import_local_file(app.handle(), &missing, MediaImportSource::Audio)
            .await
            .is_err());
        let failed = runtime.jobs.snapshot().unwrap();
        assert_ne!(failed.operation_id, first_id);
        assert_eq!(failed.stage, crate::media_job::ImportStage::Failed);
        assert!(failed.error.is_some());
        assert!(runtime.jobs.begin().is_ok());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    /* ------------------------------------------------------- url validation */

    #[test]
    fn an_ordinary_https_url_is_accepted() {
        assert!(validate_import_url("https://cdn.example.com/clip.mp4").is_ok());
    }

    #[test]
    fn plaintext_is_refused() {
        let err = validate_import_url("http://example.com/clip.mp4").unwrap_err();
        assert!(matches!(err, MediaImportError::UrlRefused { .. }));
    }

    #[test]
    fn a_blocked_vendor_host_is_refused() {
        // domain-scanner:allow-next-line a negative test must name the host it asserts is blocked
        let err = validate_import_url("https://api.openwhispr.com/x.mp4").unwrap_err();
        match err {
            MediaImportError::UrlRefused { reason } => assert!(reason.contains("blocked")),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn a_private_or_link_local_host_is_refused_even_over_https() {
        // The gap this function closes beyond `kw_network_policy::validate`:
        // that function alone permits any host over https, private or not.
        for url in [
            "https://169.254.169.254/latest/meta-data/",
            "https://127.0.0.1/x.mp4",
            "https://192.168.1.5/video.mp4",
            "https://localhost/x.mp4",
            "https://internal-box/x.mp4",
        ] {
            let err = validate_import_url(url).unwrap_err();
            assert!(
                matches!(err, MediaImportError::UrlRefused { .. }),
                "{url} should be refused"
            );
        }
    }

    #[test]
    fn an_ordinary_public_host_is_not_mistaken_for_a_private_one() {
        for url in [
            "https://www.youtube.com/watch?v=abc",
            "https://cdn.example.com/a/b/c.mp4",
        ] {
            assert!(validate_import_url(url).is_ok(), "{url} should be accepted");
        }
    }

    #[test]
    fn no_refusal_message_contains_a_query_string() {
        // The reason the source is reported as a host, never a full url: a
        // query string can carry a token.
        let err = validate_import_url("https://192.168.1.5/x?token=secret-value").unwrap_err();
        assert!(!err.to_string().contains("secret-value"));
    }

    /* --------------------------------------------------------------- ffmpeg */

    #[test]
    fn the_ffmpeg_conversion_targets_the_shared_sample_rate() {
        let args = ffmpeg_convert_args(
            Path::new("in.mp4"),
            Path::new("out.wav"),
            MAX_CONVERTED_BYTES,
        );
        assert!(args.contains(&kw_audio_core::wav::TARGET_SAMPLE_RATE.to_string()));
        assert!(args.contains(&"-vn".to_owned()), "video is always dropped");
        assert!(args.contains(&"1".to_owned()), "mono");
        assert!(args.iter().any(|a| a == "in.mp4"));
        assert!(args.iter().any(|a| a == "out.wav"));
    }

    #[test]
    fn every_ffmpeg_input_is_held_to_local_files_and_known_containers() {
        // Dialog imports as well as uploads: both whitelists are input
        // options, so both must come before `-i`.
        for args in [ffmpeg_convert_args(
            Path::new("in.mp4"),
            Path::new("out.wav"),
            MAX_CONVERTED_BYTES,
        )] {
            let input = args.iter().position(|a| a == "-i").unwrap();
            let value = |flag: &str| {
                let at = args.iter().position(|a| a == flag).unwrap();
                assert!(at < input, "{flag} must precede -i");
                args[at + 1].clone()
            };
            assert_eq!(value("-protocol_whitelist"), "file,pipe");
            let formats = value("-format_whitelist");
            for demuxer in ["mov", "ogg", "asf", "aiff"] {
                assert!(formats.split(',').any(|f| f == demuxer), "{demuxer}");
            }
            assert!(!formats.contains("hls") && !formats.contains("dash"));
            assert_eq!(args.last().map(String::as_str), Some("out.wav"));
        }
    }

    #[test]
    fn every_media_conversion_is_size_capped() {
        let reserve = 64 * 1024 * 1024;
        assert!(conversion_limit(reserve).is_err());
        assert_eq!(conversion_limit(reserve + 1024).unwrap(), 1024);
        let limit = conversion_limit(u64::MAX).unwrap();
        let uploaded = ffmpeg_convert_args(Path::new("in.mp4"), Path::new("out.wav"), limit);
        let fs = uploaded.iter().position(|a| a == "-fs").unwrap();
        assert_eq!(uploaded[fs + 1], MAX_CONVERTED_BYTES.to_string());
        assert_eq!(
            fs + 2,
            uploaded.len() - 1,
            "-fs sits right before the output"
        );
    }

    /* --------------------------------------------------------------- yt-dlp */

    #[test]
    fn the_ytdlp_arguments_carry_the_url_as_one_argv_entry() {
        // No shell is involved, so nothing in the url needs escaping -- this
        // is the property that makes that true: the url is the last element,
        // untouched.
        let args = ytdlp_download_args(
            "https://example.com/x?y=1&z=2",
            Path::new("/tmp/scratch/downloaded.%(ext)s"),
        );
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://example.com/x?y=1&z=2")
        );
        assert!(args.contains(&"--no-playlist".to_owned()));
        assert!(args.contains(&"--max-filesize".to_owned()));
        assert!(args.contains(&YT_DLP_MAX_FILESIZE.to_owned()));
    }

    /* ------------------------------------------------------------ wav bytes */

    #[test]
    fn duration_is_computed_from_the_converted_wav_length() {
        let one_second = WAV_HEADER_LEN + (kw_audio_core::wav::TARGET_SAMPLE_RATE as usize) * 2;
        assert_eq!(wav_duration_ms(one_second), 1000);
        assert_eq!(wav_duration_ms(WAV_HEADER_LEN), 0);
        assert_eq!(wav_duration_ms(0), 0, "a header-less length must not panic");
    }

    #[test]
    fn tail_bytes_keeps_only_the_end() {
        let data = b"0123456789";
        assert_eq!(tail_bytes(data, 4), b"6789");
        assert_eq!(
            tail_bytes(data, 100),
            data,
            "shorter than the cap is untouched"
        );
        assert_eq!(tail_bytes(data, 0), b"");
    }

    /* --------------------------------------------------- picking a download */

    #[test]
    fn exactly_one_matching_file_is_found() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("downloaded.webm"), b"x").unwrap();
        std::fs::write(dir.path().join("unrelated.txt"), b"y").unwrap();

        let found = pick_downloaded_file(dir.path(), "downloaded").unwrap();
        assert_eq!(
            found.file_name().and_then(|n| n.to_str()),
            Some("downloaded.webm")
        );
    }

    #[test]
    fn no_matching_file_is_reported_rather_than_guessed_at() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("unrelated.txt"), b"y").unwrap();

        let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
        assert!(matches!(err, MediaImportError::Fetch { .. }));
    }

    #[test]
    fn an_in_progress_download_is_never_mistaken_for_a_finished_one() {
        // A partially fetched file must not be presented as a complete
        // import, even if yt-dlp's exit code were somehow misleading.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("downloaded.mp4.part"), b"partial").unwrap();
        std::fs::write(dir.path().join("downloaded.f140.m4a.ytdl"), b"metadata").unwrap();

        let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
        assert!(matches!(err, MediaImportError::Fetch { .. }));
    }

    #[test]
    fn more_than_one_matching_file_is_reported_rather_than_the_first_one_chosen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("downloaded.f251.webm"), b"x").unwrap();
        std::fs::write(dir.path().join("downloaded.f140.m4a"), b"y").unwrap();

        let err = pick_downloaded_file(dir.path(), "downloaded").unwrap_err();
        match err {
            MediaImportError::Fetch { detail } => assert!(detail.contains('2')),
            other => panic!("{other}"),
        }
    }

    /* ------------------------------------------------------- sidecar lookup */

    #[tokio::test]
    async fn ffmpeg_and_yt_dlp_are_both_in_the_shipped_catalogue() {
        // If Task 10's pins ever moved or were renamed, this fails here rather
        // than as a confusing "not installed" from every import.
        let (rt, _root) = runtime().await;
        for sidecar in [MediaSidecar::Ffmpeg, MediaSidecar::YtDlp] {
            let name = sidecar.catalog_name();
            match rt.catalog.resolve(name) {
                Ok(_) | Err(kw_sidecar::SidecarError::NotPublished { .. }) => {}
                Err(other) => panic!("{name}: {other}"),
            }
        }
    }

    #[tokio::test]
    async fn a_sidecar_nobody_downloaded_reports_not_installed_with_an_explanation() {
        // The honesty requirement this exists for: a missing sidecar must
        // read as "not installed, here is how to fix it", not as a raw
        // "could not start process" error.
        let (rt, _root) = runtime().await;
        match rt.locate_executable(MediaSidecar::Ffmpeg) {
            Err(MediaImportError::SidecarNotInstalled { explain }) => {
                assert!(explain.to_lowercase().contains("ffmpeg") || explain.contains("Looked in"));
            }
            // A platform ffmpeg is not published for at all is a different,
            // equally honest outcome.
            Err(MediaImportError::SidecarUnavailable { .. }) => {}
            other => panic!("expected an honest refusal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn sidecar_status_never_claims_an_uninstalled_sidecar_is_installed() {
        let (rt, _root) = runtime().await;
        for sidecar in [MediaSidecar::Ffmpeg, MediaSidecar::YtDlp] {
            let status = rt.sidecar_status(sidecar);
            assert!(!status.installed, "nothing was downloaded in this test");
        }
    }

    /* ------------------------------------------------------ local file guard */
    //
    // `check_importable_file` and `DialogGrants::authorise` are the pure
    // extractions of the two decisions around an import. The IPC test below
    // additionally runs the exported commands through a mock Tauri webview.
    //
    // The two are deliberately separate questions. `authorise` answers "may
    // this path be read at all", and is the guard a compromised renderer meets;
    // `check_importable_file` answers "is what it names still a file", and only
    // ever sees a path that already passed the first.

    use crate::commands::DialogGrants;

    #[cfg(feature = "tauri-test")]
    fn invoke_import(
        webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        command: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value> {
        tauri::test::get_ipc_response(
            webview,
            tauri::webview::InvokeRequest {
                cmd: command.to_owned(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: webview.url().unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            },
        )
        .map(|response| response.deserialize::<serde_json::Value>().unwrap())
    }

    /// The JSON body for a command, with `path` at the dotted position
    /// `PATH_TAKING_COMMANDS` records for it.
    ///
    /// Built rather than written out because the shapes differ:
    /// `import_openwhispr` wraps the path in an `ImportRequest`, the other two
    /// take the string directly. Writing them out is what made the old loop a
    /// second copy of the list.
    #[cfg(feature = "tauri-test")]
    fn body_with_path(shape: &str, path: &str) -> serde_json::Value {
        let mut value = serde_json::Value::String(path.to_owned());
        for key in shape.split('.').rev() {
            let mut map = serde_json::Map::new();
            map.insert(key.to_owned(), value);
            value = serde_json::Value::Object(map);
        }
        value
    }

    /// A file that exists, so `canonicalize` has something to resolve.
    fn touch(dir: &std::path::Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"not really audio, just a file").unwrap();
        path
    }

    #[test]
    fn a_directory_is_not_an_importable_file() {
        let dir = tempfile::tempdir().unwrap();
        let err = check_importable_file(dir.path()).unwrap_err();
        assert!(matches!(err, MediaImportError::Io { .. }));
    }

    #[test]
    fn a_path_that_does_not_exist_is_not_an_importable_file() {
        let err = check_importable_file(std::path::Path::new("Z:/definitely/not/a/real/path.mp3"))
            .unwrap_err();
        assert!(matches!(err, MediaImportError::Io { .. }));
    }

    #[test]
    fn an_ordinary_file_is_importable_only_when_the_dialog_returned_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = touch(dir.path(), "clip.mp3");
        let grants = DialogGrants::default();

        // Before the dialog: existing, readable, ordinary -- and refused. This
        // test used to assert the first three alone, which made it a false
        // negative once the grant became the thing that decides.
        assert!(grants.authorised_path(file.to_str().unwrap()).is_err());

        let granted = grants.grant(&file).unwrap();
        let authorised = grants.authorised_path(file.to_str().unwrap()).unwrap();
        assert_eq!(authorised, granted);
        assert_eq!(check_importable_file(&authorised).unwrap(), granted);
    }

    #[test]
    fn a_path_the_dialog_never_returned_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let picked = touch(dir.path(), "picked.mp3");
        let never_picked = touch(dir.path(), "never-picked.mp3");

        let grants = DialogGrants::default();
        grants.grant(&picked).unwrap();

        // A sibling in the very directory the user did pick from is still not
        // the file they picked.
        assert!(grants
            .authorised_path(never_picked.to_str().unwrap())
            .is_err());
        assert!(grants.authorised_path(picked.to_str().unwrap()).is_ok());
    }

    #[test]
    fn a_granted_path_survives_two_imports() {
        // Retry-after-failure exists today: `NotesUpload.tsx`'s `catch` leaves
        // the picked path in state, so the same file can be tried again any
        // number of times after a failed conversion. A single-use grant would
        // break that, which is why the grant lasts the session.
        let dir = tempfile::tempdir().unwrap();
        let file = touch(dir.path(), "retry.mp3");

        let grants = DialogGrants::default();
        grants.grant(&file).unwrap();

        let first = grants.authorised_path(file.to_str().unwrap()).unwrap();
        let second = grants.authorised_path(file.to_str().unwrap()).unwrap();
        assert_eq!(first, second);
    }

    #[cfg(feature = "tauri-test")]
    #[tokio::test]
    async fn every_import_command_enforces_the_dialog_grant_at_the_ipc_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let never_picked = touch(dir.path(), "credentials");
        let retry = touch(dir.path(), "retry.mp3");

        let grants = DialogGrants::default();
        grants.grant(&retry).unwrap();
        let (runtime, _sidecar_root) = runtime().await;

        let app = tauri::test::mock_builder()
            .manage(crate::state::AppState::in_memory().await.unwrap())
            .manage(std::sync::Arc::new(runtime))
            .manage(grants)
            // Still this test's own list, and it has to be: `generate_handler!`
            // needs literal paths at expansion time, so it cannot be driven from
            // a const. What ties it to the application is
            // `commands::tests::every_path_taking_command_is_registered`, and what
            // ties it to the loop below is `PATH_TAKING_COMMANDS`. An entry added
            // there and not here fails on the assertion, carrying the real error.
            .invoke_handler(tauri::generate_handler![
                media_import_audio,
                media_import_video,
                crate::commands::import_openwhispr,
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();

        let foreign = tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: "media_import_audio".to_owned(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "https://example.invalid".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(serde_json::json!({"path": retry})),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_owned(),
            },
        )
        .unwrap_err();
        assert!(foreign.as_str().unwrap().contains("not allowed"));

        // Driven by the shared list rather than by a copy of it. A fourth
        // path-taking command is asserted by being added to
        // `PATH_TAKING_COMMANDS`, which is the whole point (KNEG-151); the array
        // is a fixed-length const, so this loop cannot silently become empty.
        let path = never_picked.display().to_string();
        for (command, shape) in crate::commands::PATH_TAKING_COMMANDS {
            let body = body_with_path(shape, &path);
            let error = invoke_import(&webview, command, body).unwrap_err();
            let message = error.as_str().unwrap();
            assert!(
                message.contains("not chosen through the import dialog"),
                "{command} did not enforce DialogGrants: {message}"
            );
        }

        // A failed conversion leaves NotesUpload's chosen path in renderer
        // state. The command must therefore accept the same dialog grant on a
        // retry; the empty sidecar root makes both attempts fail safely after
        // authorisation, without reading or uploading anything useful.
        let retry_body = serde_json::json!({ "path": retry.display().to_string() });
        let first = invoke_import(&webview, "media_import_audio", retry_body.clone()).unwrap_err();
        let second = invoke_import(&webview, "media_import_audio", retry_body).unwrap_err();
        assert_eq!(first, second);
        assert!(
            !first
                .as_str()
                .unwrap()
                .contains("not chosen through the import dialog"),
            "the grant was consumed by the first attempt: {first}"
        );
    }

    #[test]
    fn the_oldest_grant_is_evicted_past_the_bound() {
        let dir = tempfile::tempdir().unwrap();
        let grants = DialogGrants::default();

        let oldest = touch(dir.path(), "oldest.mp3");
        grants.grant(&oldest).unwrap();

        // One more than the bound allows, counting the one above.
        for n in 0..crate::commands::MAX_DIALOG_GRANTS {
            let path = touch(dir.path(), &format!("later-{n}.mp3"));
            grants.grant(&path).unwrap();
        }

        assert!(
            grants.authorised_path(oldest.to_str().unwrap()).is_err(),
            "the oldest grant should have been evicted"
        );
        let newest = dir.path().join(format!(
            "later-{}.mp3",
            crate::commands::MAX_DIALOG_GRANTS - 1
        ));
        assert!(grants.authorised_path(newest.to_str().unwrap()).is_ok());
    }

    #[test]
    fn an_ungranted_credential_file_is_refused_rather_than_read() {
        // The compromised-renderer case, in the shape
        // `an_export_filename_survives_a_hostile_title` uses for export: the
        // caller names a file it was never given and that it has no business
        // reading. Real files in a temp directory rather than `~/.aws`, so the
        // test asserts the refusal and not merely that the path is absent.
        let dir = tempfile::tempdir().unwrap();
        let credentials = touch(dir.path(), "credentials");
        let ssh_key = touch(dir.path(), "id_rsa");
        let innocuous = touch(dir.path(), "meeting.m4a");

        let grants = DialogGrants::default();
        grants.grant(&innocuous).unwrap();

        for hostile in [&credentials, &ssh_key] {
            let err = grants
                .authorised_path(hostile.to_str().unwrap())
                .unwrap_err();
            assert!(
                err.contains("not chosen through the import dialog"),
                "expected a refusal naming the dialog, got {err}"
            );
        }

        // Traversal does not launder an ungranted path either. This one
        // canonicalises perfectly well -- `subdir` exists, so it resolves to
        // the very `credentials` above -- and is refused on identity, because
        // the set holds resolved paths and not prefixes.
        std::fs::create_dir(dir.path().join("subdir")).unwrap();
        let traversal = dir.path().join("subdir").join("..").join("credentials");
        assert_eq!(
            std::fs::canonicalize(&traversal).unwrap(),
            std::fs::canonicalize(&credentials).unwrap(),
            "the traversal should reach the same file, or this asserts nothing"
        );
        assert!(grants.authorised_path(traversal.to_str().unwrap()).is_err());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod retained_import_tests {
    use super::*;
    fn transcript(timed: bool) -> kw_transcription_core::Transcript {
        kw_transcription_core::Transcript {
            text: "hello".to_owned(),
            provider: "fixture".to_owned(),
            model: None,
            segments: if timed {
                vec![kw_transcription_core::local::TimedSegment {
                    text: "hello".to_owned(),
                    start: 0.0,
                    end: 1.0,
                    words: Vec::new(),
                }]
            } else {
                vec![]
            },
        }
    }
    fn fixture(dir: &Path) -> PathBuf {
        let path = dir.join("original möte.wav");
        std::fs::write(
            &path,
            include_bytes!(
                "../../../../crates/transcription-core/tests/fixtures/speech-16k-mono.wav"
            ),
        )
        .unwrap();
        path
    }
    #[cfg(all(windows, feature = "tauri-test"))]
    #[tokio::test]
    #[ignore = "uses installed ffmpeg/Whisper with local fixtures; opt in explicitly"]
    async fn native_audio_video_import_pipeline() {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let original_bytes = std::fs::read(&original).unwrap();
        let policy = NetworkPolicy::new().unwrap();
        let catalog = Catalog::shipped().unwrap();
        let (spec, asset) = catalog.resolve("whisper").unwrap();
        let sidecar_root = kw_storage::paths::sidecar_dir().path;
        let installation = kw_sidecar::locate(
            "whisper",
            asset,
            &SearchPath {
                bundled: None,
                downloaded: sidecar_root.clone(),
            },
            &RealFs,
        );
        let port = kw_sidecar::port::allocate(
            kw_sidecar::PortRange {
                first: 18000,
                last: 19000,
            },
            &kw_sidecar::BindProbe,
        )
        .unwrap();
        let model = kw_storage::paths::model_cache_dir()
            .path
            .join("ggml-base.bin");
        let launch = kw_sidecar::process::Launch {
            executable: installation.executable().unwrap().to_owned(),
            args: vec![
                "--model".to_owned(),
                model.display().to_string(),
                "--host".to_owned(),
                "127.0.0.1".to_owned(),
                "--port".to_owned(),
                port.to_string(),
            ],
            port,
        };
        let pids = kw_sidecar::PidStore::new(dir.path());
        let server = kw_sidecar::process::start(
            spec,
            &launch,
            &pids,
            &kw_sidecar::HttpHealth::new(policy.clone(), "/health"),
            kw_sidecar::process::StartTimings::default(),
        )
        .await
        .unwrap();
        let recording_directory = dir.path().join("recordings");
        let video = dir.path().join("video with spaces.mkv");
        let result = async move {
            let db = Db::open_in_memory().await.unwrap();
            kw_storage::settings::set(
                db.pool(),
                crate::dictation::ROUTE_SETTINGS_KEY,
                &kw_transcription_core::RouteSettings {
                    use_local_whisper: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let mut runtime = MediaImportRuntime::rooted(
                policy,
                Arc::new(kw_security::MemoryCredentialStore::new()),
                Arc::new(RwLock::new(Some(port))),
                Arc::new(RwLock::new(Some("base".to_owned()))),
                Arc::new(RwLock::new(None)),
                Arc::new(crate::local_model::RefusesToRevive),
                crate::local_model::SpeechTools::new(
                    None,
                    &sidecar_root,
                    sidecar_root.join("scratch"),
                ),
                crate::local_model::ServerUsers::default(),
                db.clone(),
                sidecar_root,
            )
            .unwrap();
            runtime.recording_directory = recording_directory;
            let ffmpeg = runtime.locate_executable(MediaSidecar::Ffmpeg).unwrap();
            let args = vec!["-y", "-i"]
                .into_iter()
                .map(str::to_owned)
                .chain([original.display().to_string()])
                .chain(
                    [
                        "-f",
                        "lavfi",
                        "-i",
                        "color=size=64x64:rate=1",
                        "-shortest",
                        "-c:v",
                        "ffv1",
                        "-c:a",
                        "pcm_s16le",
                    ]
                    .into_iter()
                    .map(str::to_owned),
                )
                .chain([video.display().to_string()])
                .collect::<Vec<_>>();
            assert!(run_sidecar_process(&ffmpeg, &args).await.unwrap().success);
            let app = tauri::test::mock_builder()
                .build(tauri::test::mock_context(tauri::test::noop_assets()))
                .unwrap();
            for (path, kind) in [
                (&original, MediaImportSource::Audio),
                (&video, MediaImportSource::Video),
            ] {
                let grants = crate::commands::DialogGrants::default();
                grants.grant(path).unwrap();
                let selected = grants.authorise(path.to_str().unwrap()).unwrap();
                let result = runtime
                    .import_picked(app.handle(), selected, kind)
                    .await
                    .unwrap();
                assert!(!result.text.is_empty());
                let snapshot = runtime.jobs.snapshot().unwrap();
                assert_eq!(snapshot.stage, crate::media_job::ImportStage::Succeeded);
                assert_eq!(snapshot.result.unwrap().note_id, result.note_id);
                assert_eq!(snapshot.provider.as_deref(), Some("local"));
                let copy = runtime
                    .recording_directory
                    .join(&result.recording.storage_key);
                assert!(copy.exists());
                let request = tauri::http::Request::builder()
                    .header("Range", "bytes=0-43")
                    .body(vec![])
                    .unwrap();
                assert_eq!(
                    crate::recordings::response_for(&request, &copy).status(),
                    206
                );
                assert!(kw_notes_core::trash::trash(db.pool(), result.note_id)
                    .await
                    .unwrap());
                assert!(kw_notes_core::recordings::delete_forever(
                    db.pool(),
                    result.note_id,
                    &runtime.recording_directory,
                )
                .await
                .unwrap());
                assert!(!copy.exists());
                assert!(path.exists());
                println!(
                    "Imported {:?}: note {}, {} bytes retained; playback range and cleanup passed",
                    result.source, result.note_id, result.retained_bytes
                );
            }
            assert_eq!(std::fs::read(original).unwrap(), original_bytes);
        };
        // Stop the owned child even when the fixture assertions fail.
        let outcome = tokio::spawn(result).await;
        server.stop(&pids).await.unwrap();
        outcome.unwrap();
    }

    #[tokio::test]
    async fn imports_commit_audio_and_note_together_and_play_through_existing_protocol() {
        for timed in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let original = fixture(dir.path());
            let recordings = dir.path().join("recordings");
            let db = Db::open_in_memory().await.unwrap();
            let result = save_import(
                &db,
                transcript(timed),
                MediaImportSource::Audio,
                &original,
                &original,
                &recordings,
            )
            .await
            .unwrap();
            assert_eq!(
                result.recording.original_filename.as_deref(),
                Some("original möte.wav")
            );
            assert_eq!(
                result.retained_bytes,
                std::fs::metadata(&original).unwrap().len()
            );
            let note = kw_notes_core::notes::get(db.pool(), result.note_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(note.note_type, "import");
            assert!(note.content.is_empty(), "personal notes start empty");
            // A route nothing names is not guessed at (KNEG-368).
            assert_eq!(note.transcribed_by, None, "provider \"fixture\"");
            let segments: serde_json::Value =
                serde_json::from_str(note.transcript.as_deref().unwrap()).unwrap();
            assert_eq!(segments.as_array().unwrap().len(), 1);
            assert_eq!(result.segments.is_empty(), !timed);
            let copy = recordings.join(result.recording.storage_key);
            let request = tauri::http::Request::builder()
                .header("Range", "bytes=0-43")
                .body(vec![])
                .unwrap();
            let response = crate::recordings::response_for(&request, &copy);
            assert_eq!(response.status(), 206);
            assert_eq!(response.body().len(), 44);
            assert!(kw_notes_core::trash::trash(db.pool(), result.note_id)
                .await
                .unwrap());
            assert!(kw_notes_core::recordings::delete_forever(
                db.pool(),
                result.note_id,
                &recordings,
            )
            .await
            .unwrap());
            assert!(!copy.exists());
            assert!(original.exists());
        }
    }
    #[tokio::test]
    async fn an_import_says_where_it_was_transcribed() {
        // KNEG-368: from the route the transcript came back from.
        for (provider, expected) in [
            (
                "local",
                r#"{"provider":"local","name":"this computer","onThisComputer":true}"#,
            ),
            (
                "openai",
                r#"{"provider":"openai","name":"OpenAI","onThisComputer":false}"#,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let original = fixture(dir.path());
            let db = Db::open_in_memory().await.unwrap();
            let result = save_import(
                &db,
                kw_transcription_core::Transcript {
                    provider: provider.to_owned(),
                    ..transcript(true)
                },
                MediaImportSource::Audio,
                &original,
                &original,
                &dir.path().join("recordings"),
            )
            .await
            .unwrap();
            let note = kw_notes_core::notes::get(db.pool(), result.note_id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(note.transcribed_by.as_deref(), Some(expected), "{provider}");
        }
    }

    async fn stored(transcript: kw_transcription_core::Transcript) -> (MediaImportResult, String) {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let db = Db::open_in_memory().await.unwrap();
        let result = save_import(
            &db,
            transcript,
            MediaImportSource::Audio,
            &original,
            &original,
            &dir.path().join("recordings"),
        )
        .await
        .unwrap();
        let note = kw_notes_core::notes::get(db.pool(), result.note_id)
            .await
            .unwrap()
            .unwrap();
        (result, note.transcript.unwrap())
    }

    #[tokio::test]
    async fn an_import_keeps_its_words_in_the_note_and_out_of_the_answer() {
        // KNEG-408. The words are for the note's rows; the screen that
        // started the import is told what it always was.
        let mut worded = transcript(true);
        worded.segments.first_mut().unwrap().words = vec![
            kw_transcription_core::local::TimedWord {
                text: "hel".to_owned(),
                start: 0.1,
                end: 0.3,
            },
            kw_transcription_core::local::TimedWord {
                text: "lo".to_owned(),
                start: 0.3,
                end: 0.6,
            },
        ];
        let (result, transcript) = stored(worded).await;
        assert_eq!(
            transcript,
            r#"[{"text":"hello","timestamp":0.0,"endTimestamp":1.0,"words":[{"text":"hel","start":0.1,"end":0.3},{"text":"lo","start":0.3,"end":0.6}]}]"#
        );
        let answer = serde_json::to_string(&result).unwrap();
        assert!(!answer.contains("words"), "{answer}");
        let rows = kw_notes_core::transcript::rows(
            &kw_notes_core::transcript::parse_stored(Some(&transcript)).unwrap(),
            &kw_notes_core::NoteMeta::default(),
            &std::collections::BTreeMap::new(),
            &kw_notes_core::SpeakerLabels::default(),
        );
        assert_eq!(rows.first().unwrap().words.len(), 2);
    }

    #[tokio::test]
    async fn an_import_without_words_is_stored_as_before() {
        let (_, timed) = stored(transcript(true)).await;
        assert_eq!(
            timed,
            r#"[{"text":"hello","timestamp":0.0,"endTimestamp":1.0}]"#
        );
        let (_, untimed) = stored(transcript(false)).await;
        assert!(
            untimed.starts_with(r#"[{"text":"hello","timestamp":0.0,"endTimestamp":"#)
                && !untimed.contains("words"),
            "{untimed}"
        );
    }

    #[tokio::test]
    async fn database_failure_rolls_back_note_and_removes_copy() {
        let dir = tempfile::tempdir().unwrap();
        let original = fixture(dir.path());
        let recordings = dir.path().join("recordings");
        let db = Db::open_in_memory().await.unwrap();
        sqlx::query("CREATE TRIGGER refuse_import BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL, 'fixture failure'); END").execute(db.pool()).await.unwrap();
        assert!(save_import(
            &db,
            transcript(false),
            MediaImportSource::Video,
            &original,
            &original,
            &recordings
        )
        .await
        .is_err());
        assert_eq!(std::fs::read_dir(&recordings).unwrap().count(), 0);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notes")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
        assert!(original.exists());
    }
}
