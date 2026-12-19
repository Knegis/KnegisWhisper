//! Integration coverage for durable Activity rows. The list is the production
//! query, and playback artifacts are never replayed on startup.
#![allow(clippy::unwrap_used)]
use kw_notes_core::{
    activity::{list, ActivityKind},
    notes, summary, trash, NewNote,
};
use kw_storage::{
    activity::{self, begin_download, finish_download},
    jobs, Db,
};

async fn open(path: &std::path::Path) -> Db {
    let db = Db::open(path).await.unwrap();
    let pool = db.pool();
    jobs::interrupt_unfinished(pool).await.unwrap();
    activity::interrupt_downloads(pool).await.unwrap();
    summary::recover(pool).await.unwrap();
    db
}

#[tokio::test]
async fn restarted_download_never_starts_automatically_and_old_results_cannot_finish_the_retry() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("activity.db");
    let db = open(&path).await;
    for kind in ["speech", "text", "speakers", "voices", "search", "media"] {
        assert!(begin_download(db.pool(), kind, "fixture", kind)
            .await
            .unwrap());
        assert!(!begin_download(db.pool(), kind, "fixture", "duplicate")
            .await
            .unwrap());
    }
    db.close().await;
    for _ in 0..2 {
        let db = open(&path).await;
        let receipts = list(db.pool()).await.unwrap();
        assert_eq!(receipts.len(), 6);
        assert!(receipts.iter().all(|d| d.stage == "interrupted"));
        db.close().await;
    }
    let db = open(&path).await;
    assert!(begin_download(db.pool(), "speech", "fixture", "retry")
        .await
        .unwrap());
    finish_download(db.pool(), "speech", true).await.unwrap();
    let receipt = list(db.pool())
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.destination.as_deref() == Some("speech"))
        .unwrap();
    assert_eq!(receipt.stage, "running");
    finish_download(db.pool(), "retry", true).await.unwrap();
    db.close().await;
    let db = open(&path).await;
    assert_eq!(
        list(db.pool())
            .await
            .unwrap()
            .iter()
            .filter(|d| d.stage == "succeeded")
            .count(),
        1
    );
}

#[tokio::test]
async fn restarting_and_retrying_an_import_has_exactly_one_successor_and_no_deleted_output() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("profile.db");
    let db = open(&path).await;
    jobs::create_desktop(db.pool(), "initial").await.unwrap();
    jobs::stage(db.pool(), "initial", "transcribing", None)
        .await
        .unwrap();
    jobs::create(db.pool(), "external").await.unwrap();
    db.close().await;
    for _ in 0..2 {
        let db = open(&path).await;
        let items = list(db.pool()).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items.first().unwrap().stage, "interrupted");
        db.close().await;
    }
    let db = open(&path).await;
    let pool = db.pool();
    assert!(jobs::create_attempt(pool, "forbidden", Some("external"))
        .await
        .is_err());
    let (a, b) = tokio::join!(
        jobs::create_attempt(pool, "a", Some("initial")),
        jobs::create_attempt(pool, "b", Some("initial"))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let winner = if a.is_ok() { "a" } else { "b" };
    assert_eq!(list(pool).await.unwrap().len(), 1);
    let id = notes::create(
        pool,
        &NewNote {
            title: "Completed import".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    sqlx::query("UPDATE import_jobs SET note_id=?,stage='succeeded' WHERE id=?")
        .bind(id)
        .bind(winner)
        .execute(pool)
        .await
        .unwrap();
    db.close().await;
    let db = open(&path).await;
    let pool = db.pool();
    let items = list(pool).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items.first().unwrap().note_id, Some(id));
    assert!(jobs::create_attempt(pool, "stale", Some("initial"))
        .await
        .is_err());
    assert!(jobs::create_attempt(pool, "other", Some(winner))
        .await
        .is_err());
    trash::trash(pool, id).await.unwrap();
    assert!(list(pool).await.unwrap().is_empty());
    sqlx::query("DELETE FROM notes WHERE id=?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    assert!(list(pool).await.unwrap().is_empty());
    assert!(jobs::create_attempt(pool, "stale2", Some("initial"))
        .await
        .is_err());
}

#[tokio::test]
async fn interrupted_summary_and_pending_meeting_keep_their_owners_after_reopening() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("profile.db");
    let db = open(&path).await;
    sqlx::raw_sql("INSERT INTO notes(id,note_type,title,content) VALUES
         (1,'meeting','Saved','secret body'),(2,'meeting','Unfinished','hidden draft');
         INSERT INTO meeting_provisional_notes(storage_key,note_id) VALUES('pending.wav',2);
         INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,expected_revision,completed,total)
             VALUES(1,'processing','{}','hidden transcript',0,1,3)").execute(db.pool()).await.unwrap();
    db.close().await;
    for _ in 0..2 {
        let db = open(&path).await;
        let items = list(db.pool()).await.unwrap();
        assert_eq!(items.len(), 2);
        let saved = items
            .iter()
            .find(|r| r.kind == ActivityKind::Meeting)
            .unwrap();
        assert_eq!(saved.note_id, Some(1));
        let job = items
            .iter()
            .find(|r| r.kind == ActivityKind::Summary)
            .unwrap();
        assert_eq!((job.completed, job.total), (Some(1), Some(3)));
        assert_eq!(job.stage, "interrupted");
        let text = serde_json::to_string(&items).unwrap();
        assert!(!text.contains("secret") && !text.contains("hidden"));
        db.close().await;
    }
}
