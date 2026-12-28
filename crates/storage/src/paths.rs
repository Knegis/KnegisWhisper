//! Where things go on disk.
//!
//! Storage owns this because it owns the database file, and everything else that
//! needs a directory (models, sidecar binaries, temporary audio) should agree
//! with it rather than compute its own.
//!
//! One non-obvious rule is load-bearing, and it is narrower than the version
//! this file carried until 2026-08-31: **the native ASR binaries cannot open a
//! file whose path contains a non-ASCII character.** A Windows account named
//! `Håkan` is enough to trigger it, and the failure surfaces as an unexplained
//! transcription error rather than as anything that points at the path. See
//! [`is_native_readable`] and [`model_cache_dir`].
//!
//! The rule ported from upstream said "non-ASCII **or space**", and applied it
//! to the binaries' own directory as well as to the files they read. Three
//! quarters of that was never true. Measured on 2026-08-31 with
//! `cargo run -p kw-storage --example native_path_probe`, against the real
//! `whisper-server` and `sherpa-onnx-offline` on this machine:
//!
//! ```text
//! model file under a path with a space      whisper: loads   sherpa: transcribes
//! model file under a non-ASCII path         whisper: dies    sherpa: "Errors in config!"
//! audio input under a path with a space                      sherpa: transcribes
//! audio input under a non-ASCII path                         sherpa: "Failed to read"
//! the binary's own directory, with a space  whisper: loads   sherpa: transcribes
//! the binary's own directory, non-ASCII     whisper: loads   sherpa: transcribes
//! ```
//!
//! So a space is fine everywhere, and the binaries' own location is fine
//! everywhere -- `whisper-server` loads its sibling `ggml-cpu-*.dll` out of a
//! directory called `Håkan Test` without complaint, and so do `llama-server`
//! and `ffmpeg`. Only a file the ASR binaries *open by path* is affected, which
//! is the model and the audio. Both failures exit 127.

pub use kw_security::private_content::ensure_directory as ensure_private_directory;
#[cfg(unix)]
pub use kw_security::private_content::repair_owned_file;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use kw_security::private_directory::{self, PrivateDirectory};

/// The application name used for every on-disk location.
pub const APP_DIR: &str = "KnegisWhisper";

/// Per-user data directory: the database, settings, logs.
///
/// Falls back to `./` only if the platform has no home directory at all, which
/// in practice means a misconfigured container.
#[must_use]
pub fn data_dir() -> PathBuf {
    if let Some(profile) = debug_profile() {
        return profile;
    }
    ordinary_data_dir()
}

/// The production data directory, independent of any test profile.
#[must_use]
pub fn ordinary_data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR)
}

/// Tauri's Windows default user-data location for the bundled WebView.
#[cfg(all(debug_assertions, windows))]
pub fn ordinary_webview_dir(identifier: &str) -> std::io::Result<PathBuf> {
    dirs::data_local_dir()
        .map(|local| local.join(identifier))
        .ok_or_else(|| {
            std::io::Error::other("Could not resolve the ordinary WebView data directory")
        })
}

#[cfg(debug_assertions)]
static DEVELOPMENT_PROFILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Pin the validated profile for the lifetime of the development desktop.
#[cfg(debug_assertions)]
pub fn set_development_profile(profile: PathBuf) -> std::io::Result<()> {
    DEVELOPMENT_PROFILE
        .set(profile)
        .map_err(|_| std::io::Error::other("development profile already selected"))
}

/// Only true after desktop startup validates and pins an isolated profile.
/// A path from the environment alone is insufficient.
#[cfg(debug_assertions)]
#[must_use]
pub fn development_profile_pinned() -> bool {
    DEVELOPMENT_PROFILE.get().is_some()
}

/// Isolated developer smoke profile. Release builds always use the OS profile.
#[must_use]
pub fn debug_profile() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        DEVELOPMENT_PROFILE.get().cloned().or_else(|| {
            std::env::var_os("KW_AUTOMATION_PROFILE")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        })
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// The database file.
#[must_use]
pub fn database_path() -> PathBuf {
    data_dir().join("knegiswhisper.db")
}

/// Whether the native ASR binaries can open files under `path`.
///
/// **ASCII only. A space is fine** -- see the module documentation for the
/// measurement, which is also why this is no longer called
/// `is_native_binary_safe`: it is not about where the binary lives, which turns
/// out not to matter at all, but about the files it opens.
///
/// A path that is not valid UTF-8 is rejected too. On Windows that means
/// unpaired surrogates, which cannot survive being handed to a process as an
/// argument, so the answer is the same one for a different reason.
#[must_use]
pub fn is_native_readable(path: &Path) -> bool {
    path.to_str().is_some_and(str::is_ascii)
}

