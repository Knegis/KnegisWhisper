//! What downloads of models left on the disk when quitting or a crash ended
//! the application first.
//!
//! A download removes its own folder when it ends. The end of the process
//! removes nothing, and one folder can hold 20 GB. No download is continued, so
//! what is left is never used again (KNEG-743).

use std::path::Path;

use kw_security::private_directory::{
    abandoned_model_staging, plain_entry, staging_folders, staging_name, DownloadEntry,
    DOWNLOAD_MARKER,
};

/// Find what is left and remove it. Startup calls this under the lock on the
/// data folder, before anything can begin a download.
///
/// Only the search is done at once. Removing gigabytes can take a while on a
/// slow disk, and the window shouldn't wait for it.
pub(crate) fn clean_up() {
    let mut left = voice_files(&kw_storage::paths::sidecar_dir().path);
    // Why the folder can't be used is logged where it is first opened.
    if let Ok(models) = kw_storage::paths::model_cache_dir() {
        left.extend(find(&models.path));
    }
    tauri::async_runtime::spawn_blocking(move || remove(left));
}

/// Whisper and text models are downloaded into `models` itself, Parakeet,
/// Nemotron and speaker models into the two folders in it.
fn find(models: &Path) -> Vec<Leftover> {
    // Two profiles may deliberately share the root. Resolve that link once,
    // before appending any child names, and never resolve links below it.
    let Ok(models) = models.canonicalize() else {
        return Vec::new();
    };
    let mut left = Vec::new();
    for (folder, legacy) in [
        (models.clone(), LEGACY_MODELS),
        (models.join("sherpa"), LEGACY_SHERPA),
        (models.join("diarization"), LEGACY_SPEAKERS),
    ] {
        if !plain_entry(&folder).is_some_and(|kind| kind.is_dir()) {
            continue;
        }
        for stage in abandoned_model_staging(&folder) {
            left.extend(contents(&stage, Payload::Model));
        }
        for name in legacy {
            let path = folder.join(name);
            if plain_entry(&path).is_some_and(|kind| kind.is_file()) {
                left.extend(DownloadEntry::capture(&path, false).map(Leftover::File));
            }
        }
    }
    left
}

fn voice_files(root: &Path) -> Vec<Leftover> {
    use crate::voice_runtime::{lease_in, DOWNLOAD, INSTALL};
    let downloads = staging_folders(root, DOWNLOAD);
    let installs = staging_folders(root, INSTALL);
    // List first so that another installation cannot contribute a new folder
    // to the list. Older, unmarked Known voices folders stay untouched.
    if downloads.is_empty() && installs.is_empty() {
        return Vec::new();
    }
    let Ok(_lease) = lease_in(root) else {
        return Vec::new();
    };
    let mut left = Vec::new();
    for stage in downloads {
        left.extend(contents(&stage, Payload::Archive));
    }
    for stage in installs {
        left.extend(contents(&stage, Payload::Install));
    }
    left
}

enum Leftover {
    File(DownloadEntry),
    Directory(DownloadEntry, Vec<Leftover>),
}

#[derive(Clone, Copy)]
enum Payload {
    Model,
    Install,
    Archive,
    Libraries,
}

