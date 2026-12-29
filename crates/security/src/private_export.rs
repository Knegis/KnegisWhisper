//! Atomic publication of private exports into a user-selected directory.

mod selected;
pub use selected::SelectedDestination;

pub fn write(destination: &std::path::Path, content: &[u8], replace: bool) -> std::io::Result<()> {
    use std::io::{Error, Write};
    let destination = std::path::absolute(destination)?;
    let parent = destination
        .parent()
        .filter(|_| destination.file_name().is_some())
        .ok_or_else(|| Error::other("export requires a file name"))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".kw-export-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
        crate::private_directory::verify_publication_parent(parent).map_err(Error::other)?;
    }
    let staging = builder.tempdir_in(parent)?;
    let private = crate::private_directory::PrivateDirectory::create_for_publication(
        staging.path(),
        "payload",
    )
    .map_err(Error::other)?;
    let mut file = tempfile::NamedTempFile::new_in(private.path())?;
    #[cfg(windows)]
    crate::private_directory::restrict_export(file.path()).map_err(Error::other)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(&destination)?;
    } else {
        file.persist_noclobber(&destination)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::write;

    #[test]
    fn export_preserves_a_linked_sibling_and_requires_explicit_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("export.txt");
        let sibling = dir.path().join("other.txt");
        write(&target, b"previous", false).unwrap();
        std::fs::hard_link(&target, &sibling).unwrap();
        assert!(write(&target, b"refused", false).is_err());
        write(&target, b"new", true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read(&sibling).unwrap(), b"previous");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                target.metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_without_access_lists_gets_the_export() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("export.txt");
        crate::private_directory::without_access_lists(|| {
            write(&target, b"first", false).unwrap();
            write(&target, b"second", true).unwrap();
        });
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        let access = crate::file_acl::read_back(&target).unwrap();
        assert_eq!(access.protected, Some(false));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
