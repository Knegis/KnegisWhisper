//! Close every SQLite connection at each boundary, then boot the same profile
//! twice. Synthetic input only. These tests exercise persisted state without
//! claiming to simulate a power cut or operating-system write-cache loss.
#![allow(clippy::unwrap_used)]

use kw_notes_core::{
    notes, provisional,
    recordings::ownership::{self, Owner},
    speaker_labels, summary, trash, NewNote, NoteUpdate,
};
use kw_storage::{jobs, settings, Db};
use std::fs;
use tempfile::TempDir;

const LIVE: &str = r#"[{"text":"Vi hörs i morgon","timestamp":0}]"#;
const FINAL: &str = r#"[{"text":"Vi hörs i morgon!","timestamp":0}]"#;
const WAV: &str = "private-meeting.wav";

fn fixture() -> NewNote {
    NewNote {
        title: "Testmöte".into(),
        content: "Typed notes".into(),
        note_type: Some("meeting".into()),
        transcript: Some(LIVE.into()),
        ..Default::default()
    }
}

async fn start(root: &TempDir) -> Db {
    let db = Db::open(&root.path().join("profile.db")).await.unwrap();
    let pool = db.pool();
    ownership::recover_copies(pool, root.path()).await.unwrap();
    jobs::interrupt_unfinished(pool).await.unwrap();
    speaker_labels::recover(pool).await.unwrap();
    summary::recover(pool).await.unwrap();
    db
}

