//! Audio staged on disk for a native tool that reads a file, not stdin.
//!
//! Shared by `sherpa-onnx-offline` ([`crate::sherpa`]) and
//! `whisper-vad-speech-segments` ([`crate::speech`]): both take a path, so
//! every call writes the recording out first and must not leave it behind.

use std::path::{Path, PathBuf};

/// What [`crate::sherpa`] calls its files.
pub(crate) const SHERPA: &str = "sherpa-input";
/// What [`crate::speech`] calls its files.
pub(crate) const SPEECH: &str = "speech-input";

/// Remove the recordings a run that ended without cleaning up left in `dir`
/// (KNEG-712). Only files named as [`unique_wav_path`] names them; anything
/// else is not this module's.
///
/// Call it only while no other copy of the application uses `dir`. A file that
/// can't be removed is logged and left for the next time.
pub fn remove_abandoned(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_str().is_some_and(is_scratch_name)
            && entry.file_type().is_ok_and(|kind| kind.is_file());
        if !ours {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => tracing::info!("removed a temporary recording an earlier run left"),
            Err(error) => {
                tracing::warn!(%error, "could not remove a temporary recording an earlier run left");
            }
        }
    }
}

fn is_scratch_name(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    [SHERPA, SPEECH].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.strip_suffix(".wav"))
            .and_then(|rest| rest.split_once('-'))
            .is_some_and(|(process, nanos)| number(process) && number(nanos))
    })
}

/// A unique path for one call's input WAV, inside `dir`.
///
/// Named uniquely rather than reused so two overlapping calls (a retry racing
/// a cancellation, say) cannot clobber each other's input.
pub(crate) fn unique_wav_path(dir: &Path, prefix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.join(format!("{prefix}-{}-{nanos}.wav", std::process::id()))
}

/// Removes the staged file when dropped, which covers a call cancelled while
/// it waits for the child as well as one that finishes.
pub(crate) struct ScratchWav(pub(crate) PathBuf);

impl ScratchWav {
    /// Exclusively create the WAV and write through that handle. Its parent is
    /// the app's verified private scratch directory.
    pub(crate) async fn write(path: PathBuf, wav: &[u8]) -> Result<Self, String> {
        use tokio::io::AsyncWriteExt as _;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(target_os = "macos")]
        kw_security::private_content::verify_file_parent(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&path).await.map_err(|e| e.to_string())?;
        let scratch = Self(path);
        file.write_all(wav).await.map_err(|e| e.to_string())?;
        file.flush().await.map_err(|e| e.to_string())?;
        Ok(scratch)
    }
}

impl Drop for ScratchWav {
    fn drop(&mut self) {
        let path = self.0.clone();
        match std::fs::remove_file(&path) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {}
        }
        // A cancelled Windows child may still be releasing its file handle.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                for _ in 0..5 {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    match tokio::fs::remove_file(&path).await {
                        Ok(()) => return,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                        Err(_) => {}
                    }
                }
                tracing::warn!("could not remove scratch audio after process cleanup");
            });
        } else {
            tracing::warn!("could not remove scratch audio without an active runtime");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// KNEG-712: a recording from August was still there in December.
    #[test]
    fn recordings_an_earlier_run_left_are_removed_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let left = [SHERPA, SPEECH].map(|prefix| unique_wav_path(dir.path(), prefix));
        let kept = [
            "sherpa-stream.log",
            "speech-input-notes.wav",
            "speech-input-1-2.txt",
            "my-speech-input-1-2.wav",
            "speech-input--2.wav",
        ]
        .map(|name| dir.path().join(name));
        for path in left.iter().chain(&kept) {
            std::fs::write(path, b"synthetic audio").unwrap();
        }
        let folder = dir.path().join("speech-input-3-4.wav");
        std::fs::create_dir(&folder).unwrap();

        remove_abandoned(dir.path());
        assert!(left.iter().all(|path| !path.exists()));
        assert!(kept.iter().all(|path| path.exists()));
        assert!(folder.is_dir());
        remove_abandoned(&dir.path().join("none"));
    }

    #[tokio::test]
    async fn staged_wav_is_private_and_never_overwrites_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = unique_wav_path(dir.path(), "fixture");
        let staged = ScratchWav::write(path.clone(), b"synthetic audio")
            .await
            .unwrap();
        assert!(ScratchWav::write(path.clone(), b"replacement")
            .await
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic audio");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(ScratchWav::write(link, b"replacement").await.is_err());
        }
        drop(staged);
        assert!(!path.exists());
    }
}