/// Do not recursively erase a directory, even with the right generated name.
/// Recognize only the layouts the downloaders write, including the temporary
/// file used by network policy. Reject the entire stage on any unknown entry.
fn contents(folder: &Path, payload: Payload) -> Option<Leftover> {
    let directory = DownloadEntry::capture(folder, true).ok()?;
    let staging = !matches!(payload, Payload::Libraries);
    let mut left = Vec::new();
    for entry in std::fs::read_dir(folder).ok()? {
        let path = entry.ok()?.path();
        let name = path.file_name()?.to_str()?;
        let kind = plain_entry(&path)?;
        if kind.is_dir()
            && matches!(payload, Payload::Install)
            && matches!(name, "fresh" | "previous")
        {
            left.push(contents(&path, Payload::Libraries)?);
            continue;
        }
        if staging && name == DOWNLOAD_MARKER && kind.is_file() {
            continue;
        }
        let known = match payload {
            Payload::Model => {
                matches!(name, "model" | "model.gguf" | "model.tar.bz2")
                    || staging_name(name, ".tmp")
            }
            Payload::Install => false,
            Payload::Archive => name == "archive" || staging_name(name, ".tmp"),
            Payload::Libraries => {
                name == "verified-archive.txt" || crate::voice_runtime::FILES.contains(&name)
            }
        };
        if !known || !kind.is_file() {
            return None;
        }
        left.push(Leftover::File(DownloadEntry::capture(&path, false).ok()?));
    }
    if staging {
        // Remove the marker last, so an interrupted cleanup is discoverable.
        let marker = folder.join(DOWNLOAD_MARKER);
        left.push(Leftover::File(DownloadEntry::capture(&marker, false).ok()?));
    }
    Some(Leftover::Directory(directory, left))
}

impl Leftover {
    // Check the whole stage before touching its contents. In particular, a
    // missing or replaced marker must stop cleanup before the first payload.
    fn verify(&self) -> std::io::Result<()> {
        match self {
            Self::File(file) => file.verify(),
            Self::Directory(folder, entries) => {
                folder.verify()?;
                entries.iter().try_for_each(Self::verify)
            }
        }
    }

    fn remove(self) -> std::io::Result<()> {
        match self {
            Self::File(file) => file.remove(),
            Self::Directory(folder, entries) => {
                // On failure leave the marker in place for the next start.
                entries.into_iter().try_for_each(Self::remove)?;
                folder.remove()
            }
        }
    }
}

fn remove(left: Vec<Leftover>) {
    for entry in left {
        if let Err(error) = entry.verify().and_then(|()| entry.remove()) {
            tracing::warn!(%error, "could not remove what an interrupted download left");
        }
    }
}

// Frozen at the names used through v0.2.0. The Sherpa archives and Pyannote
// partial were last written by v0.1.1, before file manifests. Adding a
// model to the registry must never make a new filename eligible for deletion.
const LEGACY_MODELS: &[&str] = &[
    "LFM2-2.6B-Q4_K_M.partial",
    "LFM2.5-1.2B-Instruct-Q4_K_M.partial",
    "LFM2.5-230M-Q8_0.partial",
    "LFM2.5-350M-Q8_0.partial",
    "LFM2.5-8B-A1B-Q4_K_M.partial",
    "Llama-3.2-1B-Instruct-Q4_K_M.partial",
    "Llama-3.2-3B-Instruct-Q4_K_M.partial",
    "Meta-Llama-3.1-8B-Instruct-Q4_K_M.partial",
    "Mistral-7B-Instruct-v0.3-Q4_K_M.partial",
    "Mistral-7B-Instruct-v0.3-Q5_K_M.partial",
    "Mistral-Nemo-12B-Instruct.Q4_K_M.partial",
    "Qwen2.5-7B-Instruct-Q4_K_M.partial",
    "Qwen2.5-7B-Instruct-Q5_K_M.partial",
    "Qwen3-1.7B-Q8_0.partial",
    "Qwen3-32B-Q4_K_M.partial",
    "Qwen3-4B-Q4_K_M.partial",
    "Qwen3-8B-Q4_K_M.partial",
    "Qwen3-8B-Q5_K_M.partial",
    "Qwen_Qwen3.5-2B-Q4_K_M.partial",
    "Qwen_Qwen3.5-4B-Q4_K_M.partial",
    "Qwen_Qwen3.5-9B-Q4_K_M.partial",
    "gemma-4-26B_q4_0-it.partial",
    "gemma-4-31B_q4_0-it.partial",
    "gemma-4-E2B_q4_0-it.partial",
    "gemma-4-E4B_q4_0-it.partial",
    "ggml-base.partial",
    "ggml-kb-whisper-base-q5_0.partial",
    "ggml-kb-whisper-large-q5_0.partial",
    "ggml-kb-whisper-medium-q5_0.partial",
    "ggml-kb-whisper-small-q5_0.partial",
    "ggml-kb-whisper-tiny-q5_0.partial",
    "ggml-large-v3-turbo.partial",
    "ggml-large-v3.partial",
    "ggml-medium.partial",
    "ggml-small.partial",
    "ggml-tiny.partial",
    "google_gemma-3-12b-it-Q4_K_M.partial",
    "google_gemma-3-1b-it-Q4_K_M.partial",
    "google_gemma-3-4b-it-Q4_K_M.partial",
    "google_gemma-4-26B-A4B-it-Q4_K_M.partial",
    "google_gemma-4-31B-it-Q4_K_M.partial",
    "google_gemma-4-E2B-it-Q4_K_M.partial",
    "google_gemma-4-E4B-it-Q4_K_M.partial",
    "gpt-oss-20b-MXFP4.partial",
    "mtp-gemma-4-26B-A4B-it.partial",
    "mtp-gemma-4-31B-it.partial",
    "mtp-gemma-4-E2B-it.partial",
    "mtp-gemma-4-E4B-it.partial",
    "qwen2.5-1.5b-instruct-q5_k_m.partial",
    "qwen2.5-3b-instruct-q5_k_m.partial",
];