/// Where downloaded models live.
///
/// In the profile, or in a private folder outside it when the native programs
/// can't read the profile's path. That folder is made or checked on first use
/// and then held open. On Windows this also keeps it from being swapped while
/// the application runs.
///
/// # Errors
///
/// When the private folder can't be made, opened or trusted. The profile is no
/// substitute, because the programs can't read it.
pub fn model_cache_dir() -> std::io::Result<ModelCache> {
    static HELD: OnceLock<PrivateDirectory> = OnceLock::new();
    model_cache_for(&data_dir(), fallback_parent, &HELD)
}

/// [`model_cache_dir`] for one profile, with the folder it has opened in `held`.
fn model_cache_for(
    profile: &Path,
    parent: impl FnOnce() -> std::io::Result<PathBuf>,
    held: &OnceLock<PrivateDirectory>,
) -> std::io::Result<ModelCache> {
    if is_native_readable(profile) {
        return Ok(ModelCache {
            path: profile.join("models"),
            fell_back: false,
        });
    }
    let directory = held_or_create(held, || create_model_fallback(profile, &parent()?))?;
    Ok(ModelCache {
        path: directory.path().to_owned(),
        fell_back: true,
    })
}

/// The folder in `held`, or the one `create` makes or checks now.
///
/// Only success is kept: the next use tries again, so a folder that was busy
/// for a moment needs no restart.
fn held_or_create(
    held: &OnceLock<PrivateDirectory>,
    create: impl FnOnce() -> std::io::Result<PrivateDirectory>,
) -> std::io::Result<&PrivateDirectory> {
    if let Some(directory) = held.get() {
        return Ok(directory);
    }
    let directory = create()?;
    Ok(held.get_or_init(|| directory))
}

/// Where versions up to 0.2.0 kept the models of a profile like this one, or
/// `None` when this profile's models never left it.
///
/// Every account on the computer may write there. Copy a file to a private
/// folder and check the copy against its pinned digest before using it.
/// Windows only: elsewhere a home folder with such a name is not ordinary.
#[must_use]
pub fn earlier_model_cache() -> Option<PathBuf> {
    earlier_model_cache_for(&data_dir(), fallback_parent)
}

fn earlier_model_cache_for(
    profile: &Path,
    parent: impl FnOnce() -> std::io::Result<PathBuf>,
) -> Option<PathBuf> {
    if !cfg!(windows) || is_native_readable(profile) {
        return None;
    }
    Some(parent().ok()?.join(APP_DIR).join("cache").join("models"))
}

/// Where downloaded sidecar binaries live.
///
/// **No fallback, because the rule does not reach here.** This used to relocate
/// on the same test as [`model_cache_dir`], on the stated grounds that
/// `whisper-server` loads its sibling `ggml` libraries relative to its own
/// directory and would choke. Measured on 2026-08-31: it does not.
/// `whisper-server`, `sherpa-onnx-offline`, `llama-server` and `ffmpeg` all
/// start, load their DLLs and do their work from a directory named
/// `Håkan Test`. Four out of four, so this is a measurement rather than an
/// inference from two.
///
/// Dropping it costs a non-ASCII account nothing and saves it something: the
/// machine-wide fallback is under `%ProgramData%`, which an unprivileged
/// account may not be able to write to at all.
///
/// Still returns a [`ModelCache`] rather than a bare path, so that
/// `install_dir_fell_back` in `local_model` keeps one shape to read. `fell_back`
/// is now always false here, and that is the fact, not an omission.
#[must_use]
pub fn sidecar_dir() -> ModelCache {
    ModelCache {
        path: data_dir().join("sidecars"),
        fell_back: false,
    }
}

/// Make or check the folder for `profile`'s models under `parent`, and hold it.
fn create_model_fallback(profile: &Path, parent: &Path) -> std::io::Result<PrivateDirectory> {
    if !is_native_readable(parent) {
        return Err(std::io::Error::other(format!(
            "Local models can't be used, because the speech programs can't open a path like {}.",
            parent.display()
        )));
    }
    let name = private_directory::model_cache_name(profile).map_err(std::io::Error::other)?;
    // A finished download is moved into this folder. Windows refuses that while
    // a handle on the folder denies writing, this application's own included.
    // The access list still decides who may write, and the folder still can't
    // be renamed or replaced.
    PrivateDirectory::create_for_publication(parent, &name).map_err(|reason| {
        std::io::Error::other(format!(
            "Local models can't be used now. The app couldn't open or make its folder for them, \
             {}: {reason}. Try again. If that doesn't help, delete that folder if it's there and \
             install the models again, or ask this computer's administrator.",
            parent.join(&name).display()
        ))
    })
}

