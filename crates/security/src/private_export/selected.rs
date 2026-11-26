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
        let stage_name = random_name()?;
        let stage = self.directory.create_stage(&stage_name)?;
        let result = self.publish_from(&stage, content);
        // A previous version that could not be restored must survive cleanup.
        let _ = stage.unlink(OsStr::new("payload"));
        drop(stage);
        let _ = self.directory.remove_stage(&stage_name);
        result
    }

    fn publish_from(&self, stage: &Directory, content: &[u8]) -> Result<()> {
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

    fn finish_replacement(
        &self,
        stage: &Directory,
        payload: &OsStr,
        previous: &OsStr,
    ) -> Result<()> {
        let result = (|| {
            if ExistingFile::inspect(stage, previous)? != self.existing {
                return Err(changed());
            }
            self.directory.verify_path()?;
            stage.move_new(payload, &self.directory, &self.name)
        })();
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
        let selected = SelectedDestination::capture(path.clone())?;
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
        let selected = SelectedDestination::capture(path.clone())?;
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
