//! A stopped meeting's note, saved before its whole recording is transcribed.
//! The typed notes and running transcript survive anything that ends the
//! application during that pass, and its result completes the same note.
//!
//! The recording stays unattached until completion. Its claim points Recover
//! at the saved note, while the existing recovery list still offers the WAV.
//! Automatic summaries and speaker labels wait for the whole transcript.

use kw_storage::StorageError;
use sqlx::SqlitePool;

use crate::notes::NewNote;

/// Atomically resolve a discard. Both blank drafts and purged notes have a
/// receipt without an id. A crash before commit leaves neither note nor receipt.
pub async fn keep_discarded_once(
    pool: &SqlitePool,
    operation: &str,
    storage_key: &str,
    note: Option<&NewNote>,
) -> Result<Option<i64>, StorageError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<Option<i64>> =
        sqlx::query_scalar("SELECT note_id FROM meeting_discard_receipts WHERE operation_id=?")
            .bind(operation)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let claimed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM meeting_provisional_notes WHERE storage_key=?1
                       UNION ALL SELECT 1 FROM note_recordings WHERE storage_key=?1)",
    )
    .bind(storage_key)
    .fetch_one(&mut *tx)
    .await?;
    if claimed {
        return Err(sqlx::Error::Protocol("A note owns this recording".into()).into());
    }
    let id = match note {
        Some(note) => Some(crate::notes::create_on(&mut *tx, note).await?),
        None => None,
    };
    sqlx::query("INSERT INTO meeting_discard_receipts(operation_id,note_id) VALUES(?,?)")
        .bind(operation)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn claimed(pool: &SqlitePool, id: i64) -> Result<bool, StorageError> {
    Ok(
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM meeting_provisional_notes WHERE note_id=?)",
        )
        .bind(id)
        .fetch_one(pool)
        .await?,
    )
}

/// Save a provisional meeting note and its claim on `storage_key`, together.
/// Queues no automatic summary and no speaker labels.
pub async fn create(
    pool: &SqlitePool,
    note: &NewNote,
    storage_key: &str,
) -> Result<i64, StorageError> {
    let mut tx = pool.begin().await?;
    let id = crate::notes::create_on(&mut *tx, note).await?;
    sqlx::query("INSERT INTO meeting_provisional_notes(storage_key,note_id) VALUES (?,?)")
        .bind(storage_key)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

/// The note claimed for `storage_key`, when it still exists and is not in Trash.
pub async fn note_for(pool: &SqlitePool, storage_key: &str) -> Result<Option<i64>, StorageError> {
    Ok(sqlx::query_scalar(
        "SELECT p.note_id FROM meeting_provisional_notes p JOIN notes n ON n.id=p.note_id
         WHERE p.storage_key=? AND n.trashed_at IS NULL",
    )
    .bind(storage_key)
    .fetch_optional(pool)
    .await?)
}

/// Every claim whose note still exists and is not in Trash: `(storage_key, note_id)`.
pub async fn pending(pool: &SqlitePool) -> Result<Vec<(String, i64)>, StorageError> {
    Ok(sqlx::query_as(
        "SELECT p.storage_key,p.note_id FROM meeting_provisional_notes p JOIN notes n ON n.id=p.note_id
         WHERE n.trashed_at IS NULL ORDER BY p.storage_key",
    )
    .fetch_all(pool)
    .await?)
}

/// What the whole-recording pass made of the meeting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Completion {
    pub transcript: Option<String>,
    pub recording_details: Option<String>,
    pub transcribed_by: Option<String>,
    pub audio_duration_seconds: Option<f64>,
}

