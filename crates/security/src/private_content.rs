//! Permissions for application-owned SQLite, audio, and staging paths.
use std::io;
use std::path::Path;

#[cfg(not(unix))]
pub fn ensure_directory(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)
}

#[cfg(target_os = "macos")]
pub use unix::verify_file_parent;
#[cfg(unix)]
pub use unix::{ensure_directory, prepare_sqlite, repair_owned_file, secure_open_file};

#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
    use std::io::ErrorKind;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Component, PathBuf};

    fn denied() -> io::Error {
        io::Error::new(
            ErrorKind::PermissionDenied,
            "private data path has an unsafe type, owner, or link",
        )
    }

    fn uid() -> u32 {
        // SAFETY: geteuid has no arguments or memory requirements.
        unsafe { libc::geteuid() }
    }

    fn checked_parent(path: &Path) -> io::Result<PathBuf> {
        let absolute = std::path::absolute(path)?;
        let parent = absolute.parent().ok_or_else(denied)?;
        let mut current = PathBuf::from("/");
        #[cfg(target_os = "macos")]
        crate::private_directory::verify_unix_parent(&current).map_err(io::Error::other)?;
        for part in parent.components() {
            match part {
                Component::RootDir => continue,
                Component::Normal(name) => current.push(name),
                _ => return Err(denied()),
            }
            match DirBuilder::new().mode(0o700).create(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            crate::private_directory::verify_unix_parent(&current).map_err(io::Error::other)?;
        }
        Ok(current)
    }

    /// Tighten only the explicitly named application directory. Ancestors are
    /// validated but existing homes, picker directories and temp roots keep their modes.
    pub fn ensure_directory(path: &Path) -> io::Result<()> {
        checked_parent(path)?;
        match DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let meta = dir.metadata()?;
        if meta.uid() != uid() {
            return Err(denied());
        }
        #[cfg(target_os = "macos")]
        crate::macos_acl::private(&dir, true)?;
        if meta.mode() & 0o7777 != 0o700 {
            dir.set_permissions(Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    fn regular(meta: &fs::Metadata) -> io::Result<()> {
        if meta.is_file() && meta.uid() == uid() && meta.nlink() == 1 {
            Ok(())
        } else {
            Err(denied())
        }
    }

    /// Verify the held file's type, owner and link count before narrowing
    /// access. The caller can then write through the same handle.
    pub fn secure_open_file(file: &File) -> io::Result<()> {
        let info = file.metadata()?;
        regular(&info)?;
        #[cfg(target_os = "macos")]
        crate::macos_acl::private(file, true)?;
        if info.mode() & 0o7777 != 0o600 {
            file.set_permissions(Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Called inside an already secured app directory. Directories, symlinks,
    /// shared inodes and other owners' objects are never permission targets.
    pub fn repair_owned_file(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        regular(&meta)?;
        #[cfg(not(target_os = "macos"))]
        if meta.mode() & 0o7777 == 0o600 {
            return Ok(());
        }
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                // An owner may chmod even a legacy mode-000 file that cannot
                // be opened. Use the same locked-down parent required by SQLite.
                verify_file_parent(path)?;
                return repair_mode_by_name(path);
            }
            Err(error) => return Err(error),
        };
        let held = file.metadata()?;
        if held.dev() != meta.dev() || held.ino() != meta.ino() {
            return Err(denied());
        }
        secure_open_file(&file)
    }

    // Opening and closing another descriptor for an active SQLite database or
    // shared-memory inode can drop this process's POSIX record locks. The parent
    // was verified non-replaceable and non-writable by other accounts. Inspect
    // without following links, then chmod by name without opening the SQLite inode.
    fn repair_mode_by_name(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        regular(&meta)?;
        #[cfg(target_os = "macos")]
        crate::macos_acl::repair_without_opening(path)?;
        if meta.mode() & 0o7777 != 0o600 {
            fs::set_permissions(path, Permissions::from_mode(0o600))?;
        }
        #[cfg(target_os = "macos")]
        {
            let after = fs::symlink_metadata(path)?;
            regular(&after)?;
            if (after.dev(), after.ino()) != (meta.dev(), meta.ino())
                || after.mode() & 0o7777 != 0o600
            {
                return Err(denied());
            }
        }
        Ok(())
    }

    /// Check the ownership and ACL inheritance of the directory that will
    /// receive a private file before creating its inode.
    pub fn verify_file_parent(path: &Path) -> io::Result<()> {
        let parent = checked_parent(path)?;
        let directory = fs::symlink_metadata(&parent)?;
        if directory.uid() != uid() || directory.mode() & 0o022 != 0 {
            return Err(denied());
        }
        // SQLite creates its own journals. A named inheritable read grant on
        // their parent could expose them even though SQLite requests 0600.
        #[cfg(target_os = "macos")]
        crate::macos_acl::check_file_parent(&crate::private_directory::open_acl_directory(
            &parent,
        )?)?;
        Ok(())
    }

    pub fn prepare_sqlite(path: &Path) -> io::Result<()> {
        static CREATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _creation = CREATION
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        verify_file_parent(path)?;
        // Existing SQLite inodes are never opened here. SQLite derives WAL,
        // journal and shared-memory creation permissions from the main file.
        match File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
        {
            Ok(file) => drop(file),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        repair_mode_by_name(path)?;
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut auxiliary = path.as_os_str().to_owned();
            auxiliary.push(suffix);
            match repair_mode_by_name(Path::new(&auxiliary)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                result => result?,
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs::{self, Permissions};
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    #[test]
    fn sqlite_refuses_linked_main_and_auxiliary_files_without_touching_their_targets() {
        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        let private = dir.path().join("data");
        ensure_directory(&private).unwrap();
        let file = private.join("app.db");
        let outside = dir.path().join("elsewhere");
        fs::write(&outside, b"unchanged").unwrap();
        fs::set_permissions(&outside, Permissions::from_mode(0o640)).unwrap();
        symlink(&outside, &file).unwrap();
        assert!(prepare_sqlite(&file).is_err());
        fs::remove_file(&file).unwrap();
        fs::hard_link(&outside, &file).unwrap();
        assert!(prepare_sqlite(&file).is_err());
        fs::remove_file(&file).unwrap();
        prepare_sqlite(&file).unwrap();
        let wal = private.join("app.db-wal");
        symlink(&outside, &wal).unwrap();
        assert!(prepare_sqlite(&file).is_err());
        fs::remove_file(wal).unwrap();
        assert_eq!(outside.metadata().unwrap().mode() & 0o777, 0o640);
        assert_eq!(fs::read(outside).unwrap(), b"unchanged");
    }
}
