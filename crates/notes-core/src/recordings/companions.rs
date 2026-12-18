//! The desktop writer and permanent deletion must agree on exact sidecar names.
use std::path::Path;

pub fn sidecar_temp_prefix(path: &Path) -> std::io::Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| std::io::Error::other("Invalid meeting sidecar name"))?;
    Ok(format!(".{name}.tmp-"))
}

fn sidecar_files(path: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing meeting directory"))?;
    let prefix = sidecar_temp_prefix(path)?;
    let mut legacy = path.as_os_str().to_owned();
    legacy.push(".tmp");
    let mut files = vec![std::path::PathBuf::from(legacy)];
    let entries = match std::fs::read_dir(parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(|name| {
            name.strip_prefix(&prefix).is_some_and(|salt| {
                salt.len() == 12 && salt.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        }) {
            files.push(entry.path());
        }
    }
    files.push(path.to_path_buf());
    Ok(files)
}

pub fn remove_sidecar_files(path: &Path) -> std::io::Result<()> {
    for file in sidecar_files(path)? {
        remove_if_present(&file)?;
    }
    Ok(())
}

pub fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn remove_for(recording: &Path) -> std::io::Result<()> {
    for path in paths_for(recording)? {
        remove_if_present(&path)?;
    }
    Ok(())
}

/// Check a complete ownership set before removing any member. On Windows,
/// keep DELETE access until the purge ends, so a client that disallows
/// delete sharing cannot slip in after we check the first file.
pub(super) fn guard_delete(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Err(std::io::Error::other("Unexpected recording file type"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        if metadata.permissions().readonly() {
            return Err(std::io::Error::other("Recording is read-only"));
        }
        let file = std::fs::OpenOptions::new()
            .access_mode(DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Ok(Some(file))
    }
    #[cfg(not(windows))]
    Ok(None)
}

pub(super) fn paths_for(recording: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut paths = Vec::new();
    for extension in ["notes.md", "meeting.json", "languages.json"] {
        paths.extend(sidecar_files(&recording.with_extension(extension))?);
    }
    paths.push(recording.with_extension("unfinished"));
    paths.extend(sidecar_files(&recording.with_extension("discarding"))?);
    Ok(paths)
}
