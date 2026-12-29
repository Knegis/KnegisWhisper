//! Bind interactive overwrite consent to a directory and a regular file.
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};

mod directory;
use directory::Directory;

fn changed() -> Error {
    Error::new(
        ErrorKind::AlreadyExists,
        "The export destination changed. Choose the file again.",
    )
}

#[derive(Debug, PartialEq, Eq)]
struct ExistingFile {
    identity: same_file::Handle,
    bytes: u64,
    modified: std::time::SystemTime,
}

impl ExistingFile {
    fn inspect(directory: &Directory, name: &OsStr) -> Result<Option<Self>> {
        let file = match directory.open_file(name) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(Error::other("Choose a regular file for the export."));
        }
        Ok(Some(Self {
            identity: same_file::Handle::from_file(file)?,
            bytes: metadata.len(),
            modified: metadata.modified()?,
        }))
    }

    /// The chosen file with the number it has now.
    ///
    /// FAT32 and exFAT number a file by its place in a folder, so moving it aside
    /// changes the number. The handle opened at selection follows the file and is
    /// asked again. Size and time stay those of the selection.
    fn refreshed(&self) -> Result<Self> {
        Ok(Self {
            identity: same_file::Handle::from_file(self.identity.as_file().try_clone()?)?,
            bytes: self.bytes,
            modified: self.modified,
        })
    }
}

/// Capture immediately when the native save picker returns. Existing entries
/// require a separate confirmation, since the picker returns only a path.
#[derive(Debug)]
pub struct SelectedDestination {
    directory: Directory,
    name: OsString,
    path: PathBuf,
    existing: Option<ExistingFile>,
}

