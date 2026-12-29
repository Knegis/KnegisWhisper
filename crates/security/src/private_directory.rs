//! Private scratch directories. Creation is restrictive from the first instant;
//! existing objects are verified, never chmod'ed or taken over. One exception:
//! an export may go to a place that can't limit who opens it.

#[cfg(windows)]
use std::path::Component;
use std::path::{Path, PathBuf};

/// What [`model_staging`] calls its folders, before some random characters.
const MODEL_STAGING: &str = ".model-download-";
/// Unreleased builds used the same six-character suffix without taking the
/// shared lock. Neither those folders nor lookalikes are safe to reclaim.
pub const MODEL_STAGING_MARKER: &str = ".knegiswhisper-download-v1";

/// The folder one model is downloaded into and checked in. Dropping it removes
/// the folder with everything in it.
///
/// Quitting and a crash end the process without dropping anything.
/// [`abandoned_model_staging`] finds what they left.
#[derive(Debug)]
pub struct ModelStaging {
    // Dropped in this order: the folder is gone before the lock is released.
    directory: tempfile::TempDir,
    _lock: DownloadsLock,
}

impl ModelStaging {
    pub fn path(&self) -> &Path {
        self.directory.path()
    }
}

/// The lock on `model-downloads.lock` in a folder models are downloaded into.
///
/// Every download holds it, shared with the others, for as long as its own
/// folder is there. The file is never deleted: another copy of the application
/// may have it open, and would then hold a lock nobody else can see.
#[derive(Debug)]
struct DownloadsLock(std::fs::File);

impl DownloadsLock {
    fn open(parent: &Path) -> std::io::Result<Self> {
        let path = parent.join("model-downloads.lock");
        // For reading too: over NFS a shared lock needs that, and taking the
        // lock alone needs writing.
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            // Two accounts can share the models through a link, and only the
            // one that made the file may write it. Reading is enough to lock it.
            .or_else(|error| match error.kind() {
                std::io::ErrorKind::PermissionDenied => {
                    std::fs::File::open(&path).map_err(|_| error)
                }
                _ => Err(error),
            })
            .map(Self)
            .map_err(|error| {
                std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
            })
    }
}

impl Drop for DownloadsLock {
    fn drop(&mut self) {
        // By hand, because closing the file is not always enough: a program
        // that is being started can have it open too for a moment.
        let _ = self.0.unlock();
    }
}

/// Isolate one model installation while downloading and verifying its files.
pub fn model_staging(parent: &Path) -> std::io::Result<ModelStaging> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(MODEL_STAGING);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(target_os = "macos")]
    verify_publication_parent(&std::path::absolute(parent)?).map_err(std::io::Error::other)?;
    let lock = DownloadsLock::open(parent)?;
    // A drive without locks can still install models. Leave such a stage
    // unmarked so another process cannot claim it while it is active.
    let locked = lock.0.lock_shared().is_ok();
    let directory = builder.tempdir_in(parent)?;
    #[cfg(target_os = "macos")]
    crate::macos_acl::private(&open_acl_directory(directory.path())?, true)?;
    if locked {
        std::fs::File::create_new(directory.path().join(MODEL_STAGING_MARKER))?;
    }
    Ok(ModelStaging {
        directory,
        _lock: lock,
    })
}

/// The folders a [`model_staging`] left in `parent` because its process ended.
///
/// None while a download into `parent` is running, also in another copy of the
/// application: two profiles can use the same models through a link.
#[must_use]
pub fn abandoned_model_staging(parent: &Path) -> Vec<PathBuf> {
    let mut left = staging_folders(parent, MODEL_STAGING);
    left.retain(|dir| {
        plain_entry(&dir.join(MODEL_STAGING_MARKER)).is_some_and(|kind| kind.is_file())
    });
    if left.is_empty() {
        return left;
    }
    // Tried after the listing. A download takes the lock before it makes its
    // folder, so one that began in the meantime is not in the list.
    match DownloadsLock::open(parent) {
        Ok(lock) if lock.0.try_lock().is_ok() => left,
        _ => Vec::new(),
    }
}

/// Only the six random alphanumerics used by tempfile after the exact prefix.
/// A prefix alone can also name a person's backup.
#[must_use]
pub fn staging_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|tail| tail.len() == 6 && tail.bytes().all(|c| c.is_ascii_alphanumeric()))
}

/// Check the entry itself. Windows has reparse points other than symlinks.
#[must_use]
pub fn plain_entry(path: &Path) -> Option<std::fs::FileType> {
    let meta = path.symlink_metadata().ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return None;
        }
    }
    (!meta.is_symlink()).then(|| meta.file_type())
}

/// Candidate staging directories. Callers must also check their contents.
#[must_use]
pub fn staging_folders(parent: &Path, prefix: &str) -> Vec<PathBuf> {
    if !plain_entry(parent).is_some_and(|kind| kind.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| staging_name(name, prefix))
        })
        .map(|entry| entry.path())
        .filter(|path| plain_entry(path).is_some_and(|kind| kind.is_dir()))
        .collect()
}