async fn enable_summaries(db: &Db) {
    settings::set(
        db.pool(),
        summary::SETTINGS_KEY,
        &summary::SummarySettings {
            enabled: true,
            provider: "local".into(),
            model: "fixture".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

async fn counts(db: &Db) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM notes),
        (SELECT COUNT(*) FROM note_recordings), (SELECT COUNT(*) FROM note_summary_jobs)",
    )
    .fetch_one(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn import_recovery_keeps_only_published_copies_and_never_touches_other_files() {
    for stage in [
        "preparing",
        "transcribing",
        "saving",
        "rollback",
        "published",
    ] {
        let root = tempfile::tempdir().unwrap();
        let db = start(&root).await;
        enable_summaries(&db).await;
        let pool = db.pool();
        let source = root.path().join("source.wav");
        let adjacent = root
            .path()
            .join(format!("copy-{}.wav", uuid::Uuid::new_v4()));
        fs::write(&source, b"private fixture").unwrap();
        fs::write(&adjacent, b"not reserved").unwrap();
        jobs::create_desktop(pool, "job").await.unwrap();
        jobs::stage(
            pool,
            "job",
            if matches!(stage, "rollback" | "published") {
                "saving"
            } else {
                stage
            },
            None,
        )
        .await
        .unwrap();
        let key = ownership::reserve_copy(pool).await.unwrap();
        let path = root.path().join(&key);
        if stage != "preparing" {
            fs::copy(&source, &path).unwrap();
        }
        assert_eq!(
            ownership::snapshot(pool).await.unwrap().get(&key),
            Some(&Owner::Copying)
        );
        if stage == "rollback" {
            sqlx::query(
                "CREATE TRIGGER fail_saving BEFORE UPDATE ON import_jobs WHEN NEW.stage='succeeded'
                BEGIN SELECT RAISE(ABORT, 'fixture interruption'); END",
            )
            .execute(pool)
            .await
            .unwrap();
        }
        let note = NewNote {
            note_type: Some("import".into()),
            ..fixture()
        };
        let id = if matches!(stage, "rollback" | "published") {
            let result =
                notes::create_with_recording_job(pool, &note, &key, 1., "source.wav", Some("job"))
                    .await;
            assert_eq!(result.is_ok(), stage == "published");
            result.ok().map(|(id, _)| id)
        } else {
            None
        };
        db.close().await;
        for _ in 0..2 {
            let db = start(&root).await;
            let pool = db.pool();
            let job = jobs::get(pool, "job").await.unwrap().unwrap();
            assert_eq!(job.note_id, id);
            assert_eq!(path.exists(), id.is_some());
            assert_eq!(fs::read(&source).unwrap(), b"private fixture");
            assert_eq!(fs::read(&adjacent).unwrap(), b"not reserved");
            let owners = ownership::snapshot(pool).await.unwrap();
            if let Some(id) = id {
                assert_eq!(job.stage, "succeeded");
                assert_eq!(owners.get(&key), Some(&Owner::Attached(id)));
                assert_eq!(fs::read(&path).unwrap(), b"private fixture");
                assert!(notes::create_with_recording_job(
                    pool,
                    &note,
                    &key,
                    1.,
                    "source.wav",
                    Some("job")
                )
                .await
                .is_err());
                assert_eq!(counts(&db).await, (1, 1, 1));
            } else {
                assert_eq!(job.stage, "failed");
                assert_eq!(job.error.as_deref(), Some(jobs::INTERRUPTED_ERROR));
                assert!(owners.is_empty());
                assert_eq!(counts(&db).await, (0, 0, 0));
            }
            db.close().await;
        }
    }
}

#[tokio::test]
async fn finalization_preserves_edits_and_trash_without_replaying_a_completed_claim() {
    for (published, trashed) in [(false, false), (false, true), (true, false), (true, true)] {
        let root = tempfile::tempdir().unwrap();
        let db = start(&root).await;
        enable_summaries(&db).await;
        fs::write(root.path().join(WAV), b"meeting").unwrap();
        let pool = db.pool();
        let id = provisional::create(pool, &fixture(), WAV).await.unwrap();
        let change = NoteUpdate {
            content: Some("Édit åäö".into()),
            ..Default::default()
        };
        assert!(notes::update(pool, id, &change).await.unwrap());
        if trashed {
            assert!(trash::trash(pool, id).await.unwrap());
        }
        let result = provisional::Completion {
            transcript: Some(FINAL.into()),
            ..Default::default()
        };
        if published {
            assert!(
                provisional::complete(pool, WAV, id, &result, Some((WAV, 1.)), None)
                    .await
                    .unwrap()
            );
        }
        db.close().await;
        for _ in 0..2 {
            let db = start(&root).await;
            let pool = db.pool();
            let note = notes::get(pool, id).await.unwrap().unwrap();
            assert_eq!(note.content, "Édit åäö");
            assert_eq!(note.trashed_at.is_some(), trashed);
            assert_eq!(
                note.transcript.as_deref(),
                Some(if published { FINAL } else { LIVE })
            );
            let owner = if published {
                Owner::Attached(id)
            } else if trashed {
                Owner::Trashed(id)
            } else {
                Owner::Pending(id)
            };
            assert_eq!(
                ownership::snapshot(pool).await.unwrap().get(WAV),
                Some(&owner)
            );
            if published {
                assert!(
                    !provisional::complete(pool, WAV, id, &result, Some((WAV, 1.)), None)
                        .await
                        .unwrap()
                );
            }
            assert_eq!(
                counts(&db).await,
                (1, i64::from(published), i64::from(published))
            );
            if trashed {
                // A completion queued during Trash is durable but never runnable here.
                assert!(kw_notes_core::summary::claim(pool).await.unwrap().is_none());
            }
            assert_eq!(fs::read(root.path().join(WAV)).unwrap(), b"meeting");
            db.close().await;
        }
        if trashed && published {
            let db = start(&root).await;
            assert!(trash::restore(db.pool(), id).await.unwrap());
            assert_eq!(
                kw_notes_core::summary::claim(db.pool())
                    .await
                    .unwrap()
                    .unwrap()
                    .note_id,
                id
            );
            assert!(kw_notes_core::summary::claim(db.pool())
                .await
                .unwrap()
                .is_none());
            db.close().await;
        }
    }
}

#[tokio::test]
async fn interrupted_speaker_pass_never_replaces_the_transcript_or_runs_twice() {
    for published in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let db = start(&root).await;
        enable_summaries(&db).await;
        let pool = db.pool();
        let (id, _) = notes::create_with_recording(pool, &fixture(), WAV, 1., "fixture.wav")
            .await
            .unwrap();
        let mut connection = pool.acquire().await.unwrap();
        speaker_labels::enqueue_on(
            &mut connection,
            id,
            speaker_labels::Request {
                recognize: false,
                delete_recording: false,
            },
        )
        .await
        .unwrap();
        drop(connection);
        let job = speaker_labels::claim(pool).await.unwrap().unwrap();
        if published {
            speaker_labels::finish(pool, &job, LIVE, FINAL, None, &Default::default())
                .await
                .unwrap();
        }
        db.close().await;
        for _ in 0..2 {
            let db = start(&root).await;
            let pool = db.pool();
            let state = speaker_labels::state(pool, id).await.unwrap().unwrap();
            assert_eq!(
                state.status,
                if published {
                    "succeeded"
                } else {
                    "interrupted"
                }
            );
            assert!(speaker_labels::claim(pool).await.unwrap().is_none());
            assert!(
                speaker_labels::finish(pool, &job, LIVE, FINAL, None, &Default::default())
                    .await
                    .is_err()
            );
            let note = notes::get(pool, id).await.unwrap().unwrap();
            assert_eq!(
                note.transcript.as_deref(),
                Some(if published { FINAL } else { LIVE })
            );
            assert_eq!(counts(&db).await, (1, 1, 1));
            db.close().await;
        }
    }
}

#[tokio::test]
async fn recovery_keeps_the_last_generated_or_edited_summary_and_rejects_late_replies() {
    for stage in ["processing", "succeeded", "edited"] {
        let root = tempfile::tempdir().unwrap();
        let db = start(&root).await;
        enable_summaries(&db).await;
        let pool = db.pool();
        let id = notes::create(pool, &fixture()).await.unwrap();
        let job = summary::claim(pool).await.unwrap().unwrap();
        if stage != "processing" {
            summary::finish(pool, &job, "Summary", &[], &[], "sv")
                .await
                .unwrap();
        }
        if stage == "edited" {
            summary::edit_and_state(pool, id, 1, "Min sammanfattning")
                .await
                .unwrap();
        }
        db.close().await;
        for _ in 0..2 {
            let db = start(&root).await;
            let pool = db.pool();
            assert!(summary::claim(pool).await.unwrap().is_none());
            assert!(summary::finish(pool, &job, "Late result", &[], &[], "sv")
                .await
                .is_err());
            let state = summary::state(pool, id).await.unwrap();
            let expected = match stage {
                "processing" => {
                    assert_eq!(state.status.as_deref(), Some("interrupted"));
                    (None, 0)
                }
                "edited" => (Some("Min sammanfattning"), 2),
                _ => (Some("Summary"), 1),
            };
            assert_eq!((state.content.as_deref(), state.revision), expected);
            assert_eq!(state.edited, stage == "edited");
            assert_eq!(counts(&db).await, (1, 0, 1));
            db.close().await;
        }
    }
}