/// The outcome of [`model_cache_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCache {
    pub path: PathBuf,
    /// True if the per-user location was rejected as unreadable by the native
    /// binaries and a private ASCII fallback was selected.
    ///
    /// Always false from [`sidecar_dir`], which no longer relocates.
    pub fell_back: bool,
}

fn fallback_parent() -> std::io::Result<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStringExt;
        use windows::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
        };
        // Resolve the same machine folder as the uninstall coordinator.
        // SAFETY: The folder ID is static. Copy the returned UTF-16 string before freeing the COM allocation once.
        unsafe {
            let value = SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None)
                .map_err(std::io::Error::other)?;
            let path = std::ffi::OsString::from_wide(value.as_wide());
            CoTaskMemFree(Some(value.0.cast()));
            Ok(PathBuf::from(path))
        }
    }

    #[cfg(not(windows))]
    {
        Ok(PathBuf::from("/var/tmp"))
    }
}

/// Scratch directory for in-flight audio.
///
/// Creates or verifies a private directory, separated by user and profile.
/// An ASCII user data directory is preferred; otherwise a private child of
/// ProgramData or /var/tmp is used. The legacy shared audio directory is never
/// reused. Refuses insecure preexisting paths before returning a writable path.
///
/// The other of the two things the rule applies to, and measured rather than
/// assumed: `sherpa-onnx-offline` takes the wav as an argument and answers
/// `Failed to read '...'` when its path holds a non-ASCII character, while the
/// same file under a path with a space in it transcribes.
pub fn audio_temp_dir() -> std::io::Result<PathBuf> {
    // Keeping the guard for the process lifetime also pins Windows ancestors
    // while ffmpeg, sherpa and cancellation cleanup use ordinary paths.
    static HELD: OnceLock<PrivateDirectory> = OnceLock::new();
    let root = held_or_create(&HELD, || create_audio_root(&data_dir()))?;
    Ok(root.path().to_owned())
}