/// Delete a single file or empty folder. Discovery happened earlier: open
/// every parent again without following links and hold it through removal.
pub fn remove_download_entry(path: &Path, directory: bool) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing download directory"))?;
    #[cfg(unix)]
    {
        use rustix::fs::{unlinkat, AtFlags};
        let held = open_picker_at(parent)?;
        let name = path
            .file_name()
            .ok_or_else(|| std::io::Error::other("missing download name"))?;
        let flags = if directory {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        unlinkat(&held, name, flags)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let _held = pin_path(parent, false)?;
        let kind =
            plain_entry(path).ok_or_else(|| std::io::Error::other("download entry changed"))?;
        if directory && kind.is_dir() {
            return std::fs::remove_dir(path);
        }
        if directory || !kind.is_file() {
            return Err(std::io::Error::other("download entry changed"));
        }
        // 0.2.0, released only for Windows, uses no lock. Refuse an open file.
        drop(
            std::fs::OpenOptions::new()
                .write(true)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
                .open(path)?,
        );
        std::fs::remove_file(path)
    }
}

/// What a private folder is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// Temporary audio. Nothing may be moved into it.
    Audio,
    /// Models. A finished download is moved into it.
    Models,
    /// An export, on its way to where a person wants it.
    Export,
}

#[derive(Debug)]
pub struct PrivateDirectory {
    path: PathBuf,
    #[cfg(unix)]
    _directory: std::fs::File,
    // Deny rename/replacement for the lifetime of every path-based writer.
    #[cfg(windows)]
    _pins: Vec<std::fs::File>,
}

impl PrivateDirectory {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Prepare an explicit development profile, including missing parent directories.
    /// Keep every component pinned for the lifetime of the database or browser using it.
    #[cfg(windows)]
    pub fn development_profile(path: &Path) -> Result<Self, String> {
        use std::{io::ErrorKind, path::Prefix};

        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err("the development profile requires an absolute local path".into());
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            || components.next() != Some(Component::RootDir)
            || components.clone().next().is_none()
        {
            return Err("the development profile requires a directory on a local drive".into());
        }
        let mut current = PathBuf::from(prefix.as_os_str());
        current.push(Component::RootDir);
        let mut pins = vec![pin_windows_directory(&current, false).map_err(|e| e.to_string())?];
        let mut parts = components.peekable();
        while let Some(component) = parts.next() {
            let Component::Normal(name) = component else {
                return Err("invalid development profile path component".into());
            };
            let name_text = name.to_string_lossy();
            if name_text.contains(':') || name_text.ends_with([' ', '.']) {
                return Err("invalid development profile directory name".into());
            }
            current.push(name);
            let missing = match std::fs::symlink_metadata(&current) {
                Ok(_) => false,
                Err(error) if error.kind() == ErrorKind::NotFound => true,
                Err(error) => return Err(error.to_string()),
            };
            if missing {
                crate::file_acl::create_private_directory(&current)?;
            }
            // A nested WebView profile can pin the database directory a
            // second time. Every such handle must allow child renames.
            let directory = pin_windows_directory(&current, true).map_err(|e| e.to_string())?;
            if missing || parts.peek().is_none() {
                crate::file_acl::verify_private_directory_handle(&directory)?;
            }
            pins.push(directory);
        }
        Ok(Self {
            path: current,
            _pins: pins,
        })
    }

    /// Create one private child of an existing trusted directory.
    pub fn create(parent: &Path, name: &str) -> Result<Self, String> {
        Self::create_inner(parent, name, Purpose::Audio)
    }

    /// The same for models: a finished download can be moved into it.
    pub fn create_for_models(parent: &Path, name: &str) -> Result<Self, String> {
        Self::create_inner(parent, name, Purpose::Models)
    }

    /// Hold the destination ancestry against replacement while allowing an atomic file rename.
    /// On Windows the directory is private only where the chosen place can make it so.
    pub fn create_for_publication(parent: &Path, name: &str) -> Result<Self, String> {
        Self::create_inner(parent, name, Purpose::Export)
    }

    fn create_inner(parent: &Path, name: &str, purpose: Purpose) -> Result<Self, String> {
        #[cfg(not(windows))]
        let _ = purpose;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err("invalid private directory name".into());
        }
        #[cfg(unix)]
        {
            let parent = parent.canonicalize().map_err(|e| e.to_string())?;
            for ancestor in parent.ancestors() {
                verify_unix_parent(ancestor)?;
            }
            create_unix_leaf(&parent, name)
        }
        #[cfg(windows)]
        {
            if !parent.is_absolute() {
                return Err("private directory parent must be absolute".into());
            }
            let mut pins =
                pin_path(parent, purpose == Purpose::Export).map_err(|e| e.to_string())?;
            let path = parent.join(name);
            pins.push(create_windows_directory(&path, purpose)?);
            Ok(Self { path, _pins: pins })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (parent, name);
            Err("private scratch directories are unsupported on this platform".into())
        }
    }
}

/// Stable ASCII discriminator; no account names or profile paths in shared names.
pub fn scratch_name(profile: &Path) -> Result<String, String> {
    profile_directory_name("audio", profile)
}

pub fn model_cache_name(profile: &Path) -> Result<String, String> {
    profile_directory_name("models", profile)
}

fn profile_directory_name(purpose: &str, profile: &Path) -> Result<String, String> {
    use sha2::{Digest as _, Sha256};
    #[cfg(unix)]
    // SAFETY: geteuid has no arguments or memory requirements.
    let user = unsafe { libc::geteuid() }.to_string();
    #[cfg(windows)]
    let user = crate::file_acl::current_user_sid()?;
    #[cfg(not(any(unix, windows)))]
    let user = "unsupported".to_owned();
    let mut hash = Sha256::new();
    hash.update(user.as_bytes());
    hash.update([0]);
    hash.update(profile.as_os_str().as_encoded_bytes());
    Ok(format!("knegiswhisper-{purpose}-v1-{:x}", hash.finalize()))
}

