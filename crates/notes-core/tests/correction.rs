//! A synthetic meeting heard in the wrong language. The original, manual
//! edits and retained audio must survive every step except explicit approval.
#![allow(clippy::unwrap_used)]
use kw_notes_core::{
    activity,
    correction::{self as jobs, Failure, Source},
    notes, speakers, summary, trash, Segment, TranscribedBy,
};
use kw_storage::Db;

const BEFORE: &str = r#"[{"text":"Friday was mistaken","speaker":"local:1","timestamp":0}]"#;
const HASH: &str = "synthetic recording digest";
fn rows() -> Vec<Segment> {
    vec![Segment {
        text: "Nästa möte blir på fredag.".into(),
        timestamp: Some(1.25),
        end_timestamp: Some(3.75),
        ..Segment::default()
    }]
}

async fn open(path: &std::path::Path) -> Db {
    let db = Db::open(path).await.unwrap();
    jobs::interrupt(db.pool()).await.unwrap();
    db
}

async fn setup(db: &Db) -> Source {
    let pool = db.pool();
    sqlx::query(
        "INSERT INTO notes(id,title,content,note_type,transcript,enhanced_content,transcribed_by)
         VALUES(1,'Test','Personal','meeting',?,'Hand edited summary',?)",
    )
    .bind(BEFORE)
    .bind(r#"{"provider":"remote","name":"Earlier captions","onThisComputer":false}"#)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO note_summary_meta(note_id,revision,edited,source_hash,source_transcript) VALUES(1,7,1,?,?)")
        .bind(summary::source_hash(BEFORE,None)).bind(BEFORE).execute(pool).await.unwrap();
    sqlx::raw_sql("INSERT INTO note_recordings(note_id,storage_key,duration_seconds) VALUES(1,'test.wav',10);
        INSERT INTO speaker_mappings(note_id,speaker_id,display_name) VALUES(1,'local:1','Johan');
        INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,expected_revision)
            VALUES(1,'processing','{}','stale',7);").execute(pool).await.unwrap();
    jobs::source(pool, 1).await.unwrap()
}

async fn begin(db: &Db, source: &Source, previous: Option<&str>) -> String {
    jobs::begin(db.pool(), 1, source, "sv", "base", previous)
        .await
        .unwrap()
}

async fn original(db: &Db) {
    let note = notes::get(db.pool(), 1).await.unwrap().unwrap();
    assert_eq!(note.transcript.as_deref(), Some(BEFORE));
    assert_eq!(
        note.enhanced_content.as_deref(),
        Some("Hand edited summary")
    );
}

#[tokio::test]
async fn stale_attempts_and_cancellation_cannot_publish_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    let db = open(&path).await;
    let source = setup(&db).await;
    let interrupted = begin(&db, &source, None).await;
    db.close().await;
    for _ in 0..2 {
        let db = open(&path).await;
        original(&db).await;
        let job = jobs::job(db.pool(), 1).await.unwrap().unwrap();
        assert_eq!(job.stage, "interrupted");
        assert_eq!(job.operation, interrupted);
        db.close().await;
    }
    let db = open(&path).await;
    let pool = db.pool();
    let (a, b) = tokio::join!(
        jobs::begin(pool, 1, &source, "sv", "base", Some(&interrupted)),
        jobs::begin(pool, 1, &source, "sv", "base", Some(&interrupted))
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let retry = a.or(b).unwrap();
    assert!(!jobs::complete(pool, &interrupted, HASH, &rows())
        .await
        .unwrap());
    assert_eq!(
        jobs::complete(pool, &retry, HASH, &[]).await,
        Err(Failure::Empty)
    );
    jobs::fail(pool, &retry, Failure::Empty).await.unwrap();
    let op = begin(&db, &source, Some(&retry)).await;
    jobs::cancel(pool, 1, &op).await.unwrap();
    assert!(!jobs::complete(pool, &op, HASH, &rows()).await.unwrap());
    let second = begin(&db, &source, Some(&op)).await;
    assert!(jobs::complete(pool, &second, HASH, &rows()).await.unwrap());
    jobs::cancel(pool, 1, &second).await.unwrap();
    assert!(jobs::review(pool, 1, &second, 0).await.is_err());
    original(&db).await;
    assert!(activity::list(pool)
        .await
        .unwrap()
        .iter()
        .all(|row| row.kind != activity::ActivityKind::Recognition));
}

#[tokio::test]
async fn review_is_durable_and_approval_preserves_new_personal_text_edited_summary_and_provenance()
{
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("test.db");
    let db = open(&path).await;
    let source = setup(&db).await;
    let op = begin(&db, &source, None).await;
    sqlx::query("UPDATE notes SET content='A newer personal note',title='Edited title' WHERE id=1")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(jobs::complete(db.pool(), &op, HASH, &rows()).await.unwrap());
    db.close().await;
    for _ in 0..2 {
        let db = open(&path).await;
        let review = jobs::review(db.pool(), 1, &op, 0).await.unwrap();
        assert_eq!(
            review.rows.first().unwrap().text,
            "Nästa möte blir på fredag."
        );
        assert!((review.rows.first().unwrap().start - 1.25).abs() < 0.0001);
        assert!(jobs::begin(db.pool(), 1, &source, "sv", "base", Some(&op))
            .await
            .is_err());
        assert!(notes::search(db.pool(), "fredag", 2)
            .await
            .unwrap()
            .is_empty());
        original(&db).await;
        db.close().await;
    }
    let db = open(&path).await;
    let pool = db.pool();
    assert!(jobs::accept(pool, 1, &op, &source, HASH, false)
        .await
        .is_err());
    assert!(jobs::accept(pool, 1, &op, &source, "different", true)
        .await
        .is_err());
    sqlx::raw_sql("CREATE TRIGGER full BEFORE UPDATE OF transcript ON notes BEGIN SELECT RAISE(ABORT,'synthetic disk full'); END;")
        .execute(pool).await.unwrap();
    assert!(jobs::accept(pool, 1, &op, &source, HASH, true)
        .await
        .is_err());
    original(&db).await;
    assert_eq!(jobs::job(pool, 1).await.unwrap().unwrap().stage, "ready");
    assert_eq!(
        summary::state(pool, 1).await.unwrap().status.as_deref(),
        Some("processing")
    );
    sqlx::query("DROP TRIGGER full")
        .execute(pool)
        .await
        .unwrap();
    jobs::accept(pool, 1, &op, &source, HASH, true)
        .await
        .unwrap();
    assert!(jobs::accept(pool, 1, &op, &source, HASH, true)
        .await
        .is_err());
    db.close().await;
    let db = open(&path).await;
    let pool = db.pool();
    let saved = notes::get(pool, 1).await.unwrap().unwrap();
    assert_eq!(saved.content, "A newer personal note");
    assert_eq!(saved.title, "Edited title");
    let provenance: TranscribedBy = serde_json::from_str(&saved.transcribed_by.unwrap()).unwrap();
    assert!(provenance.on_this_computer);
    assert_eq!(provenance.live_name.as_deref(), Some("Earlier captions"));
    let summary = summary::state(pool, 1).await.unwrap();
    assert!(summary.edited && summary.outdated);
    assert_eq!(summary.revision, 7);
    assert_eq!(summary.status.as_deref(), Some("cancelled"));
    assert_eq!(summary.content.as_deref(), Some("Hand edited summary"));
    assert!(speakers::mappings(pool, 1).await.unwrap().is_empty());
    assert_eq!(notes::search(pool, "fredag", 2).await.unwrap().len(), 1);
    assert!(notes::search(pool, "mistaken", 2).await.unwrap().is_empty());
    assert_eq!(
        jobs::job(pool, 1).await.unwrap().unwrap().stage,
        "succeeded"
    );
}

#[tokio::test]
async fn a_changed_original_or_renamed_speaker_invalidates_the_review_but_never_overwrites_the_edit(
) {
    let root = tempfile::tempdir().unwrap();
    let db = open(&root.path().join("test.db")).await;
    let pool = db.pool();
    let source = setup(&db).await;
    let op = begin(&db, &source, None).await;
    speakers::rename(pool, 1, "local:1", "Eva").await.unwrap();
    assert!(!jobs::complete(pool, &op, HASH, &rows()).await.unwrap());
    let next = begin(&db, &source, Some(&op)).await;
    assert!(jobs::complete(pool, &next, HASH, &rows()).await.unwrap());
    sqlx::query("UPDATE notes SET transcript='[]' WHERE id=1")
        .execute(pool)
        .await
        .unwrap();
    assert!(jobs::accept(pool, 1, &next, &source, HASH, true)
        .await
        .is_err());
    assert_eq!(
        jobs::job(pool, 1).await.unwrap().unwrap().reason.as_deref(),
        Some("changed")
    );
    assert_eq!(
        notes::get(pool, 1)
            .await
            .unwrap()
            .unwrap()
            .transcript
            .as_deref(),
        Some("[]")
    );
    assert!(!speakers::mappings(pool, 1).await.unwrap().is_empty());
}

#[tokio::test]
async fn trash_deleted_audio_or_queued_deletion_never_revives_a_candidate() {
    let root = tempfile::tempdir().unwrap();
    let db = open(&root.path().join("test.db")).await;
    let pool = db.pool();
    let source = setup(&db).await;
    let op = begin(&db, &source, None).await;
    trash::trash(pool, 1).await.unwrap();
    trash::restore(pool, 1).await.unwrap();
    assert!(!jobs::complete(pool, &op, HASH, &rows()).await.unwrap());
    let op = begin(&db, &source, None).await;
    assert!(jobs::complete(pool, &op, HASH, &rows()).await.unwrap());
    sqlx::query("INSERT INTO note_recording_state VALUES(1,'test.wav','delete-failed','fixture')")
        .execute(pool)
        .await
        .unwrap();
    assert!(jobs::job(pool, 1).await.unwrap().is_none());
    assert!(jobs::source(pool, 1).await.is_err());
    sqlx::raw_sql("DELETE FROM note_recording_state; DELETE FROM note_recordings;")
        .execute(pool)
        .await
        .unwrap();
    assert!(jobs::source(pool, 1).await.is_err());
    assert!(jobs::accept(pool, 1, &op, &source, HASH, true)
        .await
        .is_err());
    original(&db).await;
}

#[tokio::test]
async fn a_previously_requested_removal_needs_review_and_is_durable_only_on_success() {
    let root = tempfile::tempdir().unwrap();
    let db = open(&root.path().join("test.db")).await;
    let pool = db.pool();
    setup(&db).await;
    sqlx::query("INSERT INTO note_recording_state VALUES(1,'test.wav','kept-incomplete',NULL)")
        .execute(pool)
        .await
        .unwrap();
    let source = jobs::source(pool, 1).await.unwrap();
    assert!(source.delete_after);
    let op = begin(&db, &source, None).await;
    assert!(jobs::complete(pool, &op, HASH, &rows()).await.unwrap());
    assert!(jobs::accept(pool, 1, &op, &source, HASH, false)
        .await
        .is_err());
    assert!(jobs::source(pool, 1).await.is_ok());
    jobs::accept(pool, 1, &op, &source, HASH, true)
        .await
        .unwrap();
    assert!(jobs::source(pool, 1).await.is_err());
    let status: String =
        sqlx::query_scalar("SELECT status FROM note_recording_state WHERE note_id=1")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(status, "delete-pending");
}
