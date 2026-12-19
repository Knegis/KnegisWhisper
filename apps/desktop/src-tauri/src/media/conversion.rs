//! Format and size policy plus the argument lists for conversion and download.

use super::*;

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
pub(super) fn validate_import_url(url: &str) -> Result<url::Url, MediaImportError> {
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

pub(super) const MAX_CONVERTED_BYTES: u64 = 512 * 1024 * 1024;

pub(super) fn conversion_limit(free_bytes: u64) -> Result<u64, MediaImportError> {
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
pub(super) fn ffmpeg_convert_args(input: &Path, output: &Path, limit: u64) -> Vec<String> {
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
pub(super) const YT_DLP_MAX_FILESIZE: &str = "500M";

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
pub(super) fn ytdlp_download_args(url: &str, output_template: &Path) -> Vec<String> {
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
pub(super) const DOWNLOAD_PREFIX: &str = "downloaded";

/// The byte length of the canonical WAV header
/// ([`kw_audio_core::wav`]'s `HEADER_LEN`, not exported, so restated as the
/// fixed constant it is).
pub(super) const WAV_HEADER_LEN: usize = 44;

/// How long a 16 kHz mono 16-bit WAV of `byte_len` bytes plays for.
pub(super) fn wav_duration_ms(byte_len: usize) -> u64 {
    let data_len = byte_len.saturating_sub(WAV_HEADER_LEN) as u64;
    let samples = data_len / 2;
    samples.saturating_mul(1000) / u64::from(kw_audio_core::wav::TARGET_SAMPLE_RATE)
}

/// The last `max` bytes of `bytes`, without indexing directly (this workspace
/// warns on it, and `-D warnings` makes that an error).
pub(super) fn tail_bytes(bytes: &[u8], max: usize) -> &[u8] {
    let start = bytes.len().saturating_sub(max);
    bytes.get(start..).unwrap_or(bytes)
}

/// Check an internally staged upload before converting it. Native picker
/// imports read from a held file handle through `PickedInput::stage_media`.
pub(super) fn check_importable_file(path: &Path) -> Result<PathBuf, MediaImportError> {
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
pub(super) fn pick_downloaded_file(dir: &Path, prefix: &str) -> Result<PathBuf, MediaImportError> {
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
