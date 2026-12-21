//! Recognition is a separate, local candidate until a specific operation is
//! approved. No personal notes, settings, credentials or filenames from the
//! renderer are used to reconstruct a job at startup.
use crate::{
    note_error::NoteError,
    transcript_page::{MAX_RAW_BYTES, MAX_ROWS, PAGE_BYTES},
    Segment, TranscribedBy,
};
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};
use ts_rs::TS;

const STALE: &str = "This review is no longer current. Refresh to see the latest result.";
const SAVING: &str = "Could not save the transcription state. Refresh and try again.";
const READING: &str = "Could not read the transcription state. Refresh and try again.";
const DELETING: &str = "This recording is marked for deletion. Review its status in Replay.";
const LABELS: &str = "Wait for speaker labels to finish or dismiss them before re-transcribing.";

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RecognitionJob {
    pub operation: String,
    pub stage: String,
    pub model: String,
    pub language: String,
    pub reason: Option<String>,
    pub delete_after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub key: String,
    pub delete_after: bool,
}

#[derive(sqlx::FromRow)]
struct Eligibility {
    key: Option<String>,
    state: Option<String>,
    pending: bool,
    label_status: Option<String>,
    remove_after_labels: bool,
}

async fn inspect(db: &mut SqliteConnection, note: i64) -> Result<Source, NoteError> {
    let source = sqlx::query_as::<_, Eligibility>(
        "SELECT r.storage_key AS key, s.status AS state, p.note_id IS NOT NULL AS pending,
           j.status AS label_status, COALESCE(j.delete_recording,0) AS remove_after_labels
         FROM notes n LEFT JOIN note_recordings r ON n.id=r.note_id
         LEFT JOIN note_recording_state s ON n.id=s.note_id
         LEFT JOIN note_speaker_jobs j ON n.id=j.note_id
         LEFT JOIN meeting_provisional_notes p ON n.id=p.note_id
         WHERE n.id=? AND n.note_type='meeting' AND n.trashed_at IS NULL",
    )
    .bind(note)
    .fetch_optional(db)
    .await
    .map_err(NoteError::during(READING))?
    .ok_or("Select a saved meeting outside Trash.")?;
    if source.pending {
        return Err("Recover the interrupted recording in Activity first.".into());
    }
    if source.state.as_deref() == Some("deleted") {
        return Err(
            "The original recording was deleted. Speech recognition needs the audio.".into(),
        );
    }
    if matches!(
        source.state.as_deref(),
        Some("delete-pending" | "delete-failed")
    ) || source.remove_after_labels
    {
        return Err(DELETING.into());
    }
    if matches!(
        source.label_status.as_deref(),
        Some("queued" | "processing")
    ) {
        return Err(LABELS.into());
    }
    let key = source
        .key
        .ok_or("There is no recording attached to this meeting.")?;
    Ok(Source {
        key,
        delete_after: matches!(
            source.state.as_deref(),
            Some("kept-incomplete" | "kept-untranscribed")
        ),
    })
}

pub async fn source(pool: &SqlitePool, note: i64) -> Result<Source, NoteError> {
    let mut db = pool.acquire().await.map_err(NoteError::during(READING))?;
    inspect(&mut db, note).await
}

