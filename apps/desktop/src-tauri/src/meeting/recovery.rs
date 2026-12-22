//! Find application-owned meeting WAVs that are not attached to a note.
//!
//! The renderer receives only bare file names. Recovery resolves them inside
//! the same recording directory used for playback and rechecks attachment
//! state immediately before opening a file.

use kw_notes_core::recordings::ownership::{self, Owner};
use std::collections::HashSet;
use std::path::Path;

use kw_storage::Db;
use serde::Serialize;
use ts_rs::TS;

use super::draft;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecoverableRecording {
    pub storage_key: String,
    /// A separate discard needs attention. Carried once, on the first row,
    /// so the original list response remains compatible with older clients.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_warning: Option<String>,
    pub has_notes: bool,
    /// The note that holds this meeting's typed notes and running transcript,
    /// saved when it was stopped (KNEG-562). `None` for a recording with no note.
    pub note_id: Option<i64>,
    /// The name the meeting was given before Start, from the plan beside it
    /// (KNEG-365), tidied as the recovered note's title will be. `None` when
    /// it was given none, or has no plan.
    pub title: Option<String>,
    /// The application never saw this meeting end: it crashed or was closed
    /// while the meeting ran or was being saved (`draft::unfinished_path`).
    /// `false` for a recording left with no note on purpose, and for any
    /// made before the marker existed.
    pub unfinished: bool,
}

pub async fn scan(db: &Db, directory: &Path) -> Result<Vec<RecoverableRecording>, String> {
    let owners = ownership::snapshot(db.pool()).await?;
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("Could not list meeting recordings: {error}")),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("Could not inspect a recording: {error}"))?;
        let path = entry.path();
        let Some(key) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let note_id = match owners.get(key) {
            Some(Owner::Pending(id)) => Some(*id),
            None => None,
            Some(_) => continue,
        };
        if !key.ends_with(".wav")
            || !kw_notes_core::recordings::is_valid_storage_key(key)
            || draft::discard_pending(&path).map_err(|e| e.to_string())?
            || !entry
                .file_type()
                .map_err(|error| format!("Could not inspect {key}: {error}"))?
                .is_file()
        {
            continue;
        }
        if !path.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        let has_notes = std::fs::symlink_metadata(draft::sidecar_path(&path))
            .is_ok_and(|metadata| metadata.is_file());
        let title = draft::read_plan(&path)
            .and_then(|plan| plan.title)
            .and_then(|title| super::clean_title(&title));
        found.push(RecoverableRecording {
            storage_key: key.to_owned(),
            cleanup_warning: None,
            has_notes,
            note_id,
            title,
            unfinished: draft::is_unfinished(&path),
        });
    }
    found.sort_by(|a, b| b.storage_key.cmp(&a.storage_key));
    Ok(found)
}

/// Listing and confirmation are read-only. Only refresh retries a persisted
/// discard and only when a fresh locked check shows no note owns the WAV.
pub(super) async fn refresh(
    db: &Db,
    directory: &Path,
) -> Result<Vec<RecoverableRecording>, String> {
    ownership::reconcile(db.pool(), directory).await?;
    let mut pending = None;
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries {
            let marker = entry.map_err(|e| e.to_string())?.path();
            if marker.extension().is_none_or(|ext| ext != "discarding")
                || !std::fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
            {
                continue;
            }
            let path = marker.with_extension("wav");
            if let Err(error) = super::discard::finish(db, &path).await {
                tracing::warn!("A cancelled meeting is still awaiting cleanup");
                pending = Some(format!("Discard is pending. {error}"));
            }
        }
    }
    // A damaged marker must never block access to unrelated work.
    let mut available = scan(db, directory).await?;
    if let Some(error) = pending {
        let Some(first) = available.first_mut() else {
            return Err(error);
        };
        first.cleanup_warning = Some(error);
    }
    Ok(available)
}

#[derive(PartialEq, Eq)]
struct FileIdentity {
    handle: same_file::Handle,
    bytes: u64,
    modified: std::time::SystemTime,
}

impl FileIdentity {
    fn read(path: &Path) -> std::io::Result<Self> {
        let file = kw_security::private_directory::open_picker_input(path)?;
        let metadata = file.metadata()?;
        Ok(Self {
            handle: same_file::Handle::from_file(file)?,
            bytes: metadata.len(),
            modified: metadata.modified()?,
        })
    }

