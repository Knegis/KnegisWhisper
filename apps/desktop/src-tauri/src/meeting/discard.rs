//! Explicit Discard is a resumable operation. The marker is private to the
//! recording folder, never serialized over IPC, and removed last.
use super::{draft, notes_only_title, save, MeetingPlan};
use chrono::{DateTime, Local};
use kw_notes_core::recordings::{companions, ownership, storage_key_for};
use kw_storage::Db;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    operation: String,
    key: String,
    notes: String,
    plan: MeetingPlan,
    started_at: DateTime<Local>,
}

pub(super) fn begin(
    path: &Path,
    notes: String,
    plan: &MeetingPlan,
    started_at: DateTime<Local>,
) -> Result<(), String> {
    let intent = Intent {
        operation: uuid::Uuid::new_v4().to_string(),
        key: storage_key_for(path).ok_or("Invalid meeting file")?,
        notes,
        plan: plan.clone(),
        started_at,
    };
    let bytes = serde_json::to_vec(&intent).map_err(|error| error.to_string())?;
    let marker = path.with_extension("discarding");
    let temp = draft::prepare_sidecar(&marker, &bytes)?;
    temp.persist_noclobber(marker)
        .map_err(|e| e.error.to_string())?;
    Ok(())
}

fn read(path: &Path) -> Result<Option<Intent>, String> {
    let marker = path.with_extension("discarding");
    if !std::fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file()) {
        return Err("Missing or invalid discard request".into());
    }
    let bytes = std::fs::read(marker).map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Ok(None);
    } // Original audio-only marker.
    let intent: Intent =
        serde_json::from_slice(&bytes).map_err(|_| "Unreadable discard request")?;
    if uuid::Uuid::parse_str(&intent.operation).is_err()
        || Some(&intent.key) != storage_key_for(path).as_ref()
    {
        return Err("The discard request belongs to a different recording".into());
    }
    Ok(Some(intent))
}

async fn commit(db: &Db, intent: &Intent) -> Result<Option<i64>, String> {
    let mut note = (!intent.notes.trim().is_empty()).then(|| kw_notes_core::notes::NewNote {
        title: notes_only_title(intent.plan.title.as_deref(), intent.started_at),
        content: intent.notes.trim_end().to_owned(),
        recording_details: Some("The recording was discarded before it was transcribed.".into()),
        note_type: Some("meeting".into()),
        ..Default::default()
    });
    if let Some(note) = note.as_mut() {
        save::apply_metadata(db, note, &intent.plan).await;
    }
    kw_notes_core::provisional::keep_discarded_once(
        db.pool(),
        &intent.operation,
        &intent.key,
        note.as_ref(),
    )
    .await
    .map_err(|_| "The typed notes still need to be saved. Reopen Meetings to retry.".to_owned())
}

