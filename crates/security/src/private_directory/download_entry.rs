//! Bind background cleanup to the objects found at startup.

use std::{
    fs::File,
    io::{Error, Result},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// An individual file or directory queued for background cleanup. A directory
/// can lose children during removal, so compare size and time only for files.
#[derive(Debug, PartialEq, Eq)]
pub struct DownloadEntry {
    path: PathBuf,
    file: Option<(u64, SystemTime)>,
    // Keeping the inode open prevents reuse while the cleanup is pending.
    #[cfg(unix)]
    identity: same_file::Handle,
    // A held child can prevent renaming a folder on Windows. Remember the
    // volume and full file ID instead. Skip filesystems without this support.
    #[cfg(windows)]
    identity: windows::Win32::Storage::FileSystem::FILE_ID_INFO,
}

fn changed() -> Error {
    Error::other("download entry changed")
}

impl DownloadEntry {
    /// Capture without following links, including links in ancestor folders.
    pub fn capture(path: &Path, directory: bool) -> Result<Self> {
        #[cfg(unix)]
        let file = super::open_picker_at(path)?;
        #[cfg(windows)]
        let file = {
            let _pins = super::pin_path(path.parent().ok_or_else(changed)?, false)?;
            open_windows(path, false)?
        };
        Self::inspect(path, directory, file)
    }

    fn inspect(path: &Path, directory: bool, file: File) -> Result<Self> {
        let metadata = file.metadata()?;
        if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
            return Err(changed());
        }
        Ok(Self {
            path: path.into(),
            file: if directory {
                None
            } else {
                Some((metadata.len(), metadata.modified()?))
            },
            #[cfg(unix)]
            identity: same_file::Handle::from_file(file)?,
            #[cfg(windows)]
            identity: windows_identity(&file)?,
        })
    }

    /// Confirm that this path still refers to the same entry as at discovery.
    pub fn verify(&self) -> Result<()> {
        self.compare(&Self::capture(&self.path, self.file.is_none())?)
    }

    fn compare(&self, current: &Self) -> Result<()> {
        if self != current {
            return Err(changed());
        }
        Ok(())
    }

    /// Reopen relative to a held parent, with no symlink traversal even at the
    /// leaf. POSIX unlinkat takes a name, so verify it immediately beforehand.
    #[cfg(unix)]
    pub fn remove(self) -> Result<()> {
        use rustix::fs::{openat, unlinkat, AtFlags, Mode, OFlags};
        let parent = super::open_picker_at(self.path.parent().ok_or_else(changed)?)?;
        let name = self.path.file_name().ok_or_else(changed)?;
        let file = openat(
            &parent,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?;
        let directory = self.file.is_none();
        let flags = if directory {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        self.compare(&Self::inspect(&self.path, directory, file.into())?)?;
        unlinkat(&parent, name, flags)?;
        Ok(())
    }

    /// Pin the ancestors and delete through the same exclusive handle checked
    /// here. Closing it and removing by name would reopen the replacement race.
    #[cfg(windows)]
    pub fn remove(self) -> Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
            },
        };
        let _pins = super::pin_path(self.path.parent().ok_or_else(changed)?, false)?;
        let file = open_windows(&self.path, true)?;
        self.compare(&Self::inspect(
            &self.path,
            self.file.is_none(),
            file.try_clone()?,
        )?)?;
        let disposition = FILE_DISPOSITION_INFO {
            DeleteFile: true.into(),
        };
        // SAFETY: file owns the live handle and FileDispositionInfo receives
        // the initialized disposition structure with its exact byte length.
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                std::ptr::from_ref(&disposition).cast(),
                std::mem::size_of_val(&disposition) as u32,
            )
        }
        .map_err(Error::other)
    }
}

#[cfg(windows)]
fn open_windows(path: &Path, deleting: bool) -> Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    let mut options = File::options();
    if deleting {
        // 0.2.0 takes no lock. A data access right enforces the share check
        // even on NTFS, so an open legacy download stays untouched.
        options
            .access_mode(FILE_GENERIC_READ.0 | DELETE.0)
            .share_mode(0);
    } else {
        options
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
    }
    let file = options
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(changed());
    }
    Ok(file)
}

#[cfg(windows)]
fn windows_identity(file: &File) -> Result<windows::Win32::Storage::FileSystem::FILE_ID_INFO> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO},
    };
    let mut info = FILE_ID_INFO::default();
    // SAFETY: file supplies a live handle. FileIdInfo writes into the matching
    // FILE_ID_INFO buffer, which is writable for exactly the size passed.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(Error::other)?;
    Ok(info)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn removal_refuses_a_swap_even_after_the_stage_was_verified() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("model");
        let replacement = root.path().join("replacement");
        fs::write(&path, b"first").unwrap();
        fs::write(&replacement, b"other").unwrap();
        // Make identity the only difference visible to the check.
        let modified = path.metadata().unwrap().modified().unwrap();
        File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert_eq!(
            replacement.metadata().unwrap().modified().unwrap(),
            modified
        );
        let entry = DownloadEntry::capture(&path, false).unwrap();
        entry.verify().unwrap();
        fs::rename(&path, root.path().join("moved")).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(entry.remove().is_err());
        assert_eq!(fs::read(path).unwrap(), b"other");
    }

    #[test]
    fn an_entry_changed_in_place_is_no_longer_abandoned() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("model");
        fs::write(&path, b"part").unwrap();
        let entry = DownloadEntry::capture(&path, false).unwrap();
        fs::write(&path, b"complete").unwrap();
        assert!(entry.verify().is_err());
        assert!(entry.remove().is_err());
        assert_eq!(fs::read(path).unwrap(), b"complete");
    }
}