/// Complete exactly the claimed note. A move to Trash must not create another
/// visible note. The attachment and final text follow the note through Restore.
pub async fn complete(
    pool: &SqlitePool,
    storage_key: &str,
    note_id: i64,
    completion: &Completion,
    recording: Option<(&str, f64)>,
    speakers: Option<crate::speaker_labels::Request>,
) -> Result<bool, StorageError> {
    let mut tx = pool.begin().await?;
    let claim =
        sqlx::query("DELETE FROM meeting_provisional_notes WHERE storage_key=? AND note_id=?")
            .bind(storage_key)
            .bind(note_id)
            .execute(&mut *tx)
            .await?;
    if claim.rows_affected() != 1 || recording.is_some_and(|(key, _)| key != storage_key) {
        return Ok(false);
    }
    let changed = sqlx::query(
        "UPDATE notes SET transcript=?,recording_details=?,transcribed_by=?,audio_duration_seconds=?,
         updated_at=CURRENT_TIMESTAMP WHERE id=?",
    )
    .bind(&completion.transcript)
    .bind(&completion.recording_details)
    .bind(&completion.transcribed_by)
    .bind(completion.audio_duration_seconds)
    .bind(note_id)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        tx.commit().await?;
        return Ok(false);
    }
    sqlx::query(
        "UPDATE note_summary_jobs SET source_transcript=?,chunks_json='{}',completed=0,total=0 WHERE note_id=? AND status='queued'",
    )
    .bind(&completion.transcript)
    .bind(note_id)
    .execute(&mut *tx)
    .await?;
    // Both queues exclude Trash when claiming work. Store the user's choices
    // in the same transaction so Restore can resume exactly this completion.
    match speakers {
        Some(request) => crate::speaker_labels::enqueue_on(&mut tx, note_id, request).await?,
        None => crate::summary::enqueue_completed(&mut tx, note_id, true).await?,
    }
    if let Some((key, duration)) = recording {
        crate::recordings::attach_on(&mut *tx, note_id, key, Some(duration), None).await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Legacy databases could have a manually attached second recording on a
/// pending note. Keep that note, its edits and the manual file. Recover the
/// meeting into its own note and retire the claim atomically. No file moves.
pub async fn recover_conflict(
    pool: &SqlitePool,
    key: &str,
    id: i64,
    note: &NewNote,
    duration: f64,
    speakers: Option<crate::speaker_labels::Request>,
) -> Result<Option<i64>, StorageError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let released = sqlx::query(
        "DELETE FROM meeting_provisional_notes WHERE storage_key=?1 AND note_id=?2
         AND EXISTS (SELECT 1 FROM note_recordings r JOIN notes n ON n.id=r.note_id
         WHERE n.id=?2 AND r.storage_key<>?1 AND n.trashed_at IS NULL)",
    )
    .bind(key)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if released.rows_affected() == 0 {
        return Ok(None);
    }
    let mut recovered = note.clone();
    recovered.title.push_str(" (Recovered)");
    let new_id = crate::notes::create_on(&mut *tx, &recovered).await?;
    crate::recordings::attach_on(&mut *tx, new_id, key, Some(duration), None).await?;
    sqlx::query("UPDATE notes SET recording_details=? WHERE id=?")
        .bind("The interrupted meeting was recovered as a separate note. This note keeps its manually attached recording.")
        .bind(id).execute(&mut *tx).await?;
    match speakers {
        Some(request) => crate::speaker_labels::enqueue_on(&mut tx, new_id, request).await?,
        None => crate::summary::enqueue_automatic(&mut tx, new_id).await?,
    }
    tx.commit().await?;
    Ok(Some(new_id))
}