    fn sidecar(path: &Path) -> std::io::Result<Option<Self>> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => Self::read(path).map(Some),
            Ok(metadata) if metadata.is_dir() => Ok(None),
            Ok(_) => Err(std::io::Error::other("Unexpected recording sidecar")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[derive(PartialEq, Eq)]
struct SelectedRecording {
    recording: RecoverableRecording,
    audio: FileIdentity,
    notes: Option<FileIdentity>,
    plan: Option<FileIdentity>,
}

async fn selected_recordings(
    db: &Db,
    directory: &Path,
    keys: &[String],
) -> Result<Vec<SelectedRecording>, String> {
    let requested: HashSet<_> = keys.iter().map(String::as_str).collect();
    if requested.is_empty() || requested.len() != keys.len() {
        return Err("Choose a recording to delete.".into());
    }
    let current = scan(db, directory).await?;
    // The dashboard offers one row or Delete all. The batch count shown in
    // the native dialog must describe the entire current list.
    if keys.len() > 1 && keys.len() != current.len() {
        return Err("The recoverable recordings changed. Review the list again.".into());
    }
    let mut selected = Vec::new();
    for recording in current {
        if requested.contains(recording.storage_key.as_str()) {
            let path = directory.join(&recording.storage_key);
            let inspect = |error| format!("Could not verify {}: {error}", recording.storage_key);
            selected.push(SelectedRecording {
                audio: FileIdentity::read(&path).map_err(inspect)?,
                notes: FileIdentity::sidecar(&draft::sidecar_path(&path)).map_err(inspect)?,
                plan: FileIdentity::sidecar(&draft::plan_path(&path)).map_err(inspect)?,
                recording,
            });
        }
    }
    if selected.len() != requested.len() {
        return Err("This recording is no longer here to delete.".into());
    }
    Ok(selected)
}

fn deletion_question(selected: &[SelectedRecording]) -> String {
    let mut question = if selected.len() == 1 {
        "Permanently delete this recoverable recording?".to_owned()
    } else {
        format!(
            "Permanently delete all {} recoverable recordings?",
            selected.len()
        )
    };
    if selected
        .iter()
        .any(|item| item.notes.is_some() && item.recording.note_id.is_none())
    {
        question.push_str(" The notes typed during the selected recordings will also be deleted.");
    }
    if selected.iter().any(|item| item.recording.note_id.is_some()) {
        question.push_str(" A note already saved from a recording stays, with what it holds.");
    }
    question.push_str(" This cannot be undone.\n");
    for item in selected.iter().take(6) {
        question.push('\n');
        if let Some(title) = &item.recording.title {
            question.push_str(&title.escape_debug().to_string());
            question.push_str(" — ");
        }
        question.push_str(&item.recording.storage_key.escape_debug().to_string());
    }
    if selected.len() > 6 {
        question.push_str(&format!("\nand {} more", selected.len() - 6));
    }
    question
}

pub(super) async fn delete_confirmed<F: std::future::Future<Output = bool>>(
    lifecycle: &tokio::sync::Mutex<super::SessionLifecycle>,
    db: &Db,
    directory: &Path,
    keys: &[String],
    confirm: impl FnOnce(String) -> F,
) -> Result<(), String> {
    let (generation, selected) = {
        let guard = lifecycle.lock().await;
        let ticket = guard
            .poll_ticket()
            .ok_or("Finish the current meeting before deleting recordings.")?;
        (ticket, selected_recordings(db, directory, keys).await?)
    };
    if !confirm(deletion_question(&selected)).await {
        return Ok(());
    }
    let guard = lifecycle.lock().await;
    if !guard.still_may_poll(generation)
        || selected_recordings(db, directory, keys).await? != selected
    {
        return Err("The selected recording changed. Review the list again.".into());
    }
    for item in selected {
        let storage_key = &item.recording.storage_key;
        let path = directory.join(storage_key);
        ownership::remove_recoverable(
            db.pool(),
            &path,
            item.recording.note_id,
            || {
                let inspect = |e: std::io::Error| e.to_string();
                if FileIdentity::read(&path).map_err(inspect)? != item.audio
                    || FileIdentity::sidecar(&draft::sidecar_path(&path)).map_err(inspect)?
                        != item.notes
                    || FileIdentity::sidecar(&draft::plan_path(&path)).map_err(inspect)?
                        != item.plan
                    || draft::discard_pending(&path).map_err(inspect)?
                {
                    return Err("The selected recording changed. Review the list again.".into());
                }
                Ok(())
            },
            || Ok(delete_files(directory, storage_key)?),
        )
        .await?;
    }
    Ok(())
}

/// Delete one unattached recording, with what was kept beside it.
///
/// Until this existed a recording with no note could only be recovered, and
/// one with nothing in it could not be: recovery refuses a recording that
/// transcribes to nothing and has no typed notes, and leaves it "available
/// for another attempt". It was listed for ever (KNEG-575).
///
/// The same check recovery makes, made again here: the name must be a valid
/// storage key for a WAV in `directory`, and [`scan`] must still offer it, so
/// no recording a note owns can be reached, a note in Trash included. The
/// caller holds the meeting lifecycle idle, which is what keeps this off the
/// recording being made and the one being recovered.
///
/// The typed notes go first, then the plan with its name, folder and calendar
/// details, then the audio. Each failure stops deletion and is returned. The
/// WAV keeps the recording listed so Delete can be pressed again: if the notes
/// were removed but the WAV cannot be, it stays listed without its typed notes.
/// The person asked to delete both, and the error says which went. Removing
/// the WAV first could leave notes on disk that nothing lists or removes.
/// Remove the running marker before the WAV so its removal is retryable.
fn delete_files(directory: &Path, storage_key: &str) -> Result<(), String> {
    let path = kw_notes_core::recordings::resolve(directory, storage_key)
        .filter(|path| path.extension().is_some_and(|ext| ext == "wav"))
        .ok_or("Invalid meeting recording name")?;
    draft::try_remove_sidecar(&path).map_err(|error| {
        format!(
            "Could not delete the notes typed during {storage_key}: {error}. Nothing was deleted."
        )
    })?;
    draft::try_remove_plan(&path).map_err(|error| {
        format!("Could not delete the name and folder kept beside {storage_key}: {error}. Any notes typed during it were deleted; the recording was not.")
    })?;
    kw_notes_core::recordings::companions::remove_if_present(&draft::unfinished_path(&path))
        .map_err(|error| format!("Could not clear recording status for {storage_key}: {error}"))?;
    std::fs::remove_file(&path).map_err(|error| {
        format!("Could not delete the recording {storage_key}: {error}. Any notes typed during it, and the name and folder kept beside it, were deleted.")
    })?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    async fn delete(db: &Db, directory: &Path, key: &str) -> Result<(), String> {
        delete_confirmed(
            &Default::default(),
            db,
            directory,
            &[key.into()],
            |_| async { true },
        )
        .await
    }

    #[tokio::test]
    async fn native_deletion_confirmation_names_and_binds_the_selection() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let keys = ["one.wav".to_string(), "two.wav".to_string()];
        let first = directory.path().join("one.wav");
        let second = directory.path().join("two.wav");
        std::fs::write(&first, b"recording one").unwrap();
        std::fs::write(&second, b"recording two").unwrap();
        std::fs::write(draft::sidecar_path(&first), b"typed notes").unwrap();
        let lifecycle = Default::default();
        delete_confirmed(
            &lifecycle,
            &db,
            directory.path(),
            &keys,
            |question| async move {
                assert!(question.contains("all 2"));
                assert!(question.contains("one.wav") && question.contains("two.wav"));
                assert!(question.contains("notes typed"));
                false
            },
        )
        .await
        .unwrap();
        assert!(first.exists() && second.exists() && draft::sidecar_path(&first).exists());
        delete_confirmed(
            &lifecycle,
            &db,
            directory.path(),
            &["two.wav".into()],
            |question| async move {
                assert!(question.contains("two.wav") && !question.contains("one.wav"));
                true
            },
        )
        .await
        .unwrap();
        assert!(first.exists() && draft::sidecar_path(&first).exists());
        assert!(!second.exists());
    }

    #[tokio::test]
    async fn approving_an_old_confirmation_cannot_delete_replaced_or_attached_audio() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let key = "selected.wav";
        let path = directory.path().join(key);
        let notes = draft::sidecar_path(&path);
        std::fs::write(&path, b"old fixture").unwrap();
        std::fs::write(&notes, b"notes").unwrap();
        let lifecycle = Default::default();
        let keys = [key.to_string()];
        assert!(
            delete_confirmed(&lifecycle, &db, directory.path(), &keys, |_| async {
                std::fs::rename(&path, directory.path().join("old.wav")).unwrap();
                std::fs::write(&path, b"new fixture").unwrap();
                true
            })
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"new fixture");
        assert!(
            delete_confirmed(&lifecycle, &db, directory.path(), &keys, |_| async {
                std::fs::write(&notes, b"later notes").unwrap();
                true
            })
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&notes).unwrap(), b"later notes");
        assert!(
            delete_confirmed(&lifecycle, &db, directory.path(), &keys, |_| async {
                kw_notes_core::notes::create_meeting_with_recording(
                    db.pool(),
                    &Default::default(),
                    key,
                    1.0,
                )
                .await
                .unwrap();
                true
            })
            .await
            .is_err()
        );
        assert!(path.exists() && notes.exists());
    }

    #[tokio::test]
    async fn bulk_deletion_refuses_a_changed_list_or_new_meeting_generation() {
        let db = Db::open_in_memory().await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let keys = ["one.wav".to_string(), "two.wav".to_string()];
        for key in &keys {
            std::fs::write(directory.path().join(key), b"fixture").unwrap();
        }
        let lifecycle = tokio::sync::Mutex::new(super::super::SessionLifecycle::default());
        assert!(
            delete_confirmed(&lifecycle, &db, directory.path(), &keys, |_| async {
                std::fs::write(directory.path().join("another.wav"), b"fixture").unwrap();
                true
            })
            .await
            .is_err()
        );
        assert!(delete_confirmed(
            &lifecycle,
            &db,
            directory.path(),
            &["one.wav".into()],
            |_| async {
                let mut guard = lifecycle.lock().await;
                let generation = guard.begin_recovery().unwrap();
                assert!(guard.finished(generation));
                true
            }
        )
        .await
        .is_err());
        assert!(keys.iter().all(|key| directory.path().join(key).is_file()));
    }

    /// Notes that cannot be removed leave the plan and WAV listed for a retry.
    #[tokio::test]
    async fn a_notes_removal_failure_keeps_the_recording_available_to_delete_again() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let key = "20261124-090000-a.wav";
        let wav = dir.path().join(key);
        std::fs::write(&wav, b"wav").unwrap();
        std::fs::create_dir(draft::sidecar_path(&wav)).unwrap();
        std::fs::write(draft::plan_path(&wav), b"{}").unwrap();
        draft::mark_unfinished(&wav);

        let error = delete(&db, dir.path(), key).await.unwrap_err();
        assert!(error.contains("notes typed"), "{error}");
        assert!(draft::sidecar_path(&wav).is_dir());
        assert!(wav.exists());
        assert!(draft::plan_path(&wav).exists());
        assert!(draft::is_unfinished(&wav));
        let listed = scan(&db, dir.path()).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed.first().unwrap().storage_key, key);

        std::fs::remove_dir(draft::sidecar_path(&wav)).unwrap();
        delete(&db, dir.path(), key).await.unwrap();
        assert!(!wav.exists());
        assert!(!draft::plan_path(&wav).exists());
        assert!(!draft::is_unfinished(&wav));
        assert!(scan(&db, dir.path()).await.unwrap().is_empty());
    }

    /// A plan removal failure is reported after notes go, with the WAV still listed.
    #[tokio::test]
    async fn a_plan_removal_failure_leaves_the_recording_listed_without_typed_notes() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let key = "20261124-090000-a.wav";
        let wav = dir.path().join(key);
        std::fs::write(&wav, b"wav").unwrap();
        std::fs::write(draft::sidecar_path(&wav), b"typed").unwrap();
        std::fs::create_dir(draft::plan_path(&wav)).unwrap();
        draft::mark_unfinished(&wav);

        let error = delete(&db, dir.path(), key).await.unwrap_err();
        assert!(error.contains("name and folder"), "{error}");
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(draft::plan_path(&wav).is_dir());
        assert!(wav.exists());
        assert!(draft::is_unfinished(&wav));
        let listed = scan(&db, dir.path()).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed.first().unwrap().storage_key, key);
        assert!(!listed.first().unwrap().has_notes);
    }

    /// KNEG-575. The audio, the typed notes, the plan and the marker all go,
    /// and the recording is no longer offered.
    #[tokio::test]
    async fn deleting_an_interrupted_recording_removes_it_and_what_was_kept_beside_it() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("20261124-090000-a.wav");
        std::fs::write(&wav, b"wav").unwrap();
        std::fs::write(draft::sidecar_path(&wav), b"typed").unwrap();
        std::fs::write(draft::plan_path(&wav), b"{}").unwrap();
        let temporary = [
            "notes.md.tmp",
            "meeting.json.tmp",
            "notes.md.tmp-A123456789ab",
            "meeting.json.tmp-A123456789ab",
            "languages.json",
            "languages.json.tmp-A123456789ab",
        ]
        .map(|suffix| {
            let prefix = if suffix.ends_with("A123456789ab") {
                "."
            } else {
                ""
            };
            dir.path()
                .join(format!("{prefix}20261124-090000-a.{suffix}"))
        });
        for path in &temporary {
            std::fs::write(path, b"fixture").unwrap();
        }
        draft::mark_unfinished(&wav);
        // Another recording beside it, which must be left alone.
        let other = dir.path().join("20261124-100000-b.wav");
        std::fs::write(&other, b"wav").unwrap();
        std::fs::write(draft::sidecar_path(&other), b"typed").unwrap();

        delete(&db, dir.path(), "20261124-090000-a.wav")
            .await
            .unwrap();

        assert!(!wav.exists());
        assert!(temporary.iter().all(|path| !path.exists()));
        assert!(!draft::sidecar_path(&wav).exists());
        assert!(!draft::plan_path(&wav).exists());
        assert!(!draft::is_unfinished(&wav));
        assert!(other.exists());
        assert!(draft::sidecar_path(&other).exists());
        let left = scan(&db, dir.path()).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left.first().unwrap().storage_key, "20261124-100000-b.wav");
    }

    /// A recording a note owns is never deleted this way, whether the note is
    /// live or in Trash: Restore brings a trashed note back with its audio.
    #[tokio::test]
    async fn a_recording_a_note_owns_is_refused_and_left_in_place() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("20261124-090000-a.wav");
        std::fs::write(&wav, b"wav").unwrap();
        let note = kw_notes_core::notes::NewNote {
            title: "Board review".into(),
            ..Default::default()
        };
        kw_notes_core::notes::create_meeting_with_recording(
            db.pool(),
            &note,
            "20261124-090000-a.wav",
            1.0,
        )
        .await
        .unwrap();

        let refused = delete(&db, dir.path(), "20261124-090000-a.wav").await;

        assert!(refused.is_err());
        assert!(wav.exists());
    }

    /// The name comes from the renderer. Nothing outside the recordings
    /// folder, and nothing that is not a WAV, is reachable through it.
    #[tokio::test]
    async fn a_name_that_is_not_a_recording_here_is_refused() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.wav");
        std::fs::write(&outside, b"wav").unwrap();
        let recordings = dir.path().join("meetings");
        std::fs::create_dir(&recordings).unwrap();
        std::fs::write(recordings.join("notes.txt"), b"not audio").unwrap();

        for name in [
            "../outside.wav",
            "..\\outside.wav",
            "notes.txt",
            "",
            "missing.wav",
        ] {
            assert!(delete(&db, &recordings, name).await.is_err(), "{name:?}");
        }
        assert!(outside.exists());
        assert!(recordings.join("notes.txt").exists());
    }

    /// Deleting twice is an error that says so, not a silent success: the
    /// second press is about a recording that is no longer there.
    #[tokio::test]
    async fn a_second_delete_says_the_recording_is_gone() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("20261124-090000-a.wav"), b"wav").unwrap();
        delete(&db, dir.path(), "20261124-090000-a.wav")
            .await
            .unwrap();
        let again = delete(&db, dir.path(), "20261124-090000-a.wav")
            .await
            .unwrap_err();
        assert!(again.contains("no longer here"), "{again}");
    }

    #[tokio::test]
    async fn recovery_retries_discard_and_never_offers_the_marked_audio() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("fixture.wav");
        std::fs::write(&wav, b"fixture").unwrap();
        draft::mark_discard(&wav).unwrap();
        assert!(scan(&db, dir.path()).await.unwrap().is_empty());
        assert!(wav.exists());
        assert!(refresh(&db, dir.path()).await.unwrap().is_empty());
        assert!(!wav.exists());
        assert!(!draft::discard_pending(&wav).unwrap());
    }

    #[tokio::test]
    async fn unsuccessful_discard_is_retained_until_the_next_recovery_sweep() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("fixture.wav");
        std::fs::create_dir(&wav).unwrap();
        draft::mark_discard(&wav).unwrap();
        assert!(draft::remove_discarded_audio(&wav).is_err());
        assert!(scan(&db, dir.path()).await.unwrap().is_empty());
        assert!(draft::discard_pending(&wav).unwrap());
        std::fs::remove_dir(&wav).unwrap();
        std::fs::write(&wav, b"fixture").unwrap();
        assert!(refresh(&db, dir.path()).await.unwrap().is_empty());
        assert!(!wav.exists());
        assert!(!draft::discard_pending(&wav).unwrap());
    }

    #[tokio::test]
    async fn only_unattached_regular_wavs_are_offered() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("orphan.wav"), b"wav").unwrap();
        std::fs::write(dir.path().join("orphan.notes.md"), b"typed").unwrap();
        std::fs::write(dir.path().join("other.txt"), b"not audio").unwrap();
        let candidates = scan(&db, dir.path()).await.unwrap();
        assert_eq!(candidates.len(), 1);
        let candidate = candidates.first().unwrap();
        assert_eq!(candidate.storage_key, "orphan.wav");
        assert!(candidate.has_notes);

        let note = kw_notes_core::notes::NewNote {
            title: "saved".into(),
            content: "saved".into(),
            ..Default::default()
        };
        kw_notes_core::notes::create_meeting_with_recording(db.pool(), &note, "orphan.wav", 1.0)
            .await
            .unwrap();
        assert!(scan(&db, dir.path()).await.unwrap().is_empty());
        assert!(kw_notes_core::notes::create_meeting_with_recording(
            db.pool(),
            &note,
            "orphan.wav",
            1.0,
        )
        .await
        .is_err());
        assert_eq!(
            kw_notes_core::notes::list(db.pool(), None, None, 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    /// KNEG-401. A note in Trash still owns its recording -- Restore brings
    /// it back with it -- so its WAV is not an interrupted meeting, and
    /// recovering it would make a second note of the same recording.
    #[tokio::test]
    async fn a_recording_whose_note_is_in_trash_is_not_offered() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("20261008-090000-a.wav"), b"wav").unwrap();
        let note = kw_notes_core::notes::NewNote {
            title: "Board review".into(),
            ..Default::default()
        };
        let (id, _) = kw_notes_core::notes::create_meeting_with_recording(
            db.pool(),
            &note,
            "20261008-090000-a.wav",
            1.0,
        )
        .await
        .unwrap();
        assert!(kw_notes_core::trash::trash(db.pool(), id).await.unwrap());

        assert!(scan(&db, dir.path()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_meeting_the_application_never_saw_end_is_told_from_one_left_on_purpose() {
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let crashed = dir.path().join("20261117-090000-a.wav");
        let quiet = dir.path().join("20261116-090000-b.wav");
        std::fs::write(&crashed, b"wav").unwrap();
        std::fs::write(&quiet, b"wav").unwrap();
        // Start marks both; only the quiet room's meeting reached its end.
        draft::mark_unfinished(&crashed);
        draft::mark_unfinished(&quiet);
        draft::clear_unfinished(&quiet);

        let found: Vec<_> = scan(&db, dir.path())
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.storage_key, c.unfinished))
            .collect();
        assert_eq!(
            found,
            [
                ("20261117-090000-a.wav".to_owned(), true),
                ("20261116-090000-b.wav".to_owned(), false),
            ]
        );

        // Recovered and saved, it is nobody's unfinished meeting.
        draft::remove_sidecars(&crashed);
        assert!(!draft::is_unfinished(&crashed));
    }

    #[tokio::test]
    async fn an_interrupted_recording_is_offered_under_the_name_it_was_given() {
        // KNEG-365: the name typed before Start is in the plan beside the WAV.
        let db = Db::open_in_memory().await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let named = dir.path().join("20261008-073000-a.wav");
        let unnamed = dir.path().join("20261008-063000-b.wav");
        std::fs::write(&named, b"wav").unwrap();
        std::fs::write(&unnamed, b"wav").unwrap();
        draft::write_plan(
            &named,
            &crate::meeting::MeetingPlan {
                title: Some("  Board review\n".into()),
                ..crate::meeting::MeetingPlan::default()
            },
        )
        .unwrap();

        let candidates = scan(&db, dir.path()).await.unwrap();
        let titles: Vec<_> = candidates
            .iter()
            .map(|c| (c.storage_key.as_str(), c.title.as_deref()))
            .collect();
        assert_eq!(
            titles,
            [
                ("20261008-073000-a.wav", Some("Board review")),
                ("20261008-063000-b.wav", None),
            ]
        );
    }
}
