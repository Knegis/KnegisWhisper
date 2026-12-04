//! Upgrade only files in application-managed recording and import namespaces.
use kw_storage::paths::{ensure_private_directory, repair_owned_file};
use std::fs;
use std::io;
use std::path::Path;
use uuid::Uuid;

fn uuid_stem(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(stem, _)| Uuid::parse_str(stem).is_ok())
}

fn recording_file(name: &str) -> bool {
    [
        ".wav",
        ".notes.md",
        ".notes.md.tmp",
        ".meeting.json",
        ".meeting.json.tmp",
        ".unfinished",
        ".discarding",
    ]
    .iter()
    .any(|extension| name.ends_with(extension))
        || (name.starts_with('.')
            && name.rsplit_once(".tmp-").is_some_and(|(stem, salt)| {
                (stem.ends_with(".notes.md") || stem.ends_with(".meeting.json"))
                    && salt.len() == 12
                    && salt.bytes().all(|byte| byte.is_ascii_alphanumeric())
            }))
}

fn repair_files(directory: &Path, recognized: impl Fn(&str) -> bool) -> io::Result<()> {
    ensure_private_directory(directory)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(&recognized) {
            match repair_owned_file(&entry.path()) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!("Could not secure {}: {error}", entry.path().display()),
                    ))
                }
                Ok(()) => {}
            }
        }
    }
    Ok(())
}

fn operation_directories(root: &Path, recognized: impl Fn(&str) -> bool) -> io::Result<()> {
    ensure_private_directory(root)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
        {
            repair_files(&entry.path(), &recognized)?;
        }
    }
    Ok(())
}

/// The caller has already established the profile's owner-only directory.
/// No user-selected import file, exported package or unrelated profile file is touched.
pub fn prepare(profile: &Path) -> io::Result<()> {
    let recordings = profile.join("meetings");
    repair_files(&recordings, recording_file)?;
    operation_directories(&recordings.join(".sharing"), |name| {
        name == "manifest.json"
            || (uuid_stem(name) && (name.ends_with(".json") || name.ends_with(".wav")))
    })?;
    repair_files(&profile.join("api-uploads"), |name| {
        uuid_stem(name)
            && name.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext,
                    "wav"
                        | "mp3"
                        | "m4a"
                        | "mp4"
                        | "ogg"
                        | "flac"
                        | "webm"
                        | "aac"
                        | "wma"
                        | "mov"
                        | "mkv"
                        | "avi"
                )
            })
    })
}