/// The recording was deleted before its whole pass ran. Drop the claim, set the
/// note's recording details, and queue its automatic summary. `None` when there
/// was no claim.
pub async fn release(
    pool: &SqlitePool,
    storage_key: &str,
    details_with_transcript: &str,
    details_typed_only: &str,
) -> Result<Option<i64>, StorageError> {
    let mut tx = pool.begin().await?;
    let id: Option<i64> = sqlx::query_scalar(
        "DELETE FROM meeting_provisional_notes WHERE storage_key=? RETURNING note_id",
    )
    .bind(storage_key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = id {
        sqlx::query(
            "UPDATE notes SET recording_details=CASE WHEN length(trim(COALESCE(transcript,'')))>0
             THEN ? ELSE ? END WHERE id=? AND trashed_at IS NULL",
        )
        .bind(details_with_transcript)
        .bind(details_typed_only)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        crate::summary::enqueue_automatic(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Delete a provisional note that turned out to hold nothing: only while it is
/// still claimed and its body is empty. Returns whether it was deleted.
pub async fn discard(pool: &SqlitePool, note_id: i64) -> Result<bool, StorageError> {
    Ok(sqlx::query(
        "DELETE FROM notes WHERE id=? AND trashed_at IS NULL AND trim(content)=''
         AND trim(COALESCE(transcript,'')) IN ('','[]') AND EXISTS
         (SELECT 1 FROM meeting_provisional_notes p WHERE p.note_id=notes.id)",
    )
    .bind(note_id)
    .execute(pool)
    .await?
    .rows_affected()
        != 0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use kw_storage::Db;

    fn note() -> NewNote {
        NewNote {
            title: "Meeting".into(),
            content: "Typed notes".into(),
            note_type: Some("meeting".into()),
            transcript: Some("[{\"text\":\"Running words\"}]".into()),
            recording_details: Some("Before the whole pass".into()),
            ..Default::default()
        }
    }

    fn whole() -> Completion {
        Completion {
            transcript: Some("[{\"text\":\"Whole words\"}]".into()),
            recording_details: Some("After the whole pass".into()),
            transcribed_by: Some("local".into()),
            audio_duration_seconds: Some(12.0),
        }
    }

    async fn summaries_on(db: &Db) {
        kw_storage::settings::set(
            db.pool(),
            crate::summary::SETTINGS_KEY,
            &crate::summary::SummarySettings {
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }

    async fn counts(db: &Db) -> (i64, i64, i64, i64) {
        sqlx::query_as("SELECT (SELECT count(*) FROM notes), (SELECT count(*) FROM meeting_provisional_notes), (SELECT count(*) FROM note_summary_jobs), (SELECT count(*) FROM note_speaker_jobs)")
            .fetch_one(db.pool()).await.unwrap()
    }

    #[tokio::test]
    async fn manual_attachment_and_recovery_cannot_both_claim_a_pending_note() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("notes.db")).await.unwrap();
        let p = db.pool();
        let id = create(p, &note(), "pending.wav").await.unwrap();
        let completion = whole();
        let (manual, recovered) = tokio::join!(
            crate::recordings::attach(p, id, "manual.wav", None, Some("source.wav")),
            complete(
                p,
                "pending.wav",
                id,
                &completion,
                Some(("pending.wav", 1.0)),
                None
            )
        );
        assert!(manual.is_err());
        assert!(recovered.unwrap());
        assert_eq!(
            crate::recordings::get(p, id)
                .await
                .unwrap()
                .unwrap()
                .storage_key,
            "pending.wav"
        );
        assert!(!complete(p, "pending.wav", id, &whole(), None, None)
            .await
            .unwrap());
        let other = create(p, &note(), "other.wav").await.unwrap();
        assert!(
            crate::recordings::attach(p, other, "manual.wav", None, None)
                .await
                .is_err()
        );
        release(p, "other.wav", "done", "done").await.unwrap();
        crate::recordings::attach(p, other, "manual.wav", None, None)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_old_attachment_conflict_recovers_both_files_once() {
        let db = Db::open_in_memory().await.unwrap();
        let p = db.pool();
        let id = create(p, &note(), "pending.wav").await.unwrap();
        sqlx::query("DROP TRIGGER reject_claimed_recording")
            .execute(p)
            .await
            .unwrap();
        crate::recordings::attach(p, id, "manual.wav", None, Some("selected.wav"))
            .await
            .unwrap();
        let recovered = recover_conflict(p, "pending.wav", id, &note(), 1.0, None)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(id, recovered);
        assert_eq!(
            crate::recordings::playable_key(p, id)
                .await
                .unwrap()
                .as_deref(),
            Some("manual.wav")
        );
        assert_eq!(
            crate::recordings::playable_key(p, recovered)
                .await
                .unwrap()
                .as_deref(),
            Some("pending.wav")
        );
        assert!(recover_conflict(p, "pending.wav", id, &note(), 1.0, None)
            .await
            .unwrap()
            .is_none());
        assert_eq!(counts(&db).await, (2, 0, 0, 0));
    }

    #[tokio::test]
    async fn permanent_deletion_removes_claimed_wav_and_only_its_exact_companions() {
        use crate::recordings::{delete_forever, empty_trash};
        for batch in [false, true] {
            let db = Db::open_in_memory().await.unwrap();
            let p = db.pool();
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let id = create(p, &note(), "owned.wav").await.unwrap();
            let mut wav = hound::WavWriter::create(
                root.join("owned.wav"),
                hound::WavSpec {
                    channels: 1,
                    sample_rate: 16000,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                },
            )
            .unwrap();
            wav.write_sample(1_i16).unwrap();
            wav.finalize().unwrap();
            for name in [
                "owned.notes.md",
                "owned.meeting.json",
                "owned.languages.json",
                ".owned.languages.json.tmp-AB12ab34CD56",
                "owned.unfinished",
                "owned.discarding",
                "owned.notes.md.tmp",
                ".owned.meeting.json.tmp-AB12ab34CD56",
                ".owned.notes.md.tmp-123456789012x",
                "owned2.wav",
            ] {
                std::fs::write(root.join(name), b"sentinel").unwrap();
            }
            crate::trash::trash(p, id).await.unwrap();
            assert!(crate::trash::list(p, root).await.unwrap().recording_bytes > 0);
            std::fs::create_dir(root.join("owned.meeting.json.tmp")).unwrap();
            assert!(delete_forever(p, id, root).await.is_err());
            assert!(root.join("owned.wav").exists() && claimed(p, id).await.unwrap());
            std::fs::remove_dir(root.join("owned.meeting.json.tmp")).unwrap();
            if batch {
                assert_eq!(empty_trash(p, &[id, id], root).await.unwrap(), 1);
            } else {
                assert!(delete_forever(p, id, root).await.unwrap());
            }
            assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
            assert!(root.join("owned2.wav").exists());
            assert!(root.join(".owned.notes.md.tmp-123456789012x").exists());
            assert!(!claimed(p, id).await.unwrap());
        }
    }

    #[tokio::test]
    async fn restart_finishes_only_the_confirmed_deletion_after_unlink_failure() {
        use crate::recordings::ownership;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let wav = dir.path().join("owned.wav");
        std::fs::write(&wav, b"example").unwrap();
        let db = Db::open(&path).await.unwrap();
        let id = create(db.pool(), &note(), "owned.wav").await.unwrap();
        let other = create(db.pool(), &note(), "missing.wav").await.unwrap();
        sqlx::query("CREATE TRIGGER reject_release BEFORE DELETE ON meeting_provisional_notes BEGIN SELECT RAISE(FAIL,'injected error'); END")
            .execute(db.pool()).await.unwrap();
        assert!(ownership::remove_recoverable(
            db.pool(),
            &wav,
            Some(id),
            || Ok(()),
            || std::fs::remove_file(&wav).map_err(|e| e.to_string())
        )
        .await
        .is_err());
        assert!(claimed(db.pool(), id).await.unwrap() && !wav.exists());
        sqlx::query("DROP TRIGGER reject_release")
            .execute(db.pool())
            .await
            .unwrap();
        db.pool().close().await;
        let reopened = Db::open(&path).await.unwrap();
        for _ in 0..2 {
            ownership::reconcile(reopened.pool(), dir.path())
                .await
                .unwrap();
            assert!(!claimed(reopened.pool(), id).await.unwrap());
            assert!(claimed(reopened.pool(), other).await.unwrap());
        }
    }

    #[tokio::test]
    async fn saving_a_provisional_note_claims_the_recording_without_jobs_or_attachment() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        assert_eq!(note_for(db.pool(), "meeting.wav").await.unwrap(), Some(id));
        assert_eq!(
            pending(db.pool()).await.unwrap(),
            vec![("meeting.wav".into(), id)]
        );
        assert_eq!(counts(&db).await, (1, 1, 0, 0));
        assert!(crate::recordings::get(db.pool(), id)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn claiming_the_same_recording_twice_rolls_back_the_second_note() {
        let db = Db::open_in_memory().await.unwrap();
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        assert!(create(db.pool(), &note(), "meeting.wav").await.is_err());
        assert_eq!(counts(&db).await, (1, 1, 0, 0));
        assert_eq!(note_for(db.pool(), "meeting.wav").await.unwrap(), Some(id));
    }

    #[tokio::test]
    async fn trash_hides_a_claim_without_dropping_it_and_restoring_the_note_reveals_it() {
        let db = Db::open_in_memory().await.unwrap();
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        sqlx::query("UPDATE notes SET trashed_at=CURRENT_TIMESTAMP WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(note_for(db.pool(), "meeting.wav").await.unwrap(), None);
        assert!(pending(db.pool()).await.unwrap().is_empty());
        assert_eq!(counts(&db).await.1, 1);
        sqlx::query("UPDATE notes SET trashed_at=NULL WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(note_for(db.pool(), "meeting.wav").await.unwrap(), Some(id));
        sqlx::query("DELETE FROM notes WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert_eq!(counts(&db).await, (0, 0, 0, 0));
    }

    #[tokio::test]
    async fn completion_replaces_only_the_pass_fields_and_queues_one_summary() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        let folder: i64 =
            sqlx::query_scalar("INSERT INTO folders(name) VALUES ('Edited folder') RETURNING id")
                .fetch_one(db.pool())
                .await
                .unwrap();
        sqlx::query("UPDATE notes SET content='Edited body',title='Edited title',folder_id=?,participants='Edited people',calendar_event_id='Edited event',updated_at='2000-01-01' WHERE id=?")
            .bind(folder).bind(id).execute(db.pool()).await.unwrap();
        assert!(complete(db.pool(), "meeting.wav", id, &whole(), None, None)
            .await
            .unwrap());
        let saved = crate::notes::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(saved.content, "Edited body");
        assert_eq!(saved.title, "Edited title");
        assert_eq!(saved.folder_id, Some(folder));
        assert_eq!(saved.participants.as_deref(), Some("Edited people"));
        let calendar: String = sqlx::query_scalar("SELECT calendar_event_id FROM notes WHERE id=?")
            .bind(id)
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(calendar, "Edited event");
        assert_ne!(saved.updated_at.as_deref(), Some("2000-01-01"));
        assert_eq!(saved.transcript, whole().transcript);
        assert_eq!(saved.recording_details, whole().recording_details);
        assert_eq!(saved.transcribed_by, whole().transcribed_by);
        assert_eq!(saved.audio_duration_seconds, whole().audio_duration_seconds);
        assert_eq!(counts(&db).await, (1, 0, 1, 0));
        let source: String =
            sqlx::query_scalar("SELECT source_transcript FROM note_summary_jobs WHERE note_id=?")
                .bind(id)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(Some(source), whole().transcript);
    }

    #[tokio::test]
    async fn completion_refreshes_a_queued_summary_but_leaves_one_already_started_alone() {
        for status in ["queued", "processing"] {
            let db = Db::open_in_memory().await.unwrap();
            summaries_on(&db).await;
            let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
            sqlx::query("INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,expected_revision,chunks_json,completed,total) VALUES (?,?,'{}','Old source',0,'{\"old\":1}',1,2)")
                .bind(id).bind(status).execute(db.pool()).await.unwrap();
            assert!(complete(db.pool(), "meeting.wav", id, &whole(), None, None)
                .await
                .unwrap());
            let job: (String, String, i64, i64) = sqlx::query_as("SELECT source_transcript,chunks_json,completed,total FROM note_summary_jobs WHERE note_id=?").bind(id).fetch_one(db.pool()).await.unwrap();
            if status == "queued" {
                assert_eq!(Some(job.0), whole().transcript);
                assert_eq!((job.1.as_str(), job.2, job.3), ("{}", 0, 0));
            } else {
                assert_eq!(job, ("Old source".into(), "{\"old\":1}".into(), 1, 2));
            }
            assert_eq!(counts(&db).await.2, 1);
        }
    }

    #[tokio::test]
    async fn completion_with_speakers_attaches_the_recording_and_defers_the_summary() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        let request = crate::speaker_labels::Request {
            recognize: true,
            delete_recording: true,
        };
        assert!(complete(
            db.pool(),
            "meeting.wav",
            id,
            &whole(),
            Some(("meeting.wav", 12.0)),
            Some(request)
        )
        .await
        .unwrap());
        assert_eq!(counts(&db).await, (1, 0, 0, 1));
        let attached = crate::recordings::get(db.pool(), id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(attached.storage_key, "meeting.wav");
        assert_eq!(attached.duration_seconds, Some(12.0));
        assert_eq!(attached.original_filename, None);
        let job: (String, bool, bool) = sqlx::query_as(
            "SELECT status,recognize,delete_recording FROM note_speaker_jobs WHERE note_id=?",
        )
        .bind(id)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(job, ("queued".into(), true, true));
    }

    #[tokio::test]
    async fn a_failed_attachment_rolls_back_the_claim_note_and_jobs() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        let before = crate::notes::get(db.pool(), id).await.unwrap();
        sqlx::query("CREATE TRIGGER reject_attachment BEFORE INSERT ON note_recordings BEGIN SELECT RAISE(FAIL,'injected attachment failure'); END").execute(db.pool()).await.unwrap();
        assert!(complete(
            db.pool(),
            "meeting.wav",
            id,
            &whole(),
            Some(("meeting.wav", 12.0)),
            None
        )
        .await
        .is_err());
        assert_eq!(before, crate::notes::get(db.pool(), id).await.unwrap());
        assert_eq!(counts(&db).await, (1, 1, 0, 0));
    }

    #[tokio::test]
    async fn trashed_completion_defers_processing_until_restore_and_keeps_the_delete_choice() {
        for label in [true, false] {
            let db = Db::open_in_memory().await.unwrap();
            summaries_on(&db).await;
            let pool = db.pool();
            let id = create(pool, &note(), "meeting.wav").await.unwrap();
            crate::trash::trash(pool, id).await.unwrap();
            let request = label.then_some(crate::speaker_labels::Request {
                recognize: false,
                delete_recording: true,
            });
            assert!(complete(
                pool,
                "meeting.wav",
                id,
                &whole(),
                Some(("meeting.wav", 12.0)),
                request
            )
            .await
            .unwrap());
            crate::summary::recover(pool).await.unwrap();
            crate::speaker_labels::recover(pool).await.unwrap();
            assert!(crate::summary::claim(pool).await.unwrap().is_none());
            assert!(crate::speaker_labels::claim(pool).await.unwrap().is_none());
            assert!(crate::trash::restore(pool, id).await.unwrap());
            if label {
                assert!(crate::summary::claim(pool).await.unwrap().is_none());
                let job = crate::speaker_labels::claim(pool).await.unwrap().unwrap();
                assert_eq!(job.note_id, id);
                assert!(!job.recognize);
                let remove: bool = sqlx::query_scalar(
                    "SELECT delete_recording FROM note_speaker_jobs WHERE note_id=?",
                )
                .bind(id)
                .fetch_one(pool)
                .await
                .unwrap();
                assert!(remove);
            } else {
                assert_eq!(
                    crate::summary::claim(pool).await.unwrap().unwrap().note_id,
                    id
                );
            }
            assert!(crate::summary::claim(pool).await.unwrap().is_none());
            assert!(crate::speaker_labels::claim(pool).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn completion_keeps_one_trashed_note_and_does_not_resurrect_a_missing_one() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        sqlx::query("UPDATE notes SET trashed_at=CURRENT_TIMESTAMP WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(complete(
            db.pool(),
            "meeting.wav",
            id,
            &whole(),
            Some(("meeting.wav", 12.0)),
            None
        )
        .await
        .unwrap());
        assert!(crate::trash::is_trashed(db.pool(), id).await.unwrap());
        assert_eq!(counts(&db).await, (1, 0, 1, 0));
        assert!(crate::recordings::get(db.pool(), id)
            .await
            .unwrap()
            .is_some());
        sqlx::query("DELETE FROM notes WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(
            !complete(db.pool(), "meeting.wav", id, &whole(), None, None)
                .await
                .unwrap()
        );
        assert_eq!(counts(&db).await, (0, 0, 0, 0));
    }

    #[tokio::test]
    async fn releasing_a_claim_keeps_the_note_and_its_edit_time_and_summarises_its_transcript() {
        for transcript in [None, Some(""), Some("  "), Some("[{\"text\":\"live\"}]")] {
            let db = Db::open_in_memory().await.unwrap();
            summaries_on(&db).await;
            let mut initial = note();
            initial.transcript = transcript.map(str::to_owned);
            let id = create(db.pool(), &initial, "meeting.wav").await.unwrap();
            sqlx::query("UPDATE notes SET updated_at='2000-01-01' WHERE id=?")
                .bind(id)
                .execute(db.pool())
                .await
                .unwrap();
            assert_eq!(
                release(db.pool(), "meeting.wav", "Running transcript", "Typed only")
                    .await
                    .unwrap(),
                Some(id)
            );
            let saved = crate::notes::get(db.pool(), id).await.unwrap().unwrap();
            let has_text = transcript.is_some_and(|s| !s.trim().is_empty());
            assert_eq!(
                saved.recording_details.as_deref(),
                Some(if has_text {
                    "Running transcript"
                } else {
                    "Typed only"
                })
            );
            assert_eq!(saved.updated_at.as_deref(), Some("2000-01-01"));
            assert_eq!(saved.content, initial.content);
            assert_eq!(saved.transcript, initial.transcript);
            assert_eq!(counts(&db).await, (1, 0, i64::from(has_text), 0));
            assert_eq!(
                release(db.pool(), "meeting.wav", "Other", "Other")
                    .await
                    .unwrap(),
                None
            );
        }
    }

    #[tokio::test]
    async fn releasing_a_trashed_note_drops_its_claim_without_touching_the_note_or_queueing_jobs() {
        let db = Db::open_in_memory().await.unwrap();
        summaries_on(&db).await;
        let id = create(db.pool(), &note(), "meeting.wav").await.unwrap();
        sqlx::query("UPDATE notes SET trashed_at=CURRENT_TIMESTAMP WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let before = crate::notes::get(db.pool(), id).await.unwrap();
        assert_eq!(
            release(db.pool(), "meeting.wav", "Running", "Typed")
                .await
                .unwrap(),
            Some(id)
        );
        assert_eq!(before, crate::notes::get(db.pool(), id).await.unwrap());
        assert_eq!(counts(&db).await, (1, 0, 0, 0));
    }

    #[tokio::test]
    async fn discarding_requires_both_a_claim_and_an_empty_body() {
        let db = Db::open_in_memory().await.unwrap();
        let mut initial = note();
        initial.content = "  ".into();
        initial.transcript = None;
        let id = create(db.pool(), &initial, "meeting.wav").await.unwrap();
        let unclaimed = crate::notes::create(db.pool(), &initial).await.unwrap();
        assert!(!discard(db.pool(), unclaimed).await.unwrap());
        sqlx::query("UPDATE notes SET content='Edited' WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(!discard(db.pool(), id).await.unwrap());
        assert_eq!(note_for(db.pool(), "meeting.wav").await.unwrap(), Some(id));
        sqlx::query("UPDATE notes SET content='' WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(discard(db.pool(), id).await.unwrap());
        assert_eq!(counts(&db).await, (1, 0, 0, 0));
    }
}