impl SelectedDestination {
    pub fn capture(path: PathBuf) -> Result<Self> {
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or_else(|| Error::other("Choose an absolute export path."))?;
        let name = path
            .file_name()
            .ok_or_else(|| Error::other("Choose an export filename."))?
            .to_owned();
        let directory = Directory::open(parent)?;
        let existing = ExistingFile::inspect(&directory, &name)?;
        Ok(Self {
            directory,
            name,
            path,
            existing,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn existing_bytes(&self) -> Option<u64> {
        self.existing.as_ref().map(|file| file.bytes)
    }

    pub fn publish(self, content: &[u8], replace_confirmed: bool) -> Result<()> {
        if self.existing.is_some() && !replace_confirmed {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "Replacing this file requires confirmation.",
            ));
        }
        self.directory.verify_path()?;
        if ExistingFile::inspect(&self.directory, &self.name)? != self.existing {
            return Err(changed());
        }
        self.publish_through(&random_name()?, content)
    }

    /// Write in a new folder beside the destination. However that ends, take the
    /// folder away again, unless it still holds a previous version.
    fn publish_through(mut self, stage_name: &OsStr, content: &[u8]) -> Result<()> {
        let result = self.directory.create_stage(stage_name).and_then(|stage| {
            let result = self.publish_from(&stage, content);
            // A previous version that could not be restored must survive cleanup.
            let _ = stage.unlink(OsStr::new("payload"));
            result
        });
        let _ = self.directory.remove_stage(stage_name);
        result
    }

    fn publish_from(&mut self, stage: &Directory, content: &[u8]) -> Result<()> {
        let payload = OsStr::new("payload");
        let previous = OsStr::new("previous");
        let mut output = stage.create_file(payload)?;
        output.write_all(content)?;
        output.sync_all()?;
        drop(output);
        self.directory.verify_path()?;
        if self.existing.is_none() {
            return stage.move_new(payload, &self.directory, &self.name);
        }

        // Move the actual directory entry aside before comparing. A competing
        // rename between a path check and publication must never lose its file.
        self.directory.move_new(&self.name, stage, previous)?;
        self.finish_replacement(stage, payload, previous)
    }

    /// Make sure that the file moved aside is the chosen one, and close it.
    ///
    /// Closing it here matters, because it is deleted next. On FAT32 and exFAT a
    /// deleted file keeps its name until the last handle to it closes. On the
    /// share that WSL offers, that handle then deletes whatever has the name it
    /// was opened with, which is the new export.
    fn check_moved(&mut self, stage: &Directory, previous: &OsStr) -> Result<()> {
        let selected = self.existing.take();
        let moved = ExistingFile::inspect(stage, previous)?;
        // FAT32 and exFAT give a moved file a new number. Ask the open handle for it.
        if moved != selected
            && moved != selected.as_ref().map(ExistingFile::refreshed).transpose()?
        {
            return Err(changed());
        }
        Ok(())
    }

    fn finish_replacement(
        &mut self,
        stage: &Directory,
        payload: &OsStr,
        previous: &OsStr,
    ) -> Result<()> {
        let result = self.check_moved(stage, previous).and_then(|()| {
            self.directory.verify_path()?;
            stage.move_new(payload, &self.directory, &self.name)
        });
        if let Err(reason) = result {
            return match stage.move_new(previous, &self.directory, &self.name) {
                Ok(()) => Err(reason),
                Err(_) => Err(Error::other(format!(
                    "{reason} The current destination was preserved. The displaced file was kept at {}.",
                    stage.path.join(previous).display()
                ))),
            };
        }
        stage.unlink(previous).map_err(|error| {
            Error::other(format!(
                "The export was saved. Its previous version remains at {}: {error}",
                stage.path.join(previous).display()
            ))
        })
    }
}

fn random_name() -> Result<OsString> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|error| Error::other(error.to_string()))?;
    Ok(format!("kw-export-{:032x}", u128::from_be_bytes(bytes)).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_export_never_replaces_a_file_that_appears_after_selection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("transcript.txt");
        let selected = SelectedDestination::capture(target.clone())?;
        assert_eq!(selected.existing_bytes(), None);
        std::fs::write(&target, b"later document")?;
        assert!(selected.publish(b"transcript", false).is_err());
        assert_eq!(std::fs::read(&target)?, b"later document");
        let other = dir.path().join("summary.md");
        SelectedDestination::capture(other.clone())?.publish(b"summary", false)?;
        assert_eq!(std::fs::read(other)?, b"summary");
        Ok(())
    }

    #[test]
    fn replacing_requires_confirmation_of_the_unchanged_file_and_keeps_linked_siblings(
    ) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("summary.md");
        let sibling = dir.path().join("saved.md");
        std::fs::write(&target, b"old document")?;
        std::fs::hard_link(&target, &sibling)?;
        let cancelled = SelectedDestination::capture(target.clone())?;
        assert_eq!(cancelled.existing_bytes(), Some(12));
        assert!(cancelled.publish(b"no", false).is_err());
        let stale = SelectedDestination::capture(target.clone())?;
        std::fs::remove_file(&target)?;
        std::fs::write(&target, b"other entity")?;
        assert!(stale.publish(b"no", true).is_err());
        let modified = SelectedDestination::capture(target.clone())?;
        std::fs::write(&target, b"changed contents")?;
        assert!(modified.publish(b"no", true).is_err());
        assert_eq!(std::fs::read(&target)?, b"changed contents");
        std::fs::remove_file(&target)?;
        std::fs::hard_link(&sibling, &target)?;
        SelectedDestination::capture(target.clone())?.publish(b"approved", true)?;
        assert_eq!(std::fs::read(target)?, b"approved");
        assert_eq!(std::fs::read(sibling)?, b"old document");
        Ok(())
    }

    #[test]
    fn changed_entry_at_publication_is_restored_without_overwriting_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("export.md");
        std::fs::write(&path, b"selected")?;
        let mut selected = SelectedDestination::capture(path.clone())?;
        let stage_name = random_name()?;
        let stage = selected.directory.create_stage(&stage_name)?;
        std::fs::rename(&path, dir.path().join("original"))?;
        std::fs::write(&path, b"late replacement")?;
        // Exercise the commit directly, after the normal preliminary check.
        assert!(selected.publish_from(&stage, b"export").is_err());
        assert_eq!(std::fs::read(&path)?, b"late replacement");
        assert_eq!(std::fs::read(dir.path().join("original"))?, b"selected");
        assert!(!stage.path.join("previous").exists());
        Ok(())
    }

    #[test]
    fn competing_creation_at_commit_preserves_both_files_and_reports_the_backup() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("export.md");
        std::fs::write(&path, b"original")?;
        let mut selected = SelectedDestination::capture(path.clone())?;
        let stage = selected.directory.create_stage(&random_name()?)?;
        let previous = OsStr::new("previous");
        let payload = OsStr::new("payload");
        stage.create_file(payload)?.write_all(b"export")?;
        selected
            .directory
            .move_new(&selected.name, &stage, previous)?;
        std::fs::write(&path, b"concurrent file")?;
        let error = selected
            .finish_replacement(&stage, payload, previous)
            .err()
            .ok_or_else(|| Error::other("The occupied name must be preserved"))?;
        assert!(error
            .to_string()
            .contains(stage.path.join(previous).display().to_string().as_str()));
        assert_eq!(std::fs::read(&path)?, b"concurrent file");
        assert_eq!(std::fs::read(stage.path.join(previous))?, b"original");
        Ok(())
    }

    #[test]
    fn replacing_the_selected_parent_cannot_redirect_an_export() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let parent = dir.path().join("chosen");
        std::fs::create_dir(&parent)?;
        let selected = SelectedDestination::capture(parent.join("private.txt"))?;
        let renamed = std::fs::rename(&parent, dir.path().join("moved"));
        #[cfg(unix)]
        {
            renamed?;
            std::fs::create_dir(&parent)?;
            assert!(selected.publish(b"private", false).is_err());
            assert!(!parent.join("private.txt").exists());
            assert!(!dir.path().join("moved/private.txt").exists());
        }
        #[cfg(windows)]
        {
            assert!(renamed.is_err());
            selected.publish(b"private", false)?;
            assert_eq!(std::fs::read(parent.join("private.txt"))?, b"private");
        }
        Ok(())
    }

    #[test]
    fn a_refused_stage_folder_is_not_left_beside_the_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let selected = SelectedDestination::capture(dir.path().join("summary.md"))?;
        // A folder that is already there is refused on every system: Unix makes
        // only a new one, and on Windows it lacks the access list asked for.
        let stage_name = random_name()?;
        std::fs::create_dir(dir.path().join(&stage_name))?;
        assert!(selected.publish_through(&stage_name, b"summary").is_err());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_file_that_gets_a_new_number_when_moved_can_still_be_replaced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("summary.md");
        let other = dir.path().join("other.md");
        std::fs::write(&path, b"previous")?;
        std::fs::write(&other, b"other document")?;
        let mut selected = SelectedDestination::capture(path.clone())?;
        let existing = selected
            .existing
            .as_mut()
            .ok_or_else(|| Error::other("The chosen file must be found"))?;
        // FAT32 and exFAT number a file by its place in a folder. Stand in for the
        // old number with another file's, and keep the handle to the chosen file.
        let mut remembered = same_file::Handle::from_path(&other)?;
        *remembered.as_file_mut() = existing.identity.as_file().try_clone()?;
        existing.identity = remembered;

        let stage = selected.directory.create_stage(&random_name()?)?;
        selected.publish_from(&stage, b"export")?;
        assert_eq!(std::fs::read(&path)?, b"export");
        assert!(selected.existing.is_none(), "the chosen file is closed");
        Ok(())
    }

    #[test]
    fn a_matching_number_is_enough_when_the_first_handle_no_longer_answers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("summary.md");
        let other = dir.path().join("other.md");
        std::fs::write(&path, b"previous")?;
        std::fs::write(&other, b"other document")?;
        let mut selected = SelectedDestination::capture(path.clone())?;
        let existing = selected
            .existing
            .as_mut()
            .ok_or_else(|| Error::other("The chosen file must be found"))?;
        // Stand in for a handle that a lost connection has ended: it can't speak for the file.
        *existing.identity.as_file_mut() = File::open(&other)?;

        let stage = selected.directory.create_stage(&random_name()?)?;
        selected.publish_from(&stage, b"export")?;
        assert_eq!(std::fs::read(&path)?, b"export");
        assert!(selected.existing.is_none(), "the chosen file is closed");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_without_access_lists_gets_the_export_and_no_leftover_folder() -> Result<()> {
        use crate::file_acl::{read_back, verify};
        let dir = tempfile::tempdir()?;
        let own = dir.path().join("own.md");
        SelectedDestination::capture(own.clone())?.publish(b"limited", false)?;
        assert!(verify(&own, crate::PathKind::File).is_confirmed());

        let stick = dir.path().join("stick.md");
        crate::private_directory::without_access_lists(|| -> Result<()> {
            SelectedDestination::capture(stick.clone())?.publish(b"first", false)?;
            SelectedDestination::capture(stick.clone())?.publish(b"second", true)
        })?;
        assert_eq!(std::fs::read(&stick)?, b"second");
        // No list was set, so the file has the access of its folder.
        let access = read_back(&stick).map_err(Error::other)?;
        assert_eq!(access.protected, Some(false));
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }

    /// A folder or a link that a test closes. It is opened again at the end, or
    /// it couldn't be deleted.
    #[cfg(windows)]
    struct Closed(PathBuf);

    #[cfg(windows)]
    impl Drop for Closed {
        fn drop(&mut self) {
            let _ = icacls(&self.0, &["/reset", "/L"]);
        }
    }

    #[cfg(windows)]
    fn icacls(path: &Path, arguments: &[&str]) -> Result<()> {
        let done = std::process::Command::new("icacls")
            .arg(path)
            .args(arguments)
            .output()?;
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        done.status
            .success()
            .then_some(())
            .ok_or(Error::other(said))
    }

    /// Nothing can hold such a link, so it could be pointed elsewhere while the
    /// export is written.
    #[cfg(windows)]
    #[test]
    fn a_link_above_is_refused_also_when_it_may_not_be_opened() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("mine"))?;
        std::fs::write(real.join("mine").join("talk.wav"), b"audio")?;
        let link = Closed(dir.path().join("link"));
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link.0, &real])
            .output()?;
        assert!(made.status.success());
        icacls(&link.0, &["/deny", "*S-1-1-0:(RD)", "/L"])?;

        let mine = link.0.join("mine");
        assert!(mine.join("talk.wav").is_file(), "it can be passed through");
        assert!(SelectedDestination::capture(mine.join("summary.md")).is_err());
        assert!(crate::private_directory::open_picker_input(&mine.join("talk.wav")).is_err());
        Ok(())
    }

    /// A company share often lets people open their own folder and not those
    /// around it. The second one here doesn't even show whether it is a link.
    #[cfg(windows)]
    #[test]
    fn folders_above_that_may_not_be_opened_stop_no_export() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("closed");
        let inner = Closed(folder.join("inner"));
        let closed = Closed(folder);
        let mine = inner.0.join("mine");
        std::fs::create_dir_all(&mine)?;
        icacls(&inner.0, &["/deny", "*S-1-1-0:(RD,RA)"])?;
        icacls(&closed.0, &["/deny", "*S-1-1-0:(RD)"])?;
        match std::fs::read_dir(&closed.0) {
            Err(error) => assert_eq!(error.kind(), ErrorKind::PermissionDenied),
            // A Git Bash that was started as administrator opens every folder, and so does all it
            // starts. The release workflow runs the tests that way. The rest is true there too.
            Ok(_) => assert!(std::env::var_os("MSYSTEM").is_some(), "still open"),
        }

        let path = mine.join("summary.md");
        SelectedDestination::capture(path.clone())?.publish(b"first", false)?;
        SelectedDestination::capture(path.clone())?.publish(b"second", true)?;
        assert_eq!(std::fs::read(&path)?, b"second");
        crate::private_export::write(&path, b"third", true)?;
        assert_eq!(std::fs::read(&path)?, b"third");
        assert_eq!(std::fs::read_dir(&mine)?.count(), 1);

        // What can't be held is kept in place by the folder inside it.
        let selected = SelectedDestination::capture(mine.join("new.md"))?;
        icacls(&closed.0, &["/reset"])?;
        icacls(&inner.0, &["/reset"])?;
        let moved = dir.path().join("moved");
        assert!(std::fs::rename(&closed.0, &moved).is_err());
        drop(selected);
        std::fs::rename(&closed.0, &moved)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires KW_EXPORT_FOLDER on a FAT32, exFAT or network drive; writes test files"]
    fn a_real_drive_without_access_lists_takes_new_and_replaced_exports() -> Result<()> {
        let folder = std::env::var_os("KW_EXPORT_FOLDER")
            .ok_or_else(|| Error::other("Set KW_EXPORT_FOLDER to a folder on the drive"))?;
        let dir = tempfile::tempdir_in(folder)?;
        let path = dir.path().join("summary.md");
        SelectedDestination::capture(path.clone())?.publish(b"first", false)?;
        SelectedDestination::capture(path.clone())?.publish(b"second", true)?;
        assert_eq!(std::fs::read(&path)?, b"second");
        crate::private_export::write(&path, b"third", true)?;
        assert_eq!(std::fs::read(&path)?, b"third");
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn selected_or_substituted_symbolic_links_cannot_receive_export_data() -> Result<()> {
        use std::os::unix::fs::symlink;
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("summary.md");
        let other = directory.path().join("other.md");
        std::fs::write(&target, b"selected")?;
        std::fs::write(&other, b"other document")?;
        let selected = SelectedDestination::capture(target.clone())?;
        std::fs::remove_file(&target)?;
        symlink(&other, &target)?;
        assert!(SelectedDestination::capture(target.clone()).is_err());
        assert!(selected.publish(b"summary", true).is_err());
        assert!(std::fs::symlink_metadata(&target)?.is_symlink());
        assert_eq!(std::fs::read(other)?, b"other document");
        Ok(())
    }
}