#[cfg(unix)]
pub fn verify_publication_parent(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("export requires a trusted absolute destination directory".into());
    }
    for ancestor in path.ancestors() {
        verify_unix_parent(ancestor)?;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn verify_unix_parent(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    if meta.is_symlink() && meta.uid() == 0 {
        // macOS provides these root-level aliases for its private directories.
        // Verify both the literal target and its ancestors before using it.
        let name = match path.to_str() {
            Some("/var") => "var",
            Some("/tmp") => "tmp",
            _ => return Err("unexpected directory symlink".into()),
        };
        let target = std::fs::read_link(path).map_err(|e| e.to_string())?;
        let expected = Path::new("/private").join(name);
        if Path::new("/").join(target) != expected {
            return Err("unexpected system directory alias target".into());
        }
        for parent in [Path::new("/"), Path::new("/private")] {
            let info = std::fs::symlink_metadata(parent).map_err(|e| e.to_string())?;
            if !info.is_dir() || info.uid() != 0 || info.mode() & 0o022 != 0 {
                return Err("untrusted system directory alias parent".into());
            }
            verify_unix_parent(parent)?;
        }
        return verify_unix_parent(&expected);
    }
    // SAFETY: geteuid has no arguments or memory requirements.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir()
        || (meta.uid() != 0 && meta.uid() != uid)
        || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0)
    {
        return Err("scratch parent is not a trusted directory".into());
    }
    #[cfg(target_os = "macos")]
    {
        let dir = open_acl_directory(path).map_err(|e| e.to_string())?;
        let held = dir.metadata().map_err(|e| e.to_string())?;
        if (held.dev(), held.ino()) != (meta.dev(), meta.ino()) {
            return Err("directory changed during permission check".into());
        }
        crate::macos_acl::check_ancestor(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn open_acl_directory(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Ancestors such as /private/var/folders may be searchable without
    // granting directory listing. Open for metadata without listing contents.
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EVTONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

/// Limit the application's data folder to this user, the system and this
/// computer's administrators, and say what it reads back as (KNEG-709).
///
/// A profile folder normally grants nobody else, and that is not a promise:
/// other software adds its own accounts to it, and everything created inside
/// inherits them. They could then read the database and the recordings, and
/// replace the helper programs this application starts.
///
/// Windows hands the new list on to everything already inside that has no list
/// of its own, so a folder from an earlier version is covered too. A folder
/// that is already limited is only read.
///
/// The verdict is for the caller to show, not a reason to stop: on a drive
/// without access lists nothing here can succeed, and the notes are still the
/// user's. An account that may change the folder *above* can still move this
/// one aside. It can't read it, and a folder put in its place belongs to that
/// account, which reads back as an extra trustee.
#[cfg(windows)]
pub fn restrict_profile(path: &Path) -> crate::Permissions {
    use crate::file_acl::{apply, create_private_directory};
    use crate::{PathKind, Permissions};

    let created = || -> Result<(), String> {
        if path.is_dir() {
            return Ok(());
        }
        let parent = path.parent().ok_or("the data folder has no parent")?;
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        create_private_directory(path)
    };
    if let Err(reason) = created() {
        return Permissions::Unknown { reason };
    }
    let before = profile_access(path);
    if before.is_confirmed() {
        return before;
    }
    let applied = path
        .canonicalize()
        .map_err(|error| error.to_string())
        .and_then(|folder| apply(&folder, PathKind::Directory));
    if let Err(reason) = applied {
        tracing::warn!(%reason, "could not limit who may open the data folder");
        // What it grants now says more than the call that failed.
        return before;
    }
    profile_access(path)
}

/// Who may open the data folder now.
///
/// Of the folder itself. The path can be a link to another drive, and a link
/// has a list of its own that says nothing about what it leads to.
#[cfg(windows)]
pub fn profile_access(path: &Path) -> crate::Permissions {
    match path.canonicalize() {
        Ok(folder) => crate::file_acl::verify(&folder, crate::PathKind::Directory),
        Err(error) => crate::Permissions::Unknown {
            reason: error.to_string(),
        },
    }
}

#[cfg(unix)]
pub fn prepare_profile(path: &Path, migrate_existing: bool) -> std::io::Result<()> {
    use std::fs::{DirBuilder, OpenOptions, Permissions};
    use std::io::{Error, ErrorKind};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::Component;

    let denied = || {
        Error::new(
            ErrorKind::PermissionDenied,
            "unsafe application profile directory",
        )
    };
    let parent = path
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(denied)?;
    let mut current = PathBuf::from("/");
    #[cfg(target_os = "macos")]
    verify_unix_parent(&current).map_err(Error::other)?;
    for part in parent.components() {
        match part {
            Component::RootDir => continue,
            Component::Normal(name) => current.push(name),
            _ => return Err(denied()),
        }
        if let Err(error) = DirBuilder::new().mode(0o700).create(&current) {
            if error.kind() != ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        verify_unix_parent(&current).map_err(Error::other)?;
    }
    if path.file_name().is_none() {
        return Err(denied());
    }
    let _created = match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => true,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error),
    };
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    let meta = directory.metadata()?;
    // SAFETY: geteuid reads the current process identity.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err(denied());
    }
    #[cfg(target_os = "macos")]
    {
        // As for a group-writable mode above, a writable pre-existing
        // profile cannot be trusted merely by tightening it after the fact.
        if !_created && migrate_existing {
            crate::macos_acl::check_ancestor(&directory)?;
        }
        crate::macos_acl::private(&directory, _created || migrate_existing)?;
    }
    if meta.mode() & 0o777 != 0o700 {
        if !migrate_existing {
            return Err(denied());
        }
        directory.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(unix)]
fn create_unix_leaf(parent: &Path, name: &str) -> Result<PrivateDirectory, String> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
    let path = parent.join(name);
    let _created = match std::fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e.to_string()),
    };
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let meta = directory.metadata().map_err(|e| e.to_string())?;
    // SAFETY: geteuid has no arguments or memory requirements.
    let uid = unsafe { libc::geteuid() };
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err("scratch directory is not private and owned by this user".into());
    }
    #[cfg(target_os = "macos")]
    crate::macos_acl::private(&directory, _created).map_err(|e| e.to_string())?;
    Ok(PrivateDirectory {
        path,
        _directory: directory,
    })
}