/// Make or check the folder for `profile`'s temporary audio, and hold it.
fn create_audio_root(profile: &Path) -> std::io::Result<PrivateDirectory> {
    let parent = if is_native_readable(profile) {
        profile.to_owned()
    } else {
        fallback_parent()?
    };
    if !is_native_readable(&parent) {
        return Err(std::io::Error::other(
            "the private audio scratch location must have an ASCII path",
        ));
    }
    let name = if parent == profile {
        // The containing profile already separates users and profiles.
        // Keep the native tool's file arguments short for ordinary paths.
        "audio-private-v1".to_owned()
    } else {
        private_directory::scratch_name(profile).map_err(std::io::Error::other)?
    };
    PrivateDirectory::create(&parent, &name).map_err(|reason| {
        std::io::Error::other(format!(
            "The app can't use its folder for temporary audio, {}: {reason}. Try again. If that \
             doesn't help, delete that folder or ask this computer's administrator.",
            parent.join(&name).display()
        ))
    })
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

    #[cfg(windows)]
    #[test]
    fn machine_fallback_ignores_process_environment() {
        const CHILD: &str = "KW_TEST_KNOWN_FOLDER_CHILD";
        const OVERRIDE: &str = r"C:\untrusted-fallback-fixture";
        if std::env::var_os(CHILD).is_some() {
            let actual = fallback_parent().unwrap();
            assert!(actual.is_absolute());
            assert_ne!(actual, Path::new(OVERRIDE));
            return;
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "paths::tests::machine_fallback_ignores_process_environment",
            ])
            .env(CHILD, "1")
            .env("ProgramData", OVERRIDE)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn ordinary_ascii_paths_are_readable() {
        assert!(is_native_readable(Path::new(
            "C:\\Users\\axel\\AppData\\Roaming\\KnegisWhisper"
        )));
        assert!(is_native_readable(Path::new(
            "/home/axel/.local/share/KnegisWhisper"
        )));
    }

    /// The half of the old rule that was never true.
    ///
    /// `Ann Marie` is an ordinary Windows account name, and until 2026-08-31
    /// this file sent her models to a machine-wide directory to avoid a failure
    /// that does not happen. Measured: a model under a path with a space in it
    /// loads in `whisper-server` and transcribes in `sherpa-onnx-offline`.
    #[test]
    fn a_space_is_readable() {
        assert!(is_native_readable(Path::new(
            "C:\\Users\\Ann Marie\\AppData"
        )));
        assert!(is_native_readable(Path::new("/home/ann marie/models")));
    }

    /// The half that is true, and is the whole of the rule.
    #[test]
    fn non_ascii_is_not_readable() {
        assert!(!is_native_readable(Path::new("C:\\Users\\Håkan\\AppData")));
        assert!(!is_native_readable(Path::new("/home/José/models")));
        // A space next to it changes nothing either way.
        assert!(!is_native_readable(Path::new("/home/José Maria/models")));
    }

    #[test]
    #[cfg(unix)]
    fn model_fallback_is_profile_specific_and_refuses_insecure_existing_cache() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let first = Path::new("/home/Håkan");
        let directory = create_model_fallback(first, root.path()).unwrap();
        assert_ne!(
            create_model_fallback(Path::new("/home/José"), root.path())
                .unwrap()
                .path(),
            directory.path()
        );
        assert!(is_native_readable(directory.path()));
        assert_eq!(
            directory.path().metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(create_model_fallback(first, root.path()).is_err());
    }

    /// A finished download is staged inside this folder and renamed into it. On
    /// Windows the application's own handle can refuse that, after gigabytes.
    #[test]
    fn a_finished_model_can_be_moved_into_the_fallback_which_stays_pinned() {
        let root = tempfile::tempdir().unwrap();
        let cache = create_model_fallback(Path::new("/home/Håkan"), root.path()).unwrap();
        let staging = private_directory::model_staging(cache.path()).unwrap();
        let staged = staging.path().join("model");
        std::fs::write(&staged, b"weights").unwrap();

        let installed = cache.path().join("ggml-base.bin");
        std::fs::rename(&staged, &installed).unwrap();

        assert_eq!(std::fs::read(&installed).unwrap(), b"weights");
        // The download keeps a file open in the folder, and Windows would refuse
        // the rename below for that alone.
        drop(staging);
        #[cfg(windows)]
        assert!(
            std::fs::rename(cache.path(), root.path().join("moved")).is_err(),
            "nobody may put another folder in its place while it is held"
        );
    }

    /// The application opens without local models, so every use has to be told.
    /// The profile folder would be a worse answer: the programs can't read it,
    /// and what they say then doesn't mention the path.
    #[test]
    fn a_model_folder_that_cannot_be_used_is_an_error_until_it_can() {
        let root = tempfile::tempdir().unwrap();
        let profile = Path::new("/home/Håkan");
        let name = private_directory::model_cache_name(profile).unwrap();
        let parent = || Ok(root.path().to_owned());
        let held = OnceLock::new();
        let in_the_way = root.path().join(&name);
        std::fs::write(&in_the_way, b"not a folder").unwrap();

        let error = model_cache_for(profile, parent, &held).unwrap_err();
        assert!(error.to_string().contains(&name), "{error}");

        // No restart needed once the cause is gone.
        std::fs::remove_file(&in_the_way).unwrap();
        let cache = model_cache_for(profile, parent, &held).unwrap();
        assert!(cache.fell_back);
        assert!(cache.path.ends_with(&name), "{}", cache.path.display());
        assert!(cache.path.is_dir());
    }

    /// The start doesn't need these folders, so a lock that lasted a moment
    /// must not cost imports and Parakeet the rest of the day.
    #[test]
    fn a_private_folder_that_failed_once_is_tried_again_and_then_kept() {
        let root = tempfile::tempdir().unwrap();
        let held = OnceLock::new();
        let busy = || Err(std::io::Error::other("busy"));
        assert!(held_or_create(&held, busy).is_err());

        let made = held_or_create(&held, || {
            create_model_fallback(Path::new("/home/Håkan"), root.path())
        });
        let path = made.unwrap().path().to_owned();
        assert_eq!(held_or_create(&held, busy).unwrap().path(), path);
    }

    #[test]
    fn the_earlier_model_folder_is_known_only_where_it_was_used() {
        let parent = || Ok(PathBuf::from("machine"));
        assert_eq!(
            earlier_model_cache_for(Path::new("/home/Håkan"), parent),
            cfg!(windows).then(|| Path::new("machine").join("KnegisWhisper/cache/models"))
        );
        assert_eq!(
            earlier_model_cache_for(Path::new("/home/axel"), parent),
            None
        );
    }

    #[test]
    fn model_cache_reports_whether_it_fell_back() {
        let cache = model_cache_dir().unwrap();
        // Whatever this machine's home directory looks like, the two must agree.
        assert_eq!(
            cache.fell_back,
            !is_native_readable(&data_dir().join("models"))
        );
        assert!(cache.path.is_absolute() || cache.path.starts_with("."));
    }

    /// Sidecars stay under the per-user directory whatever it is called.
    ///
    /// The measurement this rests on is in the module documentation: all four
    /// sidecar binaries run from a directory named `Håkan Test`.
    #[test]
    fn sidecars_never_relocate() {
        let dir = sidecar_dir();
        assert!(!dir.fell_back);
        assert_eq!(dir.path, data_dir().join("sidecars"));
    }

    #[test]
    fn database_lives_under_the_data_dir() {
        assert!(database_path().starts_with(data_dir()));
        assert_eq!(
            database_path().file_name().and_then(|s| s.to_str()),
            Some("knegiswhisper.db")
        );
    }
}
