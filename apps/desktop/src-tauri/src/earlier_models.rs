//! Models an earlier version left in a folder every account on this computer
//! can write to.
//!
//! Versions up to 0.2.0 kept the models of a Windows account whose folder name
//! has a letter such as å or é in `%ProgramData%\KnegisWhisper\cache\models`.
//! They are in a private folder now (`kw_storage::paths::model_cache_dir`).
//! What was left behind can save a download of gigabytes, but another account
//! may have changed it, so it counts for no more than a download does: a
//! private copy has to match the pinned size and digest before it is used.
//!
//! The old file stays. Another account may still use it.

use std::io::Read as _;
use std::path::Path;

use kw_security::private_directory::{model_staging, open_local_input};
use kw_sidecar::Sha256Digest;

/// How long opening a file in the shared folder may take before the model is
/// downloaded instead. A virus scanner can need a moment for a file of
/// gigabytes. Another account can make it last for ever.
const OPEN_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Put the pinned model at `destination` from the folder every account shares.
///
/// `false` when no copy there is the pinned file, and the caller downloads it.
/// `checking` is called once a file of the right length was found, because
/// copying and hashing it takes a while.
pub(crate) async fn reuse(
    destination: &Path,
    size_bytes: u64,
    sha256: &str,
    checking: &mut (dyn FnMut() + Send),
) -> bool {
    match kw_storage::paths::earlier_model_cache() {
        Some(shared) => reuse_from(&shared, destination, size_bytes, sha256, checking).await,
        None => false,
    }
}

async fn reuse_from(
    shared: &Path,
    destination: &Path,
    size_bytes: u64,
    sha256: &str,
    checking: &mut (dyn FnMut() + Send),
) -> bool {
    let (Some(name), Ok(digest)) = (destination.file_name(), Sha256Digest::parse(sha256)) else {
        return false;
    };
    // Refuses links, so this can't be led to another place, and keeps writers
    // out while it is open. Usually there is simply nothing there. Another
    // account can hold its file so that opening it never returns, so this is
    // not done on a thread other tasks wait for, and not waited for long.
    let path = shared.join(name);
    let opening = tokio::task::spawn_blocking(move || open_local_input(&path));
    let Ok(Ok(Ok(original))) = tokio::time::timeout(OPEN_LIMIT, opening).await else {
        return false;
    };
    if !original.metadata().is_ok_and(|m| m.len() == size_bytes) {
        return false;
    }
    checking();
    let destination = destination.to_owned();
    // Gigabytes to copy and hash, so not on a thread other tasks wait for.
    let copied = tokio::task::spawn_blocking(move || {
        copy_checked(original, &destination, size_bytes, &digest)
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    if let Err(reason) = &copied {
        tracing::warn!(%reason, "an earlier version's model could not be used; downloading it");
    }
    copied.is_ok()
}

/// Copy `original` beside `destination` and move it there once the copy is the
/// pinned file. The copy is what gets checked: the original can change later.
fn copy_checked(
    original: std::fs::File,
    destination: &Path,
    size_bytes: u64,
    digest: &Sha256Digest,
) -> Result<(), String> {
    let folder = destination.parent().ok_or("a model needs a folder")?;
    let staging = model_staging(folder).map_err(|e| e.to_string())?;
    let copy = staging.path().join("model");
    let mut file = std::fs::File::create_new(&copy).map_err(|e| e.to_string())?;
    std::io::copy(&mut original.take(size_bytes), &mut file).map_err(|e| e.to_string())?;
    drop(file);
    kw_sidecar::integrity::verify(&copy, size_bytes, digest).map_err(|e| e.to_string())?;
    std::fs::rename(&copy, destination).map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const PINNED: &[u8] = b"synthetic weights";
    /// As long as the pinned one.
    const SWAPPED: &[u8] = b"exchanged weights";

    /// Whether the file in `shared` was used, and how often one was checked.
    async fn install(shared: &Path, destination: &Path) -> (bool, usize) {
        let sha256 = kw_sidecar::integrity::hash_bytes(PINNED);
        let size = PINNED.len() as u64;
        let mut checks = 0;
        let mut checking = || checks += 1;
        let used = reuse_from(shared, destination, size, &sha256, &mut checking).await;
        (used, checks)
    }

    #[tokio::test]
    async fn a_model_from_the_shared_folder_is_used_only_when_it_is_the_pinned_one() {
        let shared = tempfile::tempdir().unwrap();
        let private = tempfile::tempdir().unwrap();
        let earlier = shared.path().join("ggml-base.bin");
        let destination = private.path().join("ggml-base.bin");

        // Nothing was left behind: nothing is said, and the download follows.
        assert_eq!(install(shared.path(), &destination).await, (false, 0));

        // Another account can put anything there, also at the right length.
        std::fs::write(&earlier, SWAPPED).unwrap();
        assert_eq!(install(shared.path(), &destination).await, (false, 1));
        assert!(!destination.exists(), "only the pinned file is installed");

        std::fs::write(&earlier, PINNED).unwrap();
        assert_eq!(install(shared.path(), &destination).await, (true, 1));
        assert_eq!(std::fs::read(&destination).unwrap(), PINNED);
        assert!(earlier.exists(), "another account may still use it");
    }
}