/// Hold `path` and every folder above it open, so that none of them is renamed
/// or replaced while something in it is used by its path.
///
/// Files may still be renamed in them, which Windows refuses in a folder that is
/// held more strictly. These are the profile, where a checked backup gets its
/// name, and folders other programs use as well, such as the home folder.
///
/// With `chosen`, a person chose the place, and [`hold_above_chosen`] holds the
/// folders above it.
#[cfg(windows)]
pub(crate) fn pin_path(path: &Path, chosen: bool) -> std::io::Result<Vec<std::fs::File>> {
    use std::io::{Error, ErrorKind};
    let mut pins = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        match component {
            Component::Prefix(_) => continue,
            Component::ParentDir | Component::CurDir => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "a folder in its path is given as . or ..",
                ))
            }
            _ => {}
        }
        if chosen && current != path {
            pins.extend(hold_above_chosen(&current)?);
        } else {
            pins.push(pin_windows_directory(&current, true)?);
        }
    }
    Ok(pins)
}

/// Hold a folder above a place that a person chose. `None` if it is closed to
/// them: many company shares only let people pass through it to their own.
///
/// Windows doesn't rename such a folder while one in it is held, nor does Samba
/// with `strict rename` on. A link can be pointed elsewhere at any time, so a
/// closed one is refused like any other, unless it lies in a closed folder and
/// can't be seen.
#[cfg(windows)]
fn hold_above_chosen(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    match pin_windows_directory(path, true) {
        Err(error)
            if error.kind() == std::io::ErrorKind::PermissionDenied
                && !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) =>
        {
            Ok(None)
        }
        held => held.map(Some),
    }
}

/// Hold one folder open, so that it is neither renamed nor replaced. Files can
/// be renamed in it only when `renames` allows that.
#[cfg(windows)]
fn pin_windows_directory(path: &Path, renames: bool) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_GENERIC_READ.0)
        .share_mode(FILE_SHARE_READ.0 | if renames { FILE_SHARE_WRITE.0 } else { 0 })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(std::io::Error::other(
            "a folder in its path is a link, or isn't a folder",
        ));
    }
    Ok(file)
}

/// Create one directory with an access list for this account, the system and
/// administrators, and hold it open.
///
/// For an export, the person chose the place. Where that can't limit who opens
/// a file, the directory gets the access of the folder around it.
#[cfg(windows)]
pub(crate) fn create_windows_directory(
    path: &Path,
    purpose: Purpose,
) -> Result<std::fs::File, String> {
    let private = purpose != Purpose::Export || access_can_be_restricted(path);
    if private {
        crate::file_acl::create_private_directory(path)?;
    } else {
        std::fs::create_dir(path).map_err(|e| e.to_string())?;
    }
    let directory =
        pin_windows_directory(path, purpose != Purpose::Audio).map_err(|e| e.to_string())?;
    if private {
        crate::file_acl::verify_private_directory_handle(&directory)?;
    }
    Ok(directory)
}

/// Limit an exported file to this account, where the chosen place can do that.
#[cfg(windows)]
pub(crate) fn restrict_export(path: &Path) -> Result<(), String> {
    if access_can_be_restricted(path) {
        crate::file_acl::apply(path, crate::PathKind::File)
    } else {
        Ok(())
    }
}

/// Whether the place a path leads to can limit an export to this account.
///
/// FAT32 and exFAT, the usual formats of a USB stick, store no access lists. A
/// network share is kept by another computer, which may not know this account,
/// and a list that names it can shut out whoever made the file. A drive that
/// gives no answer counts as one that can, so that the result is still checked.
#[cfg(windows)]
fn access_can_be_restricted(path: &Path) -> bool {
    use std::path::Prefix;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
    use windows::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
    const DRIVE_REMOTE: u32 = 4;
    #[cfg(test)]
    if NO_ACCESS_LISTS.get() {
        return false;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return true;
    };
    let drive = match prefix.kind() {
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive,
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => return false,
        _ => return true,
    };
    let root = [u16::from(drive), 58, 92, 0];
    let name = PCWSTR(root.as_ptr());
    // SAFETY: the UTF-16 drive root has a trailing NUL and lives through the query.
    if unsafe { GetDriveTypeW(name) } == DRIVE_REMOTE {
        return false;
    }
    let mut flags = 0_u32;
    // SAFETY: as above, and flags is writable through the call. No other answer is asked for.
    let answer = unsafe { GetVolumeInformationW(name, None, None, None, Some(&mut flags), None) };
    answer.is_err() || flags & FILE_PERSISTENT_ACLS != 0
}