const LEGACY_SHERPA: &[&str] = &[
    "nemotron-3.5-asr-streaming-0.6b.tar.bz2.partial",
    "nemotron-speech-streaming-en-0.6b.tar.bz2.partial",
    "parakeet-tdt-0.6b-v3.tar.bz2.partial",
    "parakeet-unified-en-0.6b.tar.bz2.partial",
];

const LEGACY_SPEAKERS: &[&str] = &[
    "3dspeaker-campplus-en.partial",
    "sherpa-onnx-pyannote-segmentation-3-0.partial",
];

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn write(file: &Path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"synthetic weights").unwrap();
    }

    /// KNEG-743: a download that was cut off left up to 20 GB for good.
    #[test]
    fn what_interrupted_downloads_left_is_removed_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        let left = [
            // The folder of a download, with the file it is writing.
            ".model-download-a1B2c3/.tmpd4E5f6",
            "sherpa/.model-download-a1B2c3/.tmpd4E5f6",
            "diarization/.model-download-a1B2c3/.tmpd4E5f6",
            // What 0.1.1 and 0.2.0 downloaded into.
            "ggml-large-v3.partial",
            "Qwen3-8B-Q4_K_M.partial",
            "sherpa/parakeet-tdt-0.6b-v3.tar.bz2.partial",
            "diarization/3dspeaker-campplus-en.partial",
        ]
        .map(|file| models.join(file));
        let kept = [
            "someone-else.partial",
            "sherpa/ggml-base.partial",
            "diarization/notes.partial",
            ".model-download-notes/keep",
            ".model-download-a1B2c4/notes.txt",
            ".model-download-backup/model",
            "ggml-base.bin",
            "Qwen3-8B-Q4_K_M.gguf",
            "Qwen3-8B-Q4_K_M.gguf.checked.json",
            "sherpa/.parakeet-tdt-0.6b-v3.model-install/payload/tokens.txt",
            "sherpa/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/tokens.txt",
            "diarization/wespeaker_en_voxceleb_resnet34_LM.onnx",
        ]
        .map(|file| models.join(file));
        for file in left.iter().chain(&kept) {
            write(file);
        }
        for folder in [
            models.clone(),
            models.join("sherpa"),
            models.join("diarization"),
        ] {
            write(&folder.join(".model-download-a1B2c3").join(DOWNLOAD_MARKER));
        }
        write(&models.join(".model-download-a1B2c4").join(DOWNLOAD_MARKER));
        let staging = models.join(".model-download-a1B2c3");
        remove(find(&models));
        assert!(left.iter().all(|file| !file.exists()));
        assert!(!staging.exists());
        assert!(kept.iter().all(|file| file.exists()));
        assert!(find(&root.path().join("none")).is_empty());
    }

    fn link(target: &Path, path: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(path)
            .arg(target)
            .output()
            .unwrap()
            .status
            .success());
    }

    #[test]
    fn only_the_models_root_may_be_shared_by_link() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        let models = root.path().join("models");
        let elsewhere = root.path().join("elsewhere");
        write(&shared.join("ggml-base.partial"));
        let outside = [
            "parakeet-tdt-0.6b-v3.tar.bz2.partial",
            "3dspeaker-campplus-en.partial",
            ".model-download-a1B2c3/model",
        ]
        .map(|name| elsewhere.join(name));
        for file in &outside {
            write(file);
        }
        write(
            &elsewhere
                .join(".model-download-a1B2c3")
                .join(DOWNLOAD_MARKER),
        );
        link(&shared, &models);
        link(&elsewhere, &shared.join("sherpa"));
        link(&elsewhere, &shared.join("diarization"));
        link(&elsewhere, &shared.join(".model-download-b1C2d3"));
        remove(find(&models));
        assert!(!shared.join("ggml-base.partial").exists());
        assert!(outside.iter().all(|file| file.exists()));
        assert!(!elsewhere.join("model-downloads.lock").exists());
    }

    #[test]
    fn replacing_a_folder_between_discovery_and_removal_cannot_redirect_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        let elsewhere = root.path().join("elsewhere");
        let sherpa = models.join("sherpa");
        let partial = "parakeet-tdt-0.6b-v3.tar.bz2.partial";
        let download = ".model-download-a1B2c3/model.tar.bz2";
        for folder in [&sherpa, &elsewhere] {
            write(&folder.join(partial));
            write(&folder.join(download));
            write(&folder.join(".model-download-a1B2c3").join(DOWNLOAD_MARKER));
        }
        let left = find(&models);
        assert!(!left.is_empty());
        std::fs::rename(&sherpa, root.path().join("moved")).unwrap();
        link(&elsewhere, &sherpa);
        remove(left);
        assert!(elsewhere.join(partial).exists());
        assert!(elsewhere.join(download).exists());
    }

    #[test]
    fn an_ordinary_replacement_directory_does_not_inherit_the_deletion() {
        for marked in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let stage = root.path().join(".model-download-a1B2c3");
            let payload = stage.join("model");
            write(&stage.join(DOWNLOAD_MARKER));
            write(&payload);
            let left = find(root.path());
            assert_eq!(left.len(), 1);
            let moved = root.path().join("moved");
            std::fs::rename(&stage, &moved).unwrap();
            write(&payload);
            if marked {
                write(&stage.join(DOWNLOAD_MARKER));
            }
            remove(left);
            assert!(payload.exists());
            assert!(moved.join("model").exists());
        }
    }

    #[test]
    fn a_stage_that_loses_its_marker_keeps_its_payload() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".model-download-a1B2c3");
        let marker = stage.join(DOWNLOAD_MARKER);
        let payload = stage.join("model");
        write(&marker);
        write(&payload);
        let left = find(root.path());
        assert_eq!(left.len(), 1);
        std::fs::remove_file(marker).unwrap();
        remove(left);
        assert!(payload.exists());
    }

    #[test]
    fn a_replaced_payload_or_legacy_partial_stays() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".model-download-a1B2c3");
        let marker = stage.join(DOWNLOAD_MARKER);
        let files = [stage.join("model"), root.path().join("ggml-base.partial")];
        write(&marker);
        for file in &files {
            write(file);
        }
        let left = find(root.path());
        assert_eq!(left.len(), 2);
        for file in &files {
            std::fs::rename(
                file,
                root.path()
                    .join(file.file_name().unwrap())
                    .with_extension("saved"),
            )
            .unwrap();
            // Same content and length, different file.
            write(file);
        }
        remove(left);
        assert!(files.iter().all(|file| file.exists()));
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_final_symlink_is_preserved_as_well_as_its_target() {
        let root = tempfile::tempdir().unwrap();
        let partial = root.path().join("ggml-base.partial");
        let target = root.path().join("other");
        write(&partial);
        write(&target);
        let left = find(root.path());
        assert_eq!(left.len(), 1);
        std::fs::remove_file(&partial).unwrap();
        link(&target, &partial);
        remove(left);
        assert_eq!(std::fs::read_link(partial).unwrap(), target);
        assert!(target.exists());
    }

    #[test]
    fn a_link_inside_staging_is_never_followed() {
        let root = tempfile::tempdir().unwrap();
        let models = root.path().join("models");
        let staging = models.join(".model-download-a1B2c3");
        let elsewhere = root.path().join("elsewhere");
        write(&elsewhere.join("notes.txt"));
        write(&staging.join("model"));
        write(&staging.join(DOWNLOAD_MARKER));
        link(&elsewhere, &staging.join("link"));
        remove(find(&models));
        assert!(elsewhere.join("notes.txt").exists());
    }

    #[test]
    fn a_running_download_is_never_reclaimed() {
        let root = tempfile::tempdir().unwrap();
        let stage = kw_security::private_directory::model_staging(root.path()).unwrap();
        let payload = stage.path().join("model");
        write(&payload);
        remove(find(root.path()));
        assert!(payload.exists());
    }

    #[test]
    fn only_known_voice_payloads_are_removed() {
        let root = tempfile::tempdir().unwrap();
        use crate::voice_runtime::{staging, DOWNLOAD, INSTALL};
        let (download, install) = {
            let _lease = crate::voice_runtime::lease_in(root.path()).unwrap();
            (
                staging(root.path(), DOWNLOAD).unwrap().keep(),
                staging(root.path(), INSTALL).unwrap().keep(),
            )
        };
        let archive = download.join("archive");
        let library = install.join("fresh/onnxruntime.dll");
        let other = root
            .path()
            .join(".known-voices-install-b1B2c3/previous/keep.txt");
        write(
            &root
                .path()
                .join(".known-voices-install-b1B2c3")
                .join(DOWNLOAD_MARKER),
        );
        for file in [&archive, &library, &other] {
            write(file);
        }
        let unrelated = [
            ".known-voices-backup/archive",
            ".known-voices-download-notes/archive",
            ".known-voices-download-backup/archive",
            ".known-voices-install-backup/previous/onnxruntime.dll",
            ".known-voices-install-wxyz12/archive",
            ".known-voices-download-wxyz12/fresh/onnxruntime.dll",
        ]
        .map(|name| root.path().join(name));
        for file in &unrelated {
            write(file);
        }
        #[cfg(windows)]
        {
            let _running = crate::voice_runtime::lease_in(root.path()).unwrap();
            assert!(voice_files(root.path()).is_empty());
        }
        remove(voice_files(root.path()));
        assert!(unrelated.iter().all(|file| file.exists()));
        assert!(!download.exists());
        assert!(!install.exists());
        assert!(other.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_busy_staging_file_is_retried_on_the_next_start() {
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".model-download-a1B2c3");
        write(&stage.join(DOWNLOAD_MARKER));
        let busy = std::fs::File::create(stage.join("model")).unwrap();
        remove(find(root.path()));
        assert!(stage.join(DOWNLOAD_MARKER).exists());
        drop(busy);
        remove(find(root.path()));
        assert!(!stage.exists());
    }

    /// 0.2.0 locks nothing, so only the open file shows that it is downloading.
    #[cfg(windows)]
    #[test]
    fn a_file_an_earlier_version_is_downloading_into_stays() {
        let models = tempfile::tempdir().unwrap();
        let partial = models.path().join("ggml-large-v3.partial");
        let download = std::fs::File::create(&partial).unwrap();
        remove(find(models.path()));
        assert!(partial.exists());
        drop(download);
        remove(find(models.path()));
        assert!(!partial.exists());
    }
}