pub async fn job(pool: &SqlitePool, note: i64) -> Result<Option<RecognitionJob>, NoteError> {
    sqlx::query_as::<_,RecognitionJob>("SELECT operation,stage,model,language,reason,delete_after
        FROM note_recognition_jobs r JOIN notes n ON n.id=r.note_id WHERE r.note_id=? AND n.trashed_at IS NULL")
        .bind(note).fetch_optional(pool).await.map_err(NoteError::during(READING))
}

/// The previous operation is the one shown to the person starting or
/// retrying. Even if the worker has already finished, two clicks on one
/// action cannot replace an unreviewed candidate or start a second job.
pub async fn begin(
    pool: &SqlitePool,
    note: i64,
    source: &Source,
    language: &str,
    model: &str,
    previous: Option<&str>,
) -> Result<String, NoteError> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(NoteError::during(SAVING))?;
    if &inspect(&mut tx, note).await? != source {
        return Err(NoteError::Conflict(STALE));
    }
    let current: Option<(String, String)> =
        sqlx::query_as("SELECT operation,stage FROM note_recognition_jobs WHERE note_id=?")
            .bind(note)
            .fetch_optional(&mut *tx)
            .await
            .map_err(NoteError::during(READING))?;
    if current.as_ref().map(|(op, _)| op.as_str()) != previous
        || current.is_some_and(|(_, stage)| matches!(stage.as_str(), "processing" | "ready"))
    {
        return Err(NoteError::Conflict(STALE));
    }
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM note_recognition_jobs WHERE stage='processing')",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(NoteError::during(READING))?;
    if busy {
        return Err("Another meeting is being re-transcribed. Check Activity.".into());
    }
    let operation = uuid::Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO note_recognition_jobs(note_id,operation,stage,storage_key,model,language,delete_after)
        VALUES(?,?,'processing',?,?,?,?) ON CONFLICT(note_id) DO UPDATE SET
          stage='processing',operation=excluded.operation,storage_key=excluded.storage_key,model=excluded.model,
          language=excluded.language,delete_after=excluded.delete_after,reason=NULL,candidate=NULL,audio_hash=NULL,updated_at=CURRENT_TIMESTAMP")
        .bind(note).bind(&operation).bind(&source.key).bind(model).bind(language).bind(source.delete_after)
        .execute(&mut *tx).await.map_err(NoteError::during(SAVING))?;
    tx.commit().await.map_err(NoteError::during(SAVING))?;
    Ok(operation)
}

pub async fn interrupt(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE note_recognition_jobs SET stage='interrupted',updated_at=CURRENT_TIMESTAMP WHERE stage='processing'")
        .execute(pool).await?;
    Ok(())
}

pub async fn running(pool: &SqlitePool, operation: &str) -> Result<bool, NoteError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM note_recognition_jobs WHERE operation=? AND stage='processing')")
        .bind(operation).fetch_one(pool).await.map_err(NoteError::during(READING))
}

pub async fn cancel(pool: &SqlitePool, note: i64, operation: &str) -> Result<(), NoteError> {
    let write = sqlx::query("UPDATE note_recognition_jobs SET stage='cancelled',candidate=NULL,audio_hash=NULL,
        updated_at=CURRENT_TIMESTAMP WHERE note_id=? AND operation=? AND stage IN ('processing','ready','interrupted','failed')")
        .bind(note).bind(operation).execute(pool).await.map_err(NoteError::during(SAVING))?;
    if write.rows_affected() == 0 {
        return Err(NoteError::Conflict(STALE));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Empty,
    TooLarge,
    Recording,
    Model,
    Processing,
    Invalid,
    Changed,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::TooLarge => "too-large",
            Self::Recording => "recording",
            Self::Model => "model",
            Self::Processing => "processing",
            Self::Invalid => "invalid",
            Self::Changed => "changed",
        }
    }
}

/// Persist only a known reason, never an engine response (which might
/// contain speech), a local path, or a request body.
pub async fn fail(pool: &SqlitePool, operation: &str, why: Failure) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE note_recognition_jobs SET stage='failed',reason=?,updated_at=CURRENT_TIMESTAMP
        WHERE operation=? AND stage='processing'",
    )
    .bind(why.code())
    .bind(operation)
    .execute(pool)
    .await?;
    Ok(())
}

fn encode(rows: &[Segment]) -> Result<String, Failure> {
    if !rows.iter().any(|row| !row.text.trim().is_empty()) {
        return Err(Failure::Empty);
    }
    if rows.len() > MAX_ROWS {
        return Err(Failure::TooLarge);
    }
    let mut previous = 0.0;
    for row in rows {
        let start = row.timestamp.ok_or(Failure::Invalid)?;
        if !start.is_finite()
            || start < previous
            || row
                .end_timestamp
                .is_some_and(|end| !end.is_finite() || end < start)
        {
            return Err(Failure::Invalid);
        }
        if serde_json::to_vec(row).map_err(|_| Failure::Invalid)?.len() > PAGE_BYTES {
            return Err(Failure::TooLarge);
        }
        previous = start;
    }
    let encoded = serde_json::to_string(rows).map_err(|_| Failure::Invalid)?;
    if encoded.len() > MAX_RAW_BYTES {
        return Err(Failure::TooLarge);
    }
    Ok(encoded)
}

