//! The desktop writer and permanent deletion must agree on exact sidecar names.
use std::path::Path;

pub fn sidecar_temp_prefix(path: &Path) -> std::io::Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| std::io::Error::other("Invalid meeting sidecar name"))?;
    Ok(format!(".{name}.tmp-"))
}

pub fn remove_sidecar_files(path: &Path) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing meeting directory"))?;
    let prefix = sidecar_temp_prefix(path)?;
    let mut legacy = path.as_os_str().to_owned();
    legacy.push(".tmp");
    remove_if_present(Path::new(&legacy))?;
    let entries = match std::fs::read_dir(parent) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(|name| {
            name.strip_prefix(&prefix).is_some_and(|salt| {
                salt.len() == 12 && salt.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        }) {
            remove_if_present(&entry.path())?;
        }
    }
    remove_if_present(path)
}

pub fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn remove_for(recording: &Path) -> std::io::Result<()> {
    for extension in ["notes.md", "meeting.json"] {
        remove_sidecar_files(&recording.with_extension(extension))?;
    }
    remove_if_present(&recording.with_extension("unfinished"))?;
    remove_sidecar_files(&recording.with_extension("discarding"))?;
    Ok(())
}