pub fn prepare_import_scratch(private_audio_root: &Path) -> io::Result<()> {
    operation_directories(&private_audio_root.join("import"), |name| {
        name == "converted.wav" || name.starts_with("downloaded.")
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }
    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[test]
    fn fresh_and_legacy_workspace_material_is_private_and_contents_survive_reopening() {
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        let root = temp.path().join("profile");
        fs::create_dir(&root).unwrap();
        chmod(&root, 0o700);
        prepare(&root).unwrap();
        let meetings = root.join("meetings");
        let sharing = meetings.join(".sharing");
        let uploads = root.join("api-uploads");
        for dir in [&meetings, &sharing, &uploads] {
            assert_eq!(mode(dir), 0o700);
        }
        let id = Uuid::new_v4().to_string();
        let staging = sharing.join(&id);
        fs::create_dir(&staging).unwrap();
        let audio = root.join("audio-private-v1");
        fs::create_dir(&audio).unwrap();
        chmod(&audio, 0o700);
        let scratch = audio.join("import").join(&id);
        fs::create_dir_all(&scratch).unwrap();
        let files = [
            meetings.join("legacy.wav"),
            meetings.join("legacy.notes.md"),
            meetings.join("legacy.meeting.json.tmp"),
            meetings.join(".legacy.notes.md.tmp-123456789abc"),
            staging.join(format!("{id}.json")),
            staging.join(format!("{id}.wav")),
            uploads.join(format!("{id}.mp3")),
            scratch.join("converted.wav"),
        ];
        for file in &files {
            fs::write(file, b"unchanged").unwrap();
            chmod(file, 0o644);
        }
        for dir in [
            &meetings,
            &sharing,
            &staging,
            &uploads,
            &audio.join("import"),
            &scratch,
        ] {
            chmod(dir, 0o777);
        }
        let unreadable = meetings.join("unreadable.notes.md");
        fs::write(&unreadable, b"preserved").unwrap();
        chmod(&unreadable, 0);
        let unrelated = meetings.join("user-file.txt");
        fs::write(&unrelated, b"external").unwrap();
        chmod(&unrelated, 0o640);
        prepare(&root).unwrap();
        prepare_import_scratch(&audio).unwrap();
        prepare(&root).unwrap();
        for dir in [
            &meetings,
            &sharing,
            &staging,
            &uploads,
            &audio.join("import"),
            &scratch,
        ] {
            assert_eq!(mode(dir), 0o700);
        }
        for file in &files {
            assert_eq!(mode(file), 0o600);
            assert_eq!(fs::read(file).unwrap(), b"unchanged");
        }
        assert_eq!(mode(&unreadable), 0o600);
        assert_eq!(fs::read(&unreadable).unwrap(), b"preserved");
        assert_eq!(mode(&unrelated), 0o640);
    }
    #[test]
    fn linked_recording_never_changes_an_external_inode() {
        let tmp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        let profile = tmp.path().join("profile");
        ensure_private_directory(&profile).unwrap();
        prepare(&profile).unwrap();
        let outside = tmp.path().join("external");
        fs::write(&outside, b"original").unwrap();
        chmod(&outside, 0o640);
        let private = profile.join("meetings").join("old.wav");
        symlink(&outside, &private).unwrap();
        assert!(prepare(&profile).is_err());
        assert_eq!(mode(&outside), 0o640);
        fs::remove_file(&private).unwrap();
        fs::hard_link(&outside, &private).unwrap();
        assert!(prepare(&profile).is_err());
        assert_eq!(mode(&outside), 0o640);
        assert_eq!(fs::read(outside).unwrap(), b"original");
    }
    #[test]
    #[ignore = "requires a disposable Unix root process to assign another UID"]
    fn migration_refuses_a_foreign_owned_file_without_changing_its_mode() {
        let tmp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        assert_eq!(tmp.path().metadata().unwrap().uid(), 0);
        let profile = tmp.path().join("profile");
        ensure_private_directory(&profile).unwrap();
        prepare(&profile).unwrap();
        let foreign = profile.join("meetings/foreign.wav");
        fs::write(&foreign, b"fixture").unwrap();
        chmod(&foreign, 0o644);
        std::os::unix::fs::chown(&foreign, Some(65534), None).unwrap();
        assert!(prepare(&profile).is_err());
        assert_eq!(foreign.metadata().unwrap().uid(), 65534);
        assert_eq!(mode(&foreign), 0o644);
        assert_eq!(fs::read(foreign).unwrap(), b"fixture");
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires a disposable Linux root process to run a read as a second UID"]
    async fn second_uid_can_read_control_but_not_upgraded_content_or_actual_sqlite_files() {
        use std::os::unix::process::CommandExt;
        fn read_as_other(path: &Path) -> std::process::Output {
            std::process::Command::new("/bin/cat")
                .arg(path)
                .gid(65534)
                .uid(65534)
                .output()
                .unwrap()
        }
        let temp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        let profile = temp.path().join("profile");
        ensure_private_directory(&profile).unwrap();
        prepare(&profile).unwrap();
        let database = profile.join("notes.db");
        let db = kw_storage::Db::open(&database).await.unwrap();
        sqlx::query("CREATE TABLE read_control(value TEXT)")
            .execute(db.pool())
            .await
            .unwrap();
        let id = Uuid::new_v4().to_string();
        let meetings = profile.join("meetings");
        let share = meetings.join(".sharing");
        let stage = share.join(&id);
        fs::create_dir(&stage).unwrap();
        let uploads = profile.join("api-uploads");
        let old = [
            meetings.join("sample.wav"),
            meetings.join("sample.notes.md"),
            meetings.join("sample.meeting.json"),
            stage.join(format!("{id}.json")),
            uploads.join(format!("{id}.wav")),
        ];
        for file in &old {
            fs::write(file, b"synthetic private").unwrap();
            chmod(file, 0o644);
        }
        prepare(&profile).unwrap();
        let control = temp.path().join("control.txt");
        fs::write(&control, b"synthetic public").unwrap();
        chmod(&control, 0o644);
        assert_eq!(read_as_other(&control).stdout, b"synthetic public");
        // Allow traversal of this disposable test tree so a directory denial
        // cannot mask a file that the production writer left readable.
        for dir in [&profile, &meetings, &share, &stage, &uploads] {
            assert_eq!(mode(dir), 0o700);
            chmod(dir, 0o755);
        }
        for file in old.iter().chain(
            [
                database,
                profile.join("notes.db-wal"),
                profile.join("notes.db-shm"),
            ]
            .iter(),
        ) {
            assert_eq!(mode(file), 0o600);
            let read = read_as_other(file);
            assert!(!read.status.success());
            assert!(read.stdout.is_empty());
        }
        db.close().await;
    }
}