/// A late answer from a cancelled worker is harmless. Only a live, unchanged
/// operation can obtain a candidate. The original stays in the notes table.
pub async fn complete(
    pool: &SqlitePool,
    operation: &str,
    hash: &str,
    rows: &[Segment],
) -> Result<bool, Failure> {
    let encoded = encode(rows)?;
    let saved = sqlx::query("UPDATE note_recognition_jobs SET stage='ready',candidate=?,audio_hash=?,updated_at=CURRENT_TIMESTAMP
        WHERE operation=? AND stage='processing'")
        .bind(encoded).bind(hash).bind(operation).execute(pool).await.map_err(|_|Failure::Processing)?;
    Ok(saved.rows_affected() == 1)
}

#[derive(Debug, Serialize, TS, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLine {
    pub start: f64,
    pub text: String,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReviewPage {
    pub rows: Vec<ReviewLine>,
    pub total: i64,
}

/// The review surface sees only the requested page. It never sends edited
/// text back for acceptance or holds an unbounded copy in the renderer.
pub async fn review(
    pool: &SqlitePool,
    note: i64,
    operation: &str,
    offset: u32,
) -> Result<ReviewPage, NoteError> {
    let mut tx = pool.begin().await.map_err(NoteError::during(READING))?;
    let total: i64 = sqlx::query_scalar(
        "SELECT json_array_length(candidate) FROM note_recognition_jobs
        WHERE note_id=? AND operation=? AND stage='ready'",
    )
    .bind(note)
    .bind(operation)
    .fetch_optional(&mut *tx)
    .await
    .map_err(NoteError::during(READING))?
    .ok_or(NoteError::Conflict(STALE))?;
    if i64::from(offset) >= total {
        return Err(NoteError::Conflict(STALE));
    }
    let rows=sqlx::query_as::<_,ReviewLine>("SELECT CAST(json_extract(s.value,'$.timestamp') AS REAL) AS start,
        json_extract(s.value,'$.text') AS text FROM note_recognition_jobs j,json_each(j.candidate) s
        WHERE j.note_id=? AND j.operation=? AND j.stage='ready' AND s.key>=? ORDER BY s.key LIMIT 20")
        .bind(note).bind(operation).bind(offset).fetch_all(&mut *tx).await.map_err(NoteError::during(READING))?;
    tx.commit().await.map_err(NoteError::during(READING))?;
    Ok(ReviewPage { rows, total })
}

pub async fn candidate_hash(
    pool: &SqlitePool,
    note: i64,
    operation: &str,
) -> Result<String, NoteError> {
    sqlx::query_scalar("SELECT audio_hash FROM note_recognition_jobs WHERE note_id=? AND operation=? AND stage='ready'")
        .bind(note).bind(operation).fetch_optional(pool).await.map_err(NoteError::during(READING))?.ok_or(NoteError::Conflict(STALE))
}

fn provenance(previous: Option<&str>) -> Option<String> {
    let earlier = previous.and_then(|value| serde_json::from_str::<TranscribedBy>(value).ok());
    let live_name = earlier.and_then(|by| {
        by.live_name
            .or_else(|| (!by.on_this_computer).then_some(by.name))
    });
    TranscribedBy {
        provider: "local".into(),
        name: "this computer".into(),
        on_this_computer: true,
        live_name,
    }
    .to_json()
}

/// Take the write lock before reading either version. All dependent work is
/// fenced in this transaction. Personal text, participants, summary (including
/// edits), and the previous summary's source snapshot remain intact.
pub async fn accept(
    pool: &SqlitePool,
    note: i64,
    operation: &str,
    source: &Source,
    hash: &str,
    confirmed: bool,
) -> Result<(), NoteError> {
    if !confirmed {
        return Err("Confirm replacement of the transcript and its speaker labels first.".into());
    }
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(NoteError::during(SAVING))?;
    if &inspect(&mut tx, note).await? != source {
        return Err(NoteError::Conflict(STALE));
    }
    let (candidate, previous):(String,Option<String>)=sqlx::query_as(
        "SELECT j.candidate,n.transcribed_by FROM note_recognition_jobs j JOIN notes n ON j.note_id=n.id
         WHERE j.note_id=? AND j.operation=? AND j.stage='ready' AND j.storage_key=? AND j.audio_hash=? AND j.delete_after=?")
        .bind(note).bind(operation).bind(&source.key).bind(hash).bind(source.delete_after)
        .fetch_optional(&mut *tx).await.map_err(NoteError::during(READING))?.ok_or(NoteError::Conflict(STALE))?;
    // The trigger that invalidates a concurrent edit must not invalidate our
    // own write. A subsequent error rolls this change back with everything else.
    sqlx::query("UPDATE note_recognition_jobs SET stage='succeeded',candidate=NULL,audio_hash=NULL,updated_at=CURRENT_TIMESTAMP WHERE operation=?")
        .bind(operation).execute(&mut *tx).await.map_err(NoteError::during(SAVING))?;
    sqlx::query("UPDATE note_summary_jobs SET generation=generation+1,status='cancelled',error=NULL,chunks_json='{}' WHERE note_id=?")
        .bind(note).execute(&mut *tx).await.map_err(NoteError::during(SAVING))?;
    sqlx::query("UPDATE note_speaker_jobs SET generation=generation+1,status='dismissed',error=NULL WHERE note_id=?")
        .bind(note).execute(&mut *tx).await.map_err(NoteError::during(SAVING))?;
    sqlx::query(
        "UPDATE notes SET transcript=?,transcribed_by=?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
    )
    .bind(candidate)
    .bind(provenance(previous.as_deref()))
    .bind(note)
    .execute(&mut *tx)
    .await
    .map_err(NoteError::during(SAVING))?;
    // Speaker numbers have no identity across recognition runs. A new
    // 'speaker 1' must not inherit a previous label, override or voice sample.
    // Saved voice profiles are independent of this note.
    for table in [
        "speaker_mappings",
        "speaker_manual_overrides",
        "known_voice_enrollments",
        "note_voice_sources",
        "note_speaker_embeddings",
    ] {
        sqlx::query(&format!("DELETE FROM {table} WHERE note_id=?"))
            .bind(note)
            .execute(&mut *tx)
            .await
            .map_err(NoteError::during(SAVING))?;
    }
    if source.delete_after {
        let intent = sqlx::query(
            "UPDATE note_recording_state SET status='delete-pending',last_error=NULL
          WHERE note_id=? AND storage_key=? AND status IN ('kept-incomplete','kept-untranscribed')",
        )
        .bind(note)
        .bind(&source.key)
        .execute(&mut *tx)
        .await
        .map_err(NoteError::during(SAVING))?;
        if intent.rows_affected() != 1 {
            return Err(NoteError::Conflict(STALE));
        }
    }
    tx.commit().await.map_err(NoteError::during(SAVING))?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stale_review_and_an_unreachable_database_are_different_errors() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let pool = db.pool();

        let stale = cancel(pool, 1, "gone").await.unwrap_err();
        assert!(matches!(stale, NoteError::Conflict(STALE)), "{stale:?}");
        let refused = source(pool, 1).await.unwrap_err();
        assert!(matches!(refused, NoteError::Rejected(_)), "{refused:?}");

        pool.close().await;
        let failed = cancel(pool, 1, "gone").await.unwrap_err();
        assert!(matches!(failed, NoteError::During { .. }), "{failed:?}");
        assert_eq!(failed.to_string(), SAVING);
    }
}
