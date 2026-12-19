//! A read-only view over the owners' real queues. Never copy a transcript,
//! file path, error payload or audio into a second activity database.
use kw_storage::{jobs::INTERRUPTED_ERROR, StorageError};
use serde::Serialize;
use sqlx::SqlitePool;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Eq, PartialEq, sqlx::Type, Serialize, TS)]
#[sqlx(type_name = "TEXT", rename_all = "kebab-case")]
#[serde(rename_all = "kebab-case")]
pub enum ActivityKind {
    Import,
    Summary,
    Speakers,
    Meeting,
    Download,
    RecordingCleanup,
    Recognition,
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRecord {
    pub kind: ActivityKind,
    pub operation: String,
    pub stage: String,
    pub note_id: Option<i64>,
    pub title: Option<String>,
    pub destination: Option<String>,
    pub completed: Option<i64>,
    pub total: Option<i64>,
    pub updated_at: String,
}

/// List all active, failed and interrupted work, plus a bounded tail of
/// successful work. A retry consumes its predecessor, and deleting a result
/// removes its Open action. Import grants are intentionally never restored.
pub async fn list(pool: &SqlitePool) -> Result<Vec<ActivityRecord>, StorageError> {
    Ok(sqlx::query_as::<_, ActivityRecord>(r"
      WITH work(kind,operation,stage,note_id,title,destination,completed,total,updated_at) AS (
        SELECT 'import', i.id, CASE WHEN i.stage='failed' AND i.error=? THEN 'interrupted' ELSE i.stage END,
            n.id, n.title, NULL, NULL, NULL, i.updated_at
          FROM import_jobs i LEFT JOIN notes n ON n.id=i.note_id
          WHERE i.origin='desktop' AND i.stage<>'cancelled' AND n.trashed_at IS NULL
            AND (i.stage<>'succeeded' OR n.id IS NOT NULL)
            AND NOT EXISTS (SELECT 1 FROM import_jobs attempt WHERE attempt.retry_of=i.id)
        UNION ALL
        SELECT 'summary', j.note_id || '.' || j.generation, j.status, n.id, n.title,
            NULL, j.completed, j.total, j.created_at
          FROM note_summary_jobs j JOIN notes n ON j.note_id=n.id
          WHERE n.trashed_at IS NULL AND j.status<>'cancelled'
        UNION ALL
        SELECT 'speakers', j.note_id || '.' || j.generation, j.status, n.id, n.title,
            NULL,NULL,NULL,j.created_at
          FROM note_speaker_jobs j JOIN notes n ON j.note_id=n.id
          WHERE n.trashed_at IS NULL AND j.status<>'dismissed'
        UNION ALL
        SELECT 'meeting', CAST(n.id AS TEXT),'succeeded',n.id,n.title,NULL,NULL,NULL,n.created_at
          FROM notes n WHERE n.note_type='meeting' AND n.trashed_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM meeting_provisional_notes p WHERE p.note_id=n.id)
            AND NOT EXISTS (SELECT 1 FROM import_jobs im WHERE im.note_id=n.id)
        UNION ALL
        SELECT 'recording-cleanup',CAST(r.note_id AS TEXT),'failed',n.id,n.title,NULL,NULL,NULL,n.updated_at
          FROM note_recording_state r JOIN notes n ON n.id=r.note_id
          WHERE n.trashed_at IS NULL AND r.status='delete-failed'
        UNION ALL
        SELECT 'recognition',j.operation,j.stage,n.id,n.title,j.language,NULL,NULL,j.updated_at
          FROM note_recognition_jobs j JOIN notes n ON n.id=j.note_id
          WHERE n.trashed_at IS NULL AND j.stage<>'cancelled'
        UNION ALL
        SELECT 'download',operation_id,stage,NULL,asset_id,kind,NULL,NULL,updated_at
          FROM activity_downloads
      ), recent AS (
         SELECT * FROM work WHERE stage='succeeded' ORDER BY updated_at DESC, kind, operation DESC LIMIT 40
      )
      SELECT kind,operation,stage,note_id,substr(title,1,160) title,destination,completed,total,updated_at
        FROM (SELECT * FROM work WHERE stage <> 'succeeded' UNION ALL SELECT * FROM recent)
        ORDER BY stage='succeeded', updated_at DESC, kind, operation DESC
    ").bind(INTERRUPTED_ERROR).fetch_all(pool).await?)
}