#[cfg(all(test, windows))]
thread_local! {
    static NO_ACCESS_LISTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run a test as if the chosen place stored no access lists. No computer that
/// runs the tests is sure to have such a drive.
#[cfg(all(test, windows))]
pub(crate) fn without_access_lists<T>(run: impl FnOnce() -> T) -> T {
    NO_ACCESS_LISTS.set(true);
    let result = run();
    NO_ACCESS_LISTS.set(false);
    result
}

/// Open a local regular file before inspecting its length or passing it to an async reader.
/// Directory handles pin Windows path components while the file is being opened.
pub fn open_local_input(path: &Path) -> std::io::Result<std::fs::File> {
    open_input(path, false)
}

/// A person chose this path using a native dialog. Preserve file sharing for
/// open databases and allow explicitly selected network shares on Windows.
pub fn open_picker_input(path: &Path) -> std::io::Result<std::fs::File> {
    open_input(path, true)
}

fn open_input(path: &Path, from_picker: bool) -> std::io::Result<std::fs::File> {
    use std::io::{Error, ErrorKind};
    let invalid = || {
        Error::new(
            ErrorKind::InvalidInput,
            "choose a regular file on a local drive",
        )
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use std::path::Prefix;
        use windows::Win32::Storage::FileSystem::{
            GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ,
        };
        let absolute = std::path::absolute(path)?;
        let mut components = absolute.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(invalid());
        };
        let mut current = match prefix.kind() {
            Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                let root = [u16::from(drive), 58, 92, 0];
                // SAFETY: root is a null-terminated drive root.
                if !from_picker
                    && !matches!(
                        // SAFETY: The UTF-16 drive root has a trailing NUL and lives through the query.
                        unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) },
                        2 | 3 | 5 | 6
                    )
                {
                    return Err(invalid());
                }
                PathBuf::from(format!(r"\\?\{}:\", char::from(drive)))
            }
            Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) if from_picker => {
                PathBuf::from(prefix.as_os_str())
            }
            _ => return Err(invalid()),
        };
        let mut pins = Vec::new();
        let mut parts = components.peekable();
        while let Some(component) = parts.next() {
            match component {
                Component::RootDir => continue,
                Component::Normal(part) if !part.to_string_lossy().contains(':') => {
                    current.push(part)
                }
                _ => return Err(invalid()),
            }
            if parts.peek().is_some() {
                let held = if from_picker {
                    hold_above_chosen(&current)
                } else {
                    pin_windows_directory(&current, true).map(Some)
                };
                pins.extend(held.map_err(Error::other)?);
            }
        }
        let sharing = if from_picker {
            FILE_SHARE_READ.0
                | windows::Win32::Storage::FileSystem::FILE_SHARE_WRITE.0
                | windows::Win32::Storage::FileSystem::FILE_SHARE_DELETE.0
        } else {
            FILE_SHARE_READ.0
        };
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(sharing)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(current)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(invalid());
        }
        file
    };
    #[cfg(unix)]
    let file = {
        if from_picker {
            open_picker_at(path)?
        } else {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(path)?
        }
    };
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

