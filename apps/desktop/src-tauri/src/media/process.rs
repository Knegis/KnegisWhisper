//! Cancellable child process supervision, diagnostics and scratch storage.

use super::*;

/// What running a one-shot sidecar process produced.
pub(super) struct ProcessOutcome {
    pub(super) success: bool,
    /// Bounded to [`STDERR_TAIL_BYTES`]. Never logged wholesale -- surfaced
    /// only in the error a caller sees when the process failed.
    pub(super) stderr_tail: String,
}

/// Run `executable` to completion and report whether it succeeded.
///
/// No health check and no long-lived handle: unlike the loopback servers
/// `kw_sidecar::process` manages, ffmpeg and yt-dlp are one-shot children that
/// exit when they are done. Standard input is closed so neither can block
/// waiting for it; standard output is discarded (yt-dlp writes titles and
/// filenames there, never logged); standard error is kept, bounded, for when
/// something needs explaining.
pub(super) async fn run_sidecar_process(
    executable: &Path,
    args: &[String],
) -> std::io::Result<ProcessOutcome> {
    run_cancellable_sidecar(executable, args, None).await
}

pub(super) async fn run_cancellable_sidecar(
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
pub(super) fn new_scratch_dir(id: &str) -> Result<PathBuf, MediaImportError> {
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
pub(super) fn describe_unavailable(
    sidecar: MediaSidecar,
    err: kw_sidecar::SidecarError,
) -> MediaImportError {
    MediaImportError::SidecarUnavailable {
        sidecar: sidecar.catalog_name(),
        reason: err.to_string(),
    }
}
