use super::*;

#[derive(Debug)]
pub(super) struct Directory {
    pub(super) path: PathBuf,
    #[cfg(unix)]
    file: File,
    #[cfg(windows)]
    _pins: Vec<File>,
}

#[cfg(unix)]
impl Directory {
    pub(super) fn open(path: &Path) -> Result<Self> {
        use rustix::fs::{openat, Mode, OFlags};
        use std::path::Component;
        crate::private_directory::verify_publication_parent(path).map_err(Error::other)?;
        #[cfg(target_os = "macos")]
        let absolute = ["/tmp", "/var"].into_iter().find_map(|alias| {
            let rest = path.strip_prefix(alias).ok()?;
            std::fs::symlink_metadata(alias)
                .ok()?
                .is_symlink()
                .then(|| {
                    Path::new("/private")
                        .join(alias.trim_start_matches('/'))
                        .join(rest)
                })
        });
        #[cfg(target_os = "macos")]
        let resolved = absolute.as_deref().unwrap_or(path);
        #[cfg(not(target_os = "macos"))]
        let resolved = path;
        let mut file = File::open("/")?;
        for component in resolved
            .strip_prefix("/")
            .map_err(Error::other)?
            .components()
        {
            let Component::Normal(name) = component else {
                return Err(Error::other("Invalid export directory."));
            };
            file = openat(
                &file,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?
            .into();
        }
        Ok(Self {
            path: path.into(),
            file,
        })
    }

    pub(super) fn verify_path(&self) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let selected = self.file.metadata()?;
        let current = Self::open(&self.path)?.file.metadata()?;
        if (selected.dev(), selected.ino()) != (current.dev(), current.ino()) {
            return Err(changed());
        }
        Ok(())
    }

    pub(super) fn create_stage(&self, name: &OsStr) -> Result<Self> {
        use rustix::fs::{mkdirat, openat, Mode, OFlags};
        mkdirat(&self.file, name, Mode::RWXU)?;
        let file = openat(
            &self.file,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        #[cfg(target_os = "macos")]
        crate::macos_acl::private(&file, true)?;
        Ok(Self {
            path: self.path.join(name),
            file,
        })
    }

    pub(super) fn open_file(&self, name: &OsStr) -> Result<File> {
        use rustix::fs::{openat, Mode, OFlags};
        Ok(openat(
            &self.file,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into())
    }

    pub(super) fn create_file(&self, name: &OsStr) -> Result<File> {
        use rustix::fs::{openat, Mode, OFlags};
        Ok(openat(
            &self.file,
            name,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?
        .into())
    }

    pub(super) fn move_new(&self, name: &OsStr, destination: &Self, target: &OsStr) -> Result<()> {
        use rustix::fs::{renameat_with, RenameFlags};
        renameat_with(
            &self.file,
            name,
            &destination.file,
            target,
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    }

    pub(super) fn unlink(&self, name: &OsStr) -> Result<()> {
        rustix::fs::unlinkat(&self.file, name, rustix::fs::AtFlags::empty())?;
        Ok(())
    }

    pub(super) fn remove_stage(&self, name: &OsStr) -> Result<()> {
        rustix::fs::unlinkat(&self.file, name, rustix::fs::AtFlags::REMOVEDIR)?;
        Ok(())
    }
}

#[cfg(windows)]
impl Directory {
    pub(super) fn open(path: &Path) -> Result<Self> {
        use crate::private_directory::pin_windows_directory;
        use std::path::Component;
        let mut current = PathBuf::new();
        let mut pins = Vec::new();
        for component in path.components() {
            current.push(component);
            match component {
                Component::Prefix(_) => continue,
                Component::ParentDir | Component::CurDir => {
                    return Err(Error::other("Invalid export directory."))
                }
                _ => pins.push(pin_windows_directory(&current, true).map_err(Error::other)?),
            }
        }
        Ok(Self {
            path: path.into(),
            _pins: pins,
        })
    }

    pub(super) fn verify_path(&self) -> Result<()> {
        // The directory and every ancestor have an open handle denying delete sharing.
        Ok(())
    }

    pub(super) fn create_stage(&self, name: &OsStr) -> Result<Self> {
        use crate::private_directory::pin_windows_directory;
        let path = self.path.join(name);
        crate::file_acl::create_private_directory(&path).map_err(Error::other)?;
        let pin = pin_windows_directory(&path, true).map_err(Error::other)?;
        crate::file_acl::verify_private_directory_handle(&pin).map_err(Error::other)?;
        Ok(Self {
            path,
            _pins: vec![pin],
        })
    }

    pub(super) fn open_file(&self, name: &OsStr) -> Result<File> {
        crate::private_directory::open_picker_input(&self.path.join(name))
    }

    pub(super) fn create_file(&self, name: &OsStr) -> Result<File> {
        let path = self.path.join(name);
        let file = File::create_new(&path)?;
        crate::file_acl::apply(&path, crate::PathKind::File).map_err(Error::other)?;
        Ok(file)
    }

    pub(super) fn move_new(&self, name: &OsStr, destination: &Self, target: &OsStr) -> Result<()> {
        use windows::{core::HSTRING, Win32::Storage::FileSystem::MoveFileW};
        let from = HSTRING::from(self.path.join(name).as_os_str());
        let to = HSTRING::from(destination.path.join(target).as_os_str());
        // SAFETY: both pinned directories stay open and the paths are valid through the call.
        unsafe { MoveFileW(&from, &to) }.map_err(|_| Error::last_os_error())
    }

    pub(super) fn unlink(&self, name: &OsStr) -> Result<()> {
        std::fs::remove_file(self.path.join(name))
    }
    pub(super) fn remove_stage(&self, name: &OsStr) -> Result<()> {
        std::fs::remove_dir(self.path.join(name))
    }
}