#[cfg(unix)]
fn open_picker_at(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;
    #[cfg(target_os = "macos")]
    let expanded = ["/tmp", "/var"]
        .into_iter()
        .find_map(|alias| {
            let remainder = path.strip_prefix(alias).ok()?;
            if !std::fs::symlink_metadata(alias).is_ok_and(|metadata| metadata.is_symlink()) {
                return None;
            }
            Some(
                verify_unix_parent(Path::new(alias))
                    .map_err(std::io::Error::other)
                    .map(|()| {
                        Path::new("/private")
                            .join(alias.trim_start_matches('/'))
                            .join(remainder)
                    }),
            )
        })
        .transpose()?;
    #[cfg(target_os = "macos")]
    let path = expanded.as_deref().unwrap_or(path);
    let mut current = std::fs::File::open("/")?;
    let mut components = path
        .strip_prefix("/")
        .map_err(std::io::Error::other)?
        .components()
        .peekable();
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return Err(std::io::Error::other("Invalid picker path"));
        };
        let part = std::ffi::CString::new(part.as_bytes())?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
        if components.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: the parent descriptor and nul-terminated single component live through openat.
        let fd = unsafe { libc::openat(current.as_raw_fd(), part.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a successful openat transferred a new descriptor to this scope.
        current = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    Ok(current)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn concurrent_model_downloads_have_separate_private_staging() {
        let parent = tempfile::tempdir().unwrap();
        let first = super::model_staging(parent.path()).unwrap();
        let second = super::model_staging(parent.path()).unwrap();
        assert_ne!(first.path(), second.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                first.path().metadata().unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        std::fs::write(first.path().join("model"), b"first").unwrap();
        std::fs::write(second.path().join("model"), b"second").unwrap();
        drop(second);
        assert_eq!(std::fs::read(first.path().join("model")).unwrap(), b"first");
    }

    use super::*;

    /// Ends in the middle of a download, as Quit does: nothing is dropped.
    #[test]
    fn interrupted_download_child() {
        let Some(folder) = std::env::var_os("KW_MODEL_STAGING_EXIT_TEST_FOLDER") else {
            return;
        };
        let staging = model_staging(Path::new(&folder)).unwrap();
        std::fs::write(staging.path().join("model"), b"unfinished").unwrap();
        std::process::exit(71);
    }

    /// KNEG-743: Quit drops nothing, so up to 20 GB stayed on the disk for good.
    #[test]
    fn a_download_its_process_left_is_abandoned_once_none_is_running_beside_it() {
        let parent = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "private_directory::tests::interrupted_download_child",
                "--nocapture",
            ])
            .env("KW_MODEL_STAGING_EXIT_TEST_FOLDER", parent.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71));

        let running = model_staging(parent.path()).unwrap();
        assert!(abandoned_model_staging(parent.path()).is_empty());
        let downloading = running.path().to_owned();
        drop(running);
        assert!(!downloading.exists());

        let left = abandoned_model_staging(parent.path());
        assert_eq!(left.len(), 1);
        assert!(left.iter().all(|folder| folder.join("model").is_file()));
    }

    #[test]
    fn a_lock_file_only_another_account_may_write_stops_no_download() {
        let parent = tempfile::tempdir().unwrap();
        drop(model_staging(parent.path()).unwrap());
        let file = parent.path().join("model-downloads.lock");
        let mut permissions = file.metadata().unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();

        let abandoned = parent.path().join(".model-download-a1B2c3");
        std::fs::create_dir(&abandoned).unwrap();
        std::fs::write(abandoned.join(MODEL_STAGING_MARKER), b"").unwrap();
        let running = model_staging(parent.path()).unwrap();
        assert!(abandoned_model_staging(parent.path()).is_empty());
        drop(running);
        assert_eq!(abandoned_model_staging(parent.path()).len(), 1);
    }

    #[test]
    fn a_file_or_a_link_with_such_a_name_is_not_one_of_the_folders() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join(".staged-a1B2c3");
        let installed = parent.path().join("installed");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(&installed).unwrap();
        std::fs::write(parent.path().join(".staged-f1B2c3"), b"keep").unwrap();
        let link = parent.path().join(".staged-l1B2c3");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&installed, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&installed)
            .output()
            .unwrap()
            .status
            .success());
        assert_eq!(staging_folders(parent.path(), ".staged-"), [folder]);
        assert!(staging_folders(&parent.path().join("none"), ".staged-").is_empty());
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn local_input_reads_the_selected_regular_file_handle() {
        use std::io::Read as _;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sample.wav");
        std::fs::write(&path, b"fixture").unwrap();
        let mut data = Vec::new();
        open_local_input(&path)
            .unwrap()
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"fixture");
        assert!(open_local_input(temp.path()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn picker_handle_anchors_the_selected_object_and_refuses_symbolic_components() {
        use std::io::Read as _;
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("dir");
        std::fs::create_dir(&directory).unwrap();
        let file = directory.join("picked.wav");
        std::fs::write(&file, b"chosen fixture").unwrap();
        let mut held = open_picker_input(&file).unwrap();
        std::os::unix::fs::symlink(&directory, root.path().join("alias")).unwrap();
        std::os::unix::fs::symlink(&file, directory.join("alias.wav")).unwrap();
        assert!(open_picker_input(&root.path().join("alias/picked.wav")).is_err());
        assert!(open_picker_input(&directory.join("alias.wav")).is_err());
        std::fs::rename(&file, directory.join("previous.wav")).unwrap();
        std::fs::write(&file, b"other fixture").unwrap();
        let mut content = Vec::new();
        held.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"chosen fixture");
    }

    #[cfg(windows)]
    #[test]
    fn local_input_refuses_device_and_unc_names_as_invalid_inputs() {
        for path in [
            r"\\.\pipe\kw-test-input",
            r"\\localhost\kw-fixture\file.wav",
        ] {
            let error = open_local_input(Path::new(path)).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        }
    }

    #[cfg(windows)]
    #[test]
    fn an_export_is_restricted_on_this_computers_drives_and_not_on_a_network_share() {
        let temp = tempfile::tempdir().unwrap();
        assert!(access_can_be_restricted(&temp.path().join("a.md")));
        for path in [r"\\server\share\a.md", r"\\?\UNC\server\share\a.md"] {
            assert!(!access_can_be_restricted(Path::new(path)), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_an_export_may_go_where_nothing_limits_who_opens_it() {
        let parent = tempfile::tempdir().unwrap();
        without_access_lists(|| {
            let export = PrivateDirectory::create_for_publication(parent.path(), "export").unwrap();
            let models = PrivateDirectory::create_for_models(parent.path(), "models").unwrap();
            let audio = PrivateDirectory::create(parent.path(), "audio").unwrap();
            let private = |directory: &PrivateDirectory| {
                crate::file_acl::verify(directory.path(), crate::PathKind::Directory).is_confirmed()
            };
            assert_eq!(
                [private(&export), private(&models), private(&audio)],
                [false, true, true]
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn local_input_refuses_a_fifo_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fixture");
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is a valid null-terminated path inside the private fixture.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert_eq!(
            open_local_input(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    // Test leaf creation on a real Unix filesystem even when the repository
    // lives on DrvFS. Production create() additionally verifies all ancestors.
    fn create_fixture(parent: &Path, name: &str) -> Result<PrivateDirectory, String> {
        #[cfg(unix)]
        {
            verify_unix_parent(parent)?;
            create_unix_leaf(parent, name)
        }
        #[cfg(not(unix))]
        {
            PrivateDirectory::create(parent, name)
        }
    }

    #[test]
    #[cfg(unix)]
    fn existing_profiles_are_hardened_only_when_owned_and_safe_to_migrate() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        prepare_profile(&profile, false).unwrap();
        let mode = || profile.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(), 0o700);
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_profile(&profile, false).is_err());
        assert_eq!(mode(), 0o755);
        prepare_profile(&profile, true).unwrap();
        assert_eq!(mode(), 0o700);
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(prepare_profile(&profile, true).is_err());
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&profile, &alias).unwrap();
        assert!(prepare_profile(&alias, true).is_err());
    }

    /// KNEG-709: the data folder inherited whatever its parent granted.
    #[cfg(windows)]
    #[test]
    fn a_profile_another_account_could_open_is_limited_with_everything_in_it() {
        use crate::file_acl::{read_back, verify};
        use crate::PathKind;

        const EVERYONE: &str = "S-1-1-0";
        let icacls = |path: &Path, arguments: &[&str]| {
            assert!(std::process::Command::new("icacls")
                .arg(path)
                .args(arguments)
                .output()
                .unwrap()
                .status
                .success());
        };
        let others = |path: &Path| {
            read_back(path)
                .unwrap()
                .dacl
                .unwrap()
                .iter()
                .any(|entry| entry.sid == EVERYONE)
        };
        let parent = tempfile::tempdir().unwrap();
        icacls(parent.path(), &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        let profile = parent.path().join("KnegisWhisper");
        let meetings = profile.join("meetings");
        std::fs::create_dir_all(&meetings).unwrap();
        let recording = meetings.join("a.wav");
        std::fs::write(&recording, b"synthetic audio").unwrap();
        // The database is open in this process when a later version starts.
        let database = profile.join("knegiswhisper.db");
        std::fs::write(&database, b"synthetic text").unwrap();
        let open = std::fs::File::open(&database).unwrap();
        for path in [&profile, &meetings, &recording, &database] {
            assert!(others(path), "the fixture grants everyone: {path:?}");
        }

        assert!(restrict_profile(&profile).is_confirmed());
        for path in [&profile, &meetings, &recording, &database] {
            assert!(!others(path), "still open to everyone: {path:?}");
        }
        drop(open);
        assert_eq!(std::fs::read(&recording).unwrap(), b"synthetic audio");
        // Something created later starts limited, and a second start only reads.
        let later = profile.join("later.txt");
        std::fs::write(&later, b"later").unwrap();
        assert!(!others(&later));
        assert!(restrict_profile(&profile).is_confirmed());
        assert!(
            others(parent.path()),
            "the folder above is not ours to change"
        );

        // A first start makes the folder limited from its first moment.
        let fresh = parent.path().join("new").join("KnegisWhisper");
        assert!(restrict_profile(&fresh).is_confirmed());
        assert!(verify(&fresh, PathKind::Directory).is_confirmed());
        // A folder moved to another place with a link left behind.
        let moved = parent.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        let link = parent.path().join("link");
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&moved)
            .output()
            .unwrap()
            .status
            .success());
        assert!(!profile_access(&link).is_confirmed());
        assert!(restrict_profile(&link).is_confirmed());
        assert!(verify(&moved, PathKind::Directory).is_confirmed());
        // A file in the folder's place is reported, not a crash.
        let file = parent.path().join("file");
        std::fs::write(&file, b"keep").unwrap();
        assert!(!restrict_profile(&file).is_confirmed());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    }

    #[test]
    fn private_creation_reuse_and_external_writes() {
        let parent = tempfile::tempdir().unwrap();
        let dir = create_fixture(parent.path(), "audio").unwrap();
        std::fs::write(dir.path().join("converted.wav"), b"synthetic audio").unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("converted.wav")).unwrap(),
            b"synthetic audio"
        );
        #[cfg(unix)]
        assert!(crate::file_acl::verify(dir.path(), crate::PathKind::Directory).is_confirmed());
        #[cfg(windows)]
        assert!(crate::file_acl::verify(dir.path(), crate::PathKind::Directory).is_confirmed());
        assert!(create_fixture(parent.path(), "audio").is_ok());
        assert_ne!(
            scratch_name(Path::new("profile-a")).unwrap(),
            scratch_name(Path::new("profile-b")).unwrap()
        );
        assert!(scratch_name(Path::new("Håkan")).unwrap().is_ascii());
        drop(dir);
        std::fs::remove_dir_all(parent.path().join("audio")).unwrap();
    }

    #[test]
    fn refuses_preexisting_files_and_directory_links() {
        let parent = tempfile::tempdir().unwrap();
        std::fs::write(parent.path().join("file"), b"keep").unwrap();
        assert!(create_fixture(parent.path(), "file").is_err());
        let target = parent.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = parent.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap()
            .status
            .success());
        assert!(create_fixture(parent.path(), "link").is_err());
        #[cfg(windows)]
        assert!(PrivateDirectory::create(&link, "child").is_err());
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    #[ignore = "requires KW_SCRATCH_FFMPEG pointing to an installed ffmpeg; creates synthetic silence only"]
    fn native_writer_can_create_audio_while_the_directory_is_pinned() {
        let parent = tempfile::tempdir().unwrap();
        let name = scratch_name(Path::new("non-ascii-profile-Håkan")).unwrap();
        let dir = create_fixture(parent.path(), &name).unwrap();
        let audio = dir.path().join("converted.wav");
        let result = std::process::Command::new(std::env::var_os("KW_SCRATCH_FFMPEG").unwrap())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=channel_layout=mono:sample_rate=16000",
                "-t",
                "0.1",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&audio)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(std::fs::read(&audio).unwrap().starts_with(b"RIFF"));
    }

    #[cfg(windows)]
    #[test]
    fn long_stable_scratch_names_can_be_created() {
        let parent = tempfile::tempdir().unwrap();
        let name = scratch_name(Path::new("profile-with-non-ascii-Håkan")).unwrap();
        let dir = PrivateDirectory::create(parent.path(), &name).unwrap();
        std::fs::write(dir.path().join("converted.wav"), b"fixture").unwrap();
        assert!(PrivateDirectory::create(parent.path(), &name).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn nested_webview_allows_backup_rename_but_keeps_profile_pinned() {
        let parent = tempfile::tempdir().unwrap();
        let path = parent.path().join("profile");
        let profile = PrivateDirectory::development_profile(&path).unwrap();
        let browser = PrivateDirectory::development_profile(&path.join("webview")).unwrap();
        let partial = path.join("backup.partial");
        let published = path.join("backup.sqlite");
        std::fs::write(&partial, b"fixture").unwrap();
        std::fs::rename(&partial, &published).unwrap();
        assert_eq!(std::fs::read(&published).unwrap(), b"fixture");
        assert!(std::fs::rename(browser.path(), path.join("moved")).is_err());
        assert!(std::fs::rename(profile.path(), parent.path().join("moved")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn pinned_directory_cannot_be_replaced_but_children_can_be_removed() {
        let parent = tempfile::tempdir().unwrap();
        let dir = PrivateDirectory::create(parent.path(), "audio").unwrap();
        assert!(std::fs::rename(dir.path(), parent.path().join("replacement")).is_err());
        std::fs::create_dir(dir.path().join("job")).unwrap();
        std::fs::write(dir.path().join("job/converted.wav"), b"fixture").unwrap();
        std::fs::remove_dir_all(dir.path().join("job")).unwrap();
        drop(dir);
        std::fs::rename(
            parent.path().join("audio"),
            parent.path().join("replacement"),
        )
        .unwrap();
    }

    /// Other programs use the folders above the profile, such as the home
    /// folder, and an export can go there.
    #[cfg(windows)]
    #[test]
    fn files_beside_the_profile_can_be_renamed_while_its_audio_folder_is_held() {
        let home = tempfile::tempdir().unwrap();
        let profile = home.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        let audio = PrivateDirectory::create(&profile, "audio").unwrap();
        for folder in [home.path(), profile.as_path()] {
            let draft = folder.join("settings.new");
            std::fs::write(&draft, b"fixture").unwrap();
            std::fs::rename(&draft, folder.join("settings")).unwrap();
        }
        crate::private_export::write(&home.path().join("export.md"), b"fixture", false).unwrap();

        assert!(std::fs::rename(&profile, home.path().join("moved")).is_err());
        let settings = home.path().join("settings");
        assert!(std::fs::rename(&settings, audio.path().join("settings")).is_err());
        drop(audio);
        std::fs::rename(&profile, home.path().join("moved")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_wider_directories_and_untrusted_ancestors_without_repairing() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let parent = tempfile::tempdir().unwrap();
        let wide = parent.path().join("wide");
        std::fs::create_dir(&wide).unwrap();
        std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(create_fixture(parent.path(), "wide").is_err());
        assert_eq!(std::fs::metadata(&wide).unwrap().mode() & 0o777, 0o755);
        std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(verify_unix_parent(&wide).is_err());
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires root and a real Unix filesystem; uses synthetic data and numeric UID 65534"]
    fn second_uid_cannot_read_or_replace_audio() {
        use std::os::unix::{fs::PermissionsExt as _, process::CommandExt as _};
        // SAFETY: geteuid has no arguments or memory requirements.
        assert_eq!(unsafe { libc::geteuid() }, 0);
        let parent = tempfile::tempdir().unwrap();
        std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o1777)).unwrap();
        let dir = create_fixture(parent.path(), "audio").unwrap();
        let wav = dir.path().join("converted.wav");
        std::fs::write(&wav, b"synthetic private recording").unwrap();
        std::fs::set_permissions(&wav, std::fs::Permissions::from_mode(0o644)).unwrap();
        for (command, argument) in [
            ("cat", wav.as_path()),
            ("ls", dir.path()),
            ("rm", wav.as_path()),
        ] {
            assert!(!std::process::Command::new(command)
                .arg(argument)
                .uid(65534)
                .gid(65534)
                .output()
                .unwrap()
                .status
                .success());
        }
        let foreign = parent.path().join("foreign");
        assert!(std::process::Command::new("mkdir")
            .args(["-m", "700"])
            .arg(&foreign)
            .uid(65534)
            .gid(65534)
            .status()
            .unwrap()
            .success());
        assert!(create_fixture(parent.path(), "foreign").is_err());
        let old = parent.path().join("old-public.wav");
        std::fs::write(&old, b"synthetic former behavior").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(std::process::Command::new("cat")
            .arg(&old)
            .uid(65534)
            .gid(65534)
            .output()
            .unwrap()
            .status
            .success());
    }
}
