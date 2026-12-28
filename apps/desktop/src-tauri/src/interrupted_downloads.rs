//! What downloads of models left on the disk when quitting or a crash ended
//! the application first.
//!
//! A download removes its own folder when it ends. The end of the process
//! removes nothing, and one folder can hold 20 GB. No download is continued, so
//! what is left is never used again (KNEG-743).

use std::path::{Path, PathBuf};

use kw_security::private_directory::abandoned_model_staging;

/// Find what is left and remove it. Startup calls this under the lock on the
/// data folder, before anything can begin a download.
///
/// Only the search is done at once. Removing gigabytes can take a while on a
/// slow disk, and the window shouldn't wait for it.
pub(crate) fn clean_up() {
    let mut left = crate::voice_runtime::interrupted(&kw_storage::paths::sidecar_dir().path);
    // Why the folder can't be used is logged where it is first opened.
    if let Ok(models) = kw_storage::paths::model_cache_dir() {
        left.extend(find(&models.path));
    }
    tauri::async_runtime::spawn_blocking(move || remove(left));
}

/// Whisper and text models are downloaded into `models` itself, Parakeet,
/// Nemotron and speaker models into the two folders in it.
fn find(models: &Path) -> Vec<PathBuf> {
    let folders = [
        models.to_owned(),
        models.join("sherpa"),
        models.join("diarization"),
    ];
    let mut left = Vec::new();
    for folder in &folders {
        left.extend(abandoned_model_staging(folder));
        left.extend(partial_files(folder));
    }
    left
}

/// Files versions up to 0.2.0 downloaded into, called `<model>.partial`. No
/// download continues or replaces them any more.
fn partial_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "partial"))
        .collect()
}

/// What can't be removed is logged and stays until the next start.
fn remove(left: Vec<PathBuf>) {
    for path in left {
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            remove_partial_file(&path)
        };
        match removed {
            Ok(()) => tracing::info!("removed what an interrupted download left"),
            Err(error) => {
                tracing::warn!(%error, "could not remove what an interrupted download left");
            }
        }
    }
}

/// 0.2.0 locks nothing, and it may be downloading into this very file for
/// another profile that uses the same models. On Windows, the only system it
/// was released for, asking to have the file alone then fails.
fn remove_partial_file(path: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    drop(options.open(path)?);
    std::fs::remove_file(path)
}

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
            // What 0.2.0 downloaded into.
            "ggml-large-v3.partial",
            "Qwen3-8B-Q4_K_M.partial",
            "sherpa/parakeet-tdt-0.6b-v3.tar.bz2.partial",
            "diarization/3dspeaker-campplus-en.partial",
        ]
        .map(|file| models.join(file));
        let kept = [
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
        // A link in such a folder goes, and what it leads to stays.
        let staging = models.join(".model-download-a1B2c3");
        let elsewhere = root.path().join("elsewhere");
        write(&elsewhere.join("notes.txt"));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, staging.join("link")).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(staging.join("link"))
            .arg(&elsewhere)
            .output()
            .unwrap()
            .status
            .success());

        remove(find(&models));
        assert!(left.iter().all(|file| !file.exists()));
        assert!(!staging.exists());
        assert!(kept.iter().all(|file| file.exists()));
        assert!(elsewhere.join("notes.txt").exists());
        // Before the first download there is no such folder.
        assert!(find(&root.path().join("none")).is_empty());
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