/// Retry only if the exact same request is still present and there is no
/// competing owner. A failed transaction leaves both the marker and WAV.
pub(super) async fn finish(db: &Db, path: &Path) -> Result<Option<i64>, String> {
    let intent = read(path)?;
    let id = match &intent {
        Some(intent) => commit(db, intent).await?,
        None => None,
    };
    if intent.is_some() {
        kw_notes_core::recordings::checkpoint_before_delete(db.pool())
            .await
            .map_err(|_| {
                "Could not confirm the saved draft on disk. Reopen Meetings to retry deletion."
                    .to_owned()
            })?;
    }
    ownership::remove_recoverable(
        db.pool(),
        path,
        None,
        || {
            let current = read(path)?;
            if current.as_ref().map(|x| &x.operation) != intent.as_ref().map(|x| &x.operation) {
                return Err("The discard request changed".into());
            }
            Ok(())
        },
        || {
            if intent.is_none() {
                return draft::remove_discarded_audio(path).map_err(|e| e.to_string());
            }
            companions::remove_if_present(path)
                .and_then(|()| companions::remove_for(path))
                .map_err(|_| "Recording deletion is pending. Reopen Meetings to retry.".to_owned())
        },
    )
    .await?;
    Ok(id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::meeting::recovery;

    #[derive(Debug, Copy, Clone)]
    enum Fault {
        BeforeSave,
        DuringSave,
        AfterSave,
        AfterUnlink,
        AfterPurge,
    }

    #[tokio::test]
    async fn repeated_restarts_do_not_duplicate_discarded_notes_or_resurrect_a_purge() {
        for fault in [
            Fault::BeforeSave,
            Fault::DuringSave,
            Fault::AfterSave,
            Fault::AfterUnlink,
            Fault::AfterPurge,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("test.db");
            let db = Db::open(&db_path).await.unwrap();
            let path = dir.path().join("20261218-093000-synthetic.wav");
            std::fs::write(&path, "synthetic recording").unwrap();
            std::fs::write(draft::sidecar_path(&path), "earlier").unwrap();
            draft::mark_unfinished(&path);
            let plan = MeetingPlan {
                title: Some("Kept".into()),
                ..Default::default()
            };
            draft::write_plan(&path, &plan).unwrap();
            begin(&path, "last edit".to_owned(), &plan, Local::now()).unwrap();
            assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
            match fault {
                Fault::BeforeSave => {}
                Fault::DuringSave => {
                    sqlx::query("CREATE TRIGGER fail_receipt BEFORE INSERT ON meeting_discard_receipts BEGIN SELECT RAISE(FAIL,'fault'); END")
                        .execute(db.pool()).await.unwrap();
                    assert!(finish(&db, &path).await.is_err());
                    assert!(path.exists() && draft::discard_pending(&path).unwrap());
                    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notes")
                        .fetch_one(db.pool())
                        .await
                        .unwrap();
                    assert_eq!(count, 0);
                    sqlx::query("DROP TRIGGER fail_receipt")
                        .execute(db.pool())
                        .await
                        .unwrap();
                }
                Fault::AfterSave | Fault::AfterUnlink | Fault::AfterPurge => {
                    let intent = read(&path).unwrap().unwrap();
                    let id = commit(&db, &intent).await.unwrap().unwrap();
                    if matches!(fault, Fault::AfterUnlink) {
                        std::fs::remove_file(&path).unwrap();
                    }
                    if matches!(fault, Fault::AfterPurge) {
                        kw_notes_core::notes::delete(db.pool(), id).await.unwrap();
                    }
                }
            }
            db.close().await;
            for _ in 0..2 {
                let db = Db::open(&db_path).await.unwrap();
                assert!(recovery::refresh(&db, dir.path()).await.unwrap().is_empty());
                let rows = sqlx::query_as::<_, (String, String)>("SELECT title,content FROM notes")
                    .fetch_all(db.pool())
                    .await
                    .unwrap();
                if matches!(fault, Fault::AfterPurge) {
                    assert!(rows.is_empty());
                } else {
                    assert_eq!(rows, vec![("Kept".into(), "last edit".into())], "{fault:?}");
                }
                for ext in [
                    "wav",
                    "meeting.json",
                    "notes.md",
                    "discarding",
                    "unfinished",
                ] {
                    assert!(!path.with_extension(ext).exists(), "{fault:?} {ext}");
                }
                db.close().await;
            }
        }
    }

    #[tokio::test]
    async fn a_pinned_wal_keeps_the_discard_marker_and_audio_until_the_receipt_is_durable() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("notes.db")).await.unwrap();
        let path = dir.path().join("pinned.wav");
        std::fs::write(&path, "synthetic audio").unwrap();
        begin(
            &path,
            "last edit".to_owned(),
            &MeetingPlan::default(),
            Local::now(),
        )
        .unwrap();
        let mut reader = db.pool().begin().await.unwrap();
        sqlx::query("SELECT count(*) FROM notes")
            .fetch_one(&mut *reader)
            .await
            .unwrap();
        let first = finish(&db, &path).await.unwrap_err();
        assert!(first.contains("on disk"), "{first}");
        assert!(path.exists());
        assert!(draft::discard_pending(&path).unwrap());
        reader.rollback().await.unwrap();
        assert!(finish(&db, &path).await.unwrap().is_some());
        assert!(!path.exists());
        assert!(!draft::discard_pending(&path).unwrap());
        let rows: Vec<String> = sqlx::query_scalar("SELECT content FROM notes")
            .fetch_all(db.pool())
            .await
            .unwrap();
        assert_eq!(rows, vec!["last edit"]);
    }

    #[tokio::test]
    async fn invalid_marker_never_deletes_the_file_or_turns_it_into_a_new_recording() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_in_memory().await.unwrap();
        let path = dir.path().join("fixture.wav");
        std::fs::write(&path, "retained").unwrap();
        std::fs::write(path.with_extension("discarding"), "{invalid").unwrap();
        assert!(finish(&db, &path).await.is_err());
        assert!(path.exists());
        assert!(recovery::scan(&db, dir.path()).await.unwrap().is_empty());
        assert!(recovery::refresh(&db, dir.path()).await.is_err());
        std::fs::write(dir.path().join("other.wav"), "valid").unwrap();
        let available = recovery::refresh(&db, dir.path()).await.unwrap();
        assert_eq!(available.len(), 1);
        assert_eq!(available.first().unwrap().storage_key, "other.wav");
        assert!(available
            .first()
            .unwrap()
            .cleanup_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("Discard is pending")));
        assert!(path.exists());
    }
}
