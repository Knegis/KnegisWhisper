//! Notes and folders.
//!
//! Full-text search goes through the FTS5 index the storage
//! crate builds, and the query it receives is **escaped rather than passed
//! through**. That is the one thing here worth reading carefully: FTS5 has its
//! own query syntax, so an unescaped search for `C++ (draft)` is a syntax error
//! rather than a search, and a search for `NEAR` matches nothing. Users type
//! prose, not query expressions.

use kw_storage::StorageError;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use ts_rs::TS;

use crate::transcript::{self, NoteMeta};

/// A note, as listed.
#[derive(Debug, Clone, FromRow, Serialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: i64,
    pub title: String,
    pub content: String,
    pub recording_details: Option<String>,
    pub note_type: String,
    pub enhanced_content: Option<String>,
    pub folder_id: Option<i64>,
    pub transcript: Option<String>,
    pub participants: Option<String>,
    pub audio_duration_seconds: Option<f64>,
    /// Where the transcript was made: a [`TranscribedBy`] as JSON, kept raw
    /// and read leniently, as `participants` is (KNEG-368). `None` when it was
    /// never recorded -- notes from before then, typed notes, and OpenWhispr
    /// and shared-folder imports.
    pub transcribed_by: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// When the note was moved to Trash (KNEG-401), `None` while it is not in
    /// it. A note in Trash is the same row with this set: it keeps its
    /// recording, its search index rows and its people, and every list,
    /// search and count leaves it out until it is restored. Only [`get`]
    /// returns it, so the screen can say it is in Trash.
    pub trashed_at: Option<String>,
}

/// Lightweight desktop library entry. Large note bodies stay in `get`.
#[derive(Debug, Clone, FromRow, Serialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct NoteListItem {
    pub id: i64,
    pub title: String,
    pub note_type: String,
    pub folder_id: Option<i64>,
    pub participants: Option<String>,
    pub audio_duration_seconds: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub trashed_at: Option<String>,
    /// A stored nonblank transcript; the full reader validates its contents.
    pub has_transcript: bool,
}

pub(crate) const LIST_COLUMNS: &str = "id, title, note_type, folder_id, participants, audio_duration_seconds, created_at, updated_at, trashed_at, (transcript IS NOT NULL AND length(trim(transcript, char(9,10,11,12,13,32))) > 0) AS has_transcript";

/// One metadata entry, including Trash so the editor can stop writing to it.
pub async fn get_summary(pool: &SqlitePool, id: i64) -> Result<Option<NoteListItem>, StorageError> {
    Ok(
        sqlx::query_as(&format!("SELECT {LIST_COLUMNS} FROM notes WHERE id = ?"))
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// Desktop library projection, with the full list's ordering and filters.
pub async fn list_summaries(
    pool: &SqlitePool,
    note_type: Option<&str>,
    folder_id: Option<i64>,
    limit: i64,
) -> Result<Vec<NoteListItem>, StorageError> {
    let mut sql = format!("SELECT {LIST_COLUMNS} FROM notes WHERE trashed_at IS NULL");
    if note_type.is_some() {
        sql.push_str(" AND note_type = ?");
    }
    if folder_id.is_some() {
        sql.push_str(" AND folder_id = ?");
    }
    sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
    let mut query = sqlx::query_as(&sql);
    if let Some(kind) = note_type {
        query = query.bind(kind);
    }
    if let Some(folder) = folder_id {
        query = query.bind(folder);
    }
    Ok(query.bind(limit.clamp(1, 500)).fetch_all(pool).await?)
}

/// The newest notes in no folder, for the library's "not in a folder" list
/// when it holds more than the newest hundred overall (KNEG-601).
pub async fn list_unfiled_summaries(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<NoteListItem>, StorageError> {
    Ok(sqlx::query_as(&format!(
        "SELECT {LIST_COLUMNS} FROM notes WHERE trashed_at IS NULL AND folder_id IS NULL \
         ORDER BY updated_at DESC, id DESC LIMIT ?"
    ))
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?)
}

/// How many notes the library holds outside Trash: in all, in no folder, and
/// in each folder that has any (KNEG-601).
///
/// The library loads only the newest notes, so a folder's count taken from
/// what was loaded reads 0 for a folder whose notes are all older.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct NoteCounts {
    pub total: i64,
    pub unfiled: i64,
    pub folders: Vec<FolderCount>,
}

/// The notes outside Trash in one folder.
#[derive(Debug, Clone, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct FolderCount {
    pub folder_id: i64,
    pub count: i64,
}

/// See [`NoteCounts`].
pub async fn counts(pool: &SqlitePool) -> Result<NoteCounts, StorageError> {
    let rows: Vec<(Option<i64>, i64)> = sqlx::query_as(
        "SELECT folder_id, COUNT(*) FROM notes WHERE trashed_at IS NULL \
         GROUP BY folder_id ORDER BY folder_id",
    )
    .fetch_all(pool)
    .await?;
    let mut counts = NoteCounts {
        total: 0,
        unfiled: 0,
        folders: Vec::new(),
    };
    for (folder, count) in rows {
        counts.total += count;
        match folder {
            None => counts.unfiled = count,
            Some(folder_id) => counts.folders.push(FolderCount { folder_id, count }),
        }
    }
    Ok(counts)
}

/// Where a note's transcript was made, as `Note::transcribed_by` stores it.
///
/// `provider` is the id the route reported (`local`, a registry id, a live
/// meeting provider's id, `self-hosted` or `custom`); `name` is what a person
/// reads. `live_name` is a meeting's live-caption provider when the saved
/// transcript was made on this computer and the captions were not.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranscribedBy {
    pub provider: String,
    pub name: String,
    pub on_this_computer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_name: Option<String>,
}

impl TranscribedBy {
    /// The JSON `Note::transcribed_by` holds.
    #[must_use]
    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }
}

/// A folder.
#[derive(Debug, Clone, FromRow, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: i64,
    pub name: String,
    pub is_default: bool,
    pub sort_order: i64,
}

/// A new note.
#[derive(Debug, Clone, Default)]
pub struct NewNote {
    pub title: String,
    pub content: String,
    pub recording_details: Option<String>,
    pub note_type: Option<String>,
    pub folder_id: Option<i64>,
    pub transcript: Option<String>,
    pub participants: Option<String>,
    /// Snapshot identity, without a foreign key into the replaceable calendar cache.
    pub calendar_event_id: Option<String>,
    pub audio_duration_seconds: Option<f64>,
    /// [`TranscribedBy`] as JSON, for a note saved with a transcript.
    pub transcribed_by: Option<String>,
}

/// Create a note, returning its id.
pub async fn create(pool: &SqlitePool, note: &NewNote) -> Result<i64, StorageError> {
    let mut tx = pool.begin().await?;
    let id = create_on(&mut *tx, note).await?;
    crate::summary::enqueue_automatic(&mut tx, id).await?;
    tx.commit().await?;
    Ok(id)
}

/// Save a meeting, its optional recording, and recognition results atomically.
///
/// With `speakers`, the note's speaker labels are queued in the same
/// transaction and its automatic summary is not: the summary waits for the
/// labels (`crate::speaker_labels`).
pub async fn create_with_voices(
    pool: &SqlitePool,
    note: &NewNote,
    recording: Option<(&str, f64)>,
    samples: &crate::known_voices::Analysis,
    speakers: Option<crate::speaker_labels::Request>,
) -> Result<i64, StorageError> {
    create_with_voices_policy(
        pool,
        note,
        recording,
        samples,
        crate::known_voices::active_policy(),
        speakers,
    )
    .await
}

async fn create_with_voices_policy(
    pool: &SqlitePool,
    note: &NewNote,
    recording: Option<(&str, f64)>,
    samples: &crate::known_voices::Analysis,
    policy: Option<crate::known_voices::Policy>,
    speakers: Option<crate::speaker_labels::Request>,
) -> Result<i64, StorageError> {
    let mut tx = pool.begin().await?;
    let id = create_on(&mut *tx, note).await?;
    match speakers {
        Some(request) => crate::speaker_labels::enqueue_on(&mut tx, id, request).await?,
        None => crate::summary::enqueue_automatic(&mut tx, id).await?,
    }
    if let Some((key, duration)) = recording {
        crate::recordings::attach_on(&mut *tx, id, key, Some(duration), None).await?;
    }
    if let Some(policy) = policy {
        persist_voices(&mut tx, id, samples, policy).await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Save recognition results inside a note's transaction. A failure costs
/// only them: the note says so and keeps its speaker labels.
pub(crate) async fn persist_voices(
    tx: &mut sqlx::SqliteConnection,
    id: i64,
    samples: &crate::known_voices::Analysis,
    policy: crate::known_voices::Policy,
) -> Result<(), StorageError> {
    sqlx::query("SAVEPOINT voice_results")
        .execute(&mut *tx)
        .await?;
    if let Err(error) = crate::known_voices::persist(&mut *tx, id, samples, policy).await {
        sqlx::query("ROLLBACK TO voice_results")
            .execute(&mut *tx)
            .await?;
        tracing::warn!(%error, "voice results could not be saved");
        sqlx::query("UPDATE notes SET recording_details=COALESCE(recording_details,'') || ' Known voices could not be saved; speaker labels were preserved.' WHERE id=?").bind(id).execute(&mut *tx).await?;
    }
    sqlx::query("RELEASE voice_results")
        .execute(&mut *tx)
        .await?;
    Ok(())
}

pub(crate) async fn create_on<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    pool: E,
    note: &NewNote,
) -> Result<i64, StorageError> {
    let title = if note.title.trim().is_empty() {
        "Untitled Note".to_owned()
    } else {
        note.title.clone()
    };

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO notes
            (title, content, note_type, folder_id, transcript, participants,
             audio_duration_seconds, recording_details, transcribed_by, calendar_event_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         RETURNING id",
    )
    .bind(&title)
    .bind(&note.content)
    .bind(note.note_type.as_deref().unwrap_or("personal"))
    .bind(note.folder_id)
    .bind(&note.transcript)
    .bind(&note.participants)
    .bind(note.audio_duration_seconds)
    .bind(&note.recording_details)
    .bind(&note.transcribed_by)
    .bind(&note.calendar_event_id)
    .fetch_one(pool)
    .await?;

    Ok(id)
}

/// An imported note and recording become visible together.
pub async fn create_with_recording(
    pool: &SqlitePool,
    note: &NewNote,
    key: &str,
    duration: f64,
    original: &str,
) -> Result<(i64, crate::recordings::NoteRecording), StorageError> {
    create_with_recording_job(pool, note, key, duration, original, None).await
}

/// Save a recovered meeting and its application-owned WAV in one transaction.
/// A failed attachment must not leave a second, unattached note on retry.
pub async fn create_meeting_with_recording(
    pool: &SqlitePool,
    note: &NewNote,
    key: &str,
    duration: f64,
) -> Result<(i64, crate::recordings::NoteRecording), StorageError> {
    create_with_recording_on(pool, note, key, duration, None, None).await
}

/// A completed import and its durable job reference commit together.
pub async fn create_with_recording_job(
    pool: &SqlitePool,
    note: &NewNote,
    key: &str,
    duration: f64,
    original: &str,
    job: Option<&str>,
) -> Result<(i64, crate::recordings::NoteRecording), StorageError> {
    create_with_recording_on(pool, note, key, duration, Some(original), job).await
}

async fn create_with_recording_on(
    pool: &SqlitePool,
    note: &NewNote,
    key: &str,
    duration: f64,
    original: Option<&str>,
    job: Option<&str>,
) -> Result<(i64, crate::recordings::NoteRecording), StorageError> {
    let mut tx = pool.begin().await?;
    let id = create_on(&mut *tx, note).await?;
    crate::summary::enqueue_automatic(&mut tx, id).await?;
    let recording =
        crate::recordings::attach_on(&mut *tx, id, key, Some(duration), original).await?;
    if let Some(job) = job {
        let changed = sqlx::query("UPDATE import_jobs SET stage = 'succeeded', note_id = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND stage = 'saving'")
            .bind(id).bind(job).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(StorageError::Sqlx(sqlx::Error::RowNotFound));
        }
    }
    tx.commit().await?;
    Ok((id, recording))
}

/// Every column `Note` is read from. Crate-wide, so every reader of a whole
/// note -- `sharing::capture` too -- follows a column added here instead of
/// failing to decode it.
pub(crate) const COLUMNS: &str =
    "id, title, content, recording_details, note_type, enhanced_content, folder_id, transcript, \
                       participants, audio_duration_seconds, transcribed_by, created_at, updated_at, \
                       trashed_at";

/// One note by id.
pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<Note>, StorageError> {
    let sql = format!("SELECT {COLUMNS} FROM notes WHERE id = ?");
    Ok(sqlx::query_as::<_, Note>(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// The editor loads transcript rows through the paged reader. This projection
/// keeps even very old oversized transcripts out of its first IPC response.
#[derive(Debug, Serialize, FromRow, TS)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceNote {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub note: Note,
    pub has_transcript: bool,
}

pub async fn workspace_note(
    pool: &SqlitePool,
    id: i64,
) -> Result<Option<WorkspaceNote>, StorageError> {
    let columns = COLUMNS.replace(", transcript,", ", NULL AS transcript,");
    let sql = format!(
        "SELECT {columns},
        CASE WHEN octet_length(transcript) > ? THEN 1
             WHEN json_valid(transcript) THEN json_array_length(transcript) > 0
             ELSE 0 END AS has_transcript FROM notes WHERE id = ?"
    );
    Ok(sqlx::query_as::<_, WorkspaceNote>(&sql)
        .bind(crate::transcript_page::MAX_RAW_BYTES as i64)
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Notes, newest first. `limit` is clamped so a frontend cannot ask for the
/// whole table.
pub async fn list(
    pool: &SqlitePool,
    note_type: Option<&str>,
    folder_id: Option<i64>,
    limit: i64,
) -> Result<Vec<Note>, StorageError> {
    let limit = limit.clamp(1, 500);

    // Ordered by `updated_at`, because a list of notes is most useful with the
    // one you were last working on at the top. That is also why there is no
    // cursor here, unlike `history::list`: a stable cursor over a timestamp
    // needs an (updated_at, id) tuple comparison, and a cursor that is only
    // *nearly* stable silently skips or repeats rows. Callers that need paging
    // get an honest `has_more` and no cursor rather than a broken one.
    //
    // The WHERE clause is assembled from fixed fragments and every value is
    // bound, so nothing a caller sends reaches the SQL text. A note in Trash
    // is never listed (KNEG-401).
    list_rows(pool, note_type, folder_id, limit).await
}

/// A page of [`list`], and whether at least one more note follows it.
pub async fn list_page(
    pool: &SqlitePool,
    note_type: Option<&str>,
    folder_id: Option<i64>,
    limit: i64,
) -> Result<(Vec<Note>, bool), StorageError> {
    let limit = limit.clamp(1, 500);
    let mut rows = list_rows(pool, note_type, folder_id, limit + 1).await?;
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    Ok((rows, has_more))
}

async fn list_rows(
    pool: &SqlitePool,
    note_type: Option<&str>,
    folder_id: Option<i64>,
    row_limit: i64,
) -> Result<Vec<Note>, StorageError> {
    let mut sql = format!("SELECT {COLUMNS} FROM notes");
    let mut clauses: Vec<&str> = vec!["trashed_at IS NULL"];
    if note_type.is_some() {
        clauses.push("note_type = ?");
    }
    if folder_id.is_some() {
        clauses.push("folder_id = ?");
    }
    sql.push_str(" WHERE ");
    sql.push_str(&clauses.join(" AND "));
    sql.push_str(" ORDER BY updated_at DESC LIMIT ?");

    let mut query = sqlx::query_as::<_, Note>(&sql);
    if let Some(note_type) = note_type {
        query = query.bind(note_type.to_owned());
    }
    if let Some(folder_id) = folder_id {
        query = query.bind(folder_id);
    }

    Ok(query.bind(row_limit).fetch_all(pool).await?)
}

/// The fields a caller wants to change. `None` means leave it alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteUpdate {
    pub title: Option<String>,
    pub content: Option<String>,
    pub folder_id: Option<i64>,
}

impl NoteUpdate {
    /// Whether this would change anything.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.title.is_none() && self.content.is_none() && self.folder_id.is_none()
    }
}

/// Apply a partial update, returning whether the note existed. A note in
/// Trash is not edited, and answers as one that isn't there (KNEG-401).
///
/// Partial rather than whole-record, because a caller that only wants to move a
/// note to a folder should not have to send the content back — and a caller that
/// sends a stale copy of the content would silently discard whatever changed in
/// between.
///
/// `updated_at` is set here rather than by a trigger so the FTS triggers and
/// this write stay in one statement.
///
/// The SET clause is built from fixed fragments chosen by which fields are
/// present; every value is bound. Nothing the caller sends reaches the SQL text.
pub async fn update(pool: &SqlitePool, id: i64, change: &NoteUpdate) -> Result<bool, StorageError> {
    if change.is_empty() {
        // Nothing asked for, so nothing done -- but the caller still wants to
        // know whether the note is there.
        return exists(pool, id).await;
    }
    Ok(apply(pool, id, change, None).await? > 0)
}

/// What an editor last read or saved of a note's title and text (KNEG-598).
///
/// A field that is `Some` must still hold that value for a guarded update to
/// go through, so a save made from an old copy can't replace a change made
/// elsewhere since, such as an edit through the local API.
#[derive(Debug, Clone, Default)]
pub struct Expected {
    pub title: Option<String>,
    pub content: Option<String>,
}

/// What [`update_if_unchanged`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guarded {
    Updated,
    /// The note isn't there, or is in Trash.
    Missing,
    /// The note is there, but a field in [`Expected`] no longer holds what was
    /// read. Nothing was written.
    Changed,
}

/// [`update`], only if the note still holds what `expected` says (KNEG-598).
pub async fn update_if_unchanged(
    pool: &SqlitePool,
    id: i64,
    change: &NoteUpdate,
    expected: &Expected,
) -> Result<Guarded, StorageError> {
    if !change.is_empty() && apply(pool, id, change, Some(expected)).await? > 0 {
        return Ok(Guarded::Updated);
    }
    Ok(if !exists(pool, id).await? {
        Guarded::Missing
    } else if change.is_empty() {
        Guarded::Updated
    } else {
        Guarded::Changed
    })
}

async fn exists(pool: &SqlitePool, id: i64) -> Result<bool, StorageError> {
    let found = sqlx::query("SELECT 1 FROM notes WHERE id = ? AND trashed_at IS NULL")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(found.is_some())
}

/// One UPDATE, returning the rows it changed: 0 or 1.
async fn apply(
    pool: &SqlitePool,
    id: i64,
    change: &NoteUpdate,
    expected: Option<&Expected>,
) -> Result<u64, StorageError> {
    let mut sets: Vec<&str> = Vec::new();
    if change.title.is_some() {
        sets.push("title = ?");
    }
    if change.content.is_some() {
        sets.push("content = ?");
    }
    if change.folder_id.is_some() {
        sets.push("folder_id = ?");
    }
    sets.push("updated_at = CURRENT_TIMESTAMP");

    let mut sql = format!(
        "UPDATE notes SET {} WHERE id = ? AND trashed_at IS NULL",
        sets.join(", ")
    );
    let expected_title = expected.and_then(|e| e.title.as_ref());
    let expected_content = expected.and_then(|e| e.content.as_ref());
    if expected_title.is_some() {
        sql.push_str(" AND title = ?");
    }
    if expected_content.is_some() {
        sql.push_str(" AND content = ?");
    }
    let mut query = sqlx::query(&sql);
    if let Some(title) = &change.title {
        query = query.bind(title.clone());
    }
    if let Some(content) = &change.content {
        query = query.bind(content.clone());
    }
    if let Some(folder_id) = change.folder_id {
        query = query.bind(folder_id);
    }
    query = query.bind(id);
    // Borrowed: the query runs before `expected` goes out of scope.
    if let Some(title) = expected_title {
        query = query.bind(title.as_str());
    }
    if let Some(content) = expected_content {
        query = query.bind(content.as_str());
    }
    Ok(query.execute(pool).await?.rows_affected())
}

/// Delete a note. Its FTS row and speaker rows go with it.
pub async fn delete(pool: &SqlitePool, id: i64) -> Result<bool, StorageError> {
    use kw_storage::erase::Indexes;
    let mut tx = pool.begin().await?;
    let result = sqlx::query("DELETE FROM notes WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    Indexes::Notes.erase(&mut tx).await?;
    tx.commit().await?;
    kw_storage::erase::finish(pool, Some(Indexes::Notes)).await;
    Ok(true)
}

/// Escape a user's search text into an FTS5 query.
///
/// FTS5 has its own syntax: bare `-`, `*`, `:`, `^`, `(`, `)` and `"` are
/// operators, and `AND`, `OR`, `NOT` and `NEAR` are keywords. A user typing
/// `C++ (draft)` gets a syntax error, and one typing `NEAR` gets nothing.
///
/// Every token is therefore quoted, which makes it a literal phrase term, and
/// embedded quotes are doubled. The `*` after the quotes is ours: a word finds
/// the words that begin with it, so "budget" finds "budgeten" (KNEG-726). The tokens are combined with `AND` so more words
/// narrows the search, which is what people expect from a search box.
#[must_use]
pub fn escape_query(input: &str) -> Option<String> {
    let tokens = query_tokens(input);
    if tokens.is_empty() {
        return None;
    }

    Some(tokens.join(" AND "))
}

/// Each searchable word of `input` as a quoted FTS5 prefix term.
///
/// A word that ends in something FTS5 doesn't index is matched whole: "C++" is
/// indexed as "c", and every word that begins with a c is not what was asked.
fn query_tokens(input: &str) -> Vec<String> {
    input
        .split_whitespace()
        // Keep only characters FTS5's default tokenizer would index anyway.
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .map(|token| {
            let begins = if token.ends_with(char::is_alphanumeric) {
                "*"
            } else {
                ""
            };
            format!("\"{}\"{begins}", token.replace('"', "\"\""))
        })
        .collect()
}

/// The row query for what a named speaker said (KNEG-538): a transcript row
/// that holds every word between its text and its speaker's name, and at
/// least one of them in the name. "anna budget" is then the rows Anna said
/// "budget" in, and "anna" alone every row she said.
fn speaker_query(tokens: &[String]) -> String {
    format!(
        "({}) AND speaker : ({})",
        tokens.join(" AND "),
        tokens.join(" OR ")
    )
}

/// A search hit.
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: i64,
    pub title: String,
    /// A snippet with the match marked by `[` and `]`. The row's own when
    /// `transcript_row` names one, so the time and the words agree.
    pub snippet: String,
    /// Where in the transcript the words were said, when every word is in a
    /// meeting transcript and one row holds them all (KNEG-406). `None` when
    /// the notes hold every word, when the words are only in the title or are
    /// split between fields, and when no single row can be named: the note
    /// then opens as it always has, rather than at a guess. A title that also
    /// holds them doesn't stop a row being named.
    pub transcript_row: Option<SearchHitRow>,
}

/// The transcript row a search hit's words are in.
#[derive(Debug, Clone, Serialize, PartialEq, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitRow {
    /// Its position in the stored transcript: `TranscriptRow::index`.
    pub index: usize,
    /// Seconds from the start of the recording, as the Transcript tab shows
    /// it. `None` when the row has no time; it is still the row.
    pub start_seconds: Option<f64>,
    /// The name a person gave whoever said the row (KNEG-538). `None` for a
    /// row nobody named: "You" and "Speaker 2" are not names.
    pub speaker: Option<String>,
}

/// A note-level hit before its row is looked for. `matched` is which column
/// the snippet came from: 1 the notes, 3 the transcript, -1 neither alone.
#[derive(FromRow)]
struct NoteHit {
    id: i64,
    title: String,
    snippet: String,
    matched: i64,
}

/// What a row's time is computed from: the fields `NoteMeta` needs, and the
/// stored transcript.
#[derive(FromRow)]
struct TranscriptSource {
    title: String,
    created_at: Option<String>,
    participants: Option<String>,
    transcript: Option<String>,
}

/// Each note's rows in `note_segments_fts` are the rowids
/// `id * SEGMENT_SPAN ..= id * SEGMENT_SPAN + SEGMENT_SPAN - 1`: the row's
/// position added to the note's base. The migration that builds it,
/// `0008_transcript_rows.sql`, writes 2^20 as 1048576.
const SEGMENT_SPAN: i64 = 1 << 20;

/// Search notes.
///
/// Returns an empty result for a query with nothing searchable in it, rather
/// than every note — an empty search box should not look like a full-table
/// scan. A note in Trash keeps its index rows, so Restore needs no
/// re-indexing, and is never a hit (KNEG-401).
///
/// A word that is a speaker's name finds what that speaker said (KNEG-538).
/// Those notes come first, the most recently changed first, each opening at
/// the speaker's best matching row; the notes that hold the words anywhere
/// follow, as before. A name is one a person gave, in that note: the same
/// person named differently in two notes is two names, and a speaker nobody
/// named is not found by name.
pub async fn search(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<Vec<SearchHit>, StorageError> {
    search_hits(pool, query, limit.clamp(1, SEARCH_MAX_HITS)).await
}

/// The most hits [`search`] returns, whatever the caller asks for.
pub const SEARCH_MAX_HITS: i64 = 200;

/// A page of [`search`], and whether at least one more hit follows it
/// (KNEG-600). One hit past the limit is fetched to find out, as
/// [`list_page`] does, so a limit above [`SEARCH_MAX_HITS`] that the cap cut
/// says so too.
pub async fn search_page(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<(Vec<SearchHit>, bool), StorageError> {
    let limit = limit.clamp(1, SEARCH_MAX_HITS);
    let mut hits = search_hits(pool, query, limit + 1).await?;
    let has_more = hits.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    hits.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok((hits, has_more))
}

/// [`search`] with `limit` as given: the callers clamp it.
async fn search_hits(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<Vec<SearchHit>, StorageError> {
    let tokens = query_tokens(query);
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let escaped = tokens.join(" AND ");
    let by_speaker = speaker_query(&tokens);

    // One read transaction, so the note index and the row index are read as
    // of the same moment.
    let mut tx = pool.begin().await?;
    let spoken: Vec<(i64, String)> = sqlx::query_as(
        "SELECT notes.id, notes.title
         FROM notes
         WHERE notes.trashed_at IS NULL
           AND notes.id IN (SELECT rowid / ?3 FROM note_segments_fts WHERE note_segments_fts MATCH ?1)
         ORDER BY notes.updated_at DESC, notes.id DESC
         LIMIT ?2",
    )
    .bind(&by_speaker)
    .bind(limit)
    .bind(SEGMENT_SPAN)
    .fetch_all(&mut *tx)
    .await?;

    let mut hits = Vec::with_capacity(spoken.len());
    for (id, title) in spoken {
        // A row that can't be shown as a row is left to the note-level hit,
        // if the note is one.
        if let Some((row, snippet)) = transcript_row(&mut tx, &by_speaker, id).await? {
            hits.push(SearchHit {
                id,
                title,
                snippet,
                transcript_row: Some(row),
            });
        }
    }
    // Fetch note-level hits only when speaker hits leave room. Keep the full
    // limit: some notes may already be listed among the speaker hits.
    if hits.len() < usize::try_from(limit).unwrap_or(usize::MAX) {
        let notes = sqlx::query_as::<_, NoteHit>(
            "SELECT notes.id AS id,
                notes.title AS title,
                snippet(notes_fts, CASE WHEN notes.id IN (SELECT rowid FROM notes_fts WHERE content MATCH ?1) THEN 1 WHEN notes.id IN (SELECT rowid FROM notes_fts WHERE transcript_text MATCH ?1) THEN 3 ELSE -1 END, '[', ']', '…', 24) AS snippet,
                CASE WHEN notes.id IN (SELECT rowid FROM notes_fts WHERE content MATCH ?1) THEN 1 WHEN notes.id IN (SELECT rowid FROM notes_fts WHERE transcript_text MATCH ?1) THEN 3 ELSE -1 END AS matched
         FROM notes_fts
         JOIN notes ON notes.id = notes_fts.rowid
         WHERE notes_fts MATCH ?1 AND notes.trashed_at IS NULL
         ORDER BY rank
         LIMIT ?2",
        )
        .bind(&escaped)
        .bind(limit)
        .fetch_all(&mut *tx)
        .await?;

        for note in notes {
            if hits.len() >= usize::try_from(limit).unwrap_or(usize::MAX) {
                break;
            }
            if hits.iter().any(|hit| hit.id == note.id) {
                continue;
            }
            // Only a hit whose words are all in the transcript: a hit in what the
            // person typed opens their notes, not a row.
            let row = if note.matched == 3 {
                transcript_row(&mut tx, &escaped, note.id).await?
            } else {
                None
            };
            let (transcript_row, snippet) = match row {
                Some((row, snippet)) => (Some(row), snippet),
                None => (None, note.snippet),
            };
            hits.push(SearchHit {
                id: note.id,
                title: note.title,
                snippet,
                transcript_row,
            });
        }
    }
    tx.commit().await?;

    Ok(hits)
}

/// Only timestamps cross SQLite for search. Validate the fields `Segment`
/// reads so an unplayable imported transcript still falls back to a note hit.
fn search_timing_projection() -> String {
    let mut invalid = vec!["(json_type(segment.value, '$.text') IS NOT NULL AND json_type(segment.value, '$.text') != 'text')".to_owned()];
    for field in ["timestamp", "endTimestamp"] {
        invalid.push(format!("(json_type(segment.value, '$.{field}') IS NOT NULL AND json_type(segment.value, '$.{field}') NOT IN ('null','integer','real'))"));
    }
    for field in ["speaker", "speakerName", "source"] {
        invalid.push(format!("(json_type(segment.value, '$.{field}') IS NOT NULL AND json_type(segment.value, '$.{field}') NOT IN ('null','text'))"));
    }
    invalid.push("EXISTS (SELECT 1 FROM json_each(segment.value) AS field WHERE field.key IN ('text','timestamp','endTimestamp','speaker','speakerName','speakerIsPlaceholder','source','words','detected') GROUP BY field.key HAVING count(*) > 1)".to_owned());
    invalid.push("(json_type(segment.value, '$.speakerIsPlaceholder') IS NOT NULL AND json_type(segment.value, '$.speakerIsPlaceholder') NOT IN ('true','false'))".to_owned());
    format!("CASE WHEN json_valid(transcript) THEN CASE WHEN json_type(transcript) = 'array' THEN CASE
        WHEN NOT EXISTS (SELECT 1 FROM json_each(transcript) AS segment WHERE segment.type != 'object') THEN CASE
        WHEN NOT EXISTS (SELECT 1 FROM json_each(transcript) AS segment WHERE {}) THEN
        (SELECT json_group_array(json_object('timestamp', json_extract(segment.value, '$.timestamp'))) FROM json_each(transcript) AS segment)
        END END END END", invalid.join(" OR "))
}

/// The row of note `id`'s transcript that holds every word of `escaped`, and
/// that row's snippet: the best match among its rows, the earlier on a tie.
/// `None` when no one row holds them all, and when the transcript can't be
/// read as rows -- the Transcript tab couldn't show the row either.
async fn transcript_row(
    connection: &mut SqliteConnection,
    escaped: &str,
    id: i64,
) -> Result<Option<(SearchHitRow, String)>, StorageError> {
    let Some(first) = id.checked_mul(SEGMENT_SPAN) else {
        return Ok(None);
    };
    let found: Option<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT rowid - ?2, snippet(note_segments_fts, 0, '[', ']', '…', 24), speaker
         FROM note_segments_fts
         WHERE note_segments_fts MATCH ?1 AND rowid BETWEEN ?2 AND ?3
         ORDER BY rank, rowid
         LIMIT 1",
    )
    .bind(escaped)
    .bind(first)
    .bind(first + (SEGMENT_SPAN - 1))
    .fetch_optional(&mut *connection)
    .await?;
    let Some((position, snippet, speaker)) = found else {
        return Ok(None);
    };
    let Ok(index) = usize::try_from(position) else {
        return Ok(None);
    };

    // The time as the Transcript tab computes it, from the same parse and
    // the same rows, so the hit and the tab can't disagree about it.
    let timing_sql = format!(
        "SELECT title, created_at, participants, {} AS transcript FROM notes WHERE id = ?",
        search_timing_projection()
    );
    let note: Option<TranscriptSource> = sqlx::query_as(&timing_sql)
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?;
    let Some(note) = note else {
        return Ok(None);
    };
    if note.transcript.is_none() {
        return Ok(None);
    }
    let Ok(segments) = transcript::parse_stored(note.transcript.as_deref()) else {
        return Ok(None);
    };
    let meta = NoteMeta {
        title: note.title,
        created_at: note.created_at,
        participants: note.participants,
    };
    if index >= segments.len() {
        return Ok(None);
    }
    let start_seconds = transcript::row_start_seconds(&segments, &meta, index);

    Ok(Some((
        SearchHitRow {
            index,
            start_seconds,
            speaker: speaker.filter(|name| !name.trim().is_empty()),
        },
        snippet,
    )))
}

/* ------------------------------------------------------------------ folders */

/// Create a folder.
pub async fn create_folder(pool: &SqlitePool, name: &str) -> Result<i64, StorageError> {
    let id: i64 = sqlx::query_scalar("INSERT INTO folders (name) VALUES (?) RETURNING id")
        .bind(name.trim())
        .fetch_one(pool)
        .await?;
    Ok(id)
}

/// Folders in display order.
pub async fn folders(pool: &SqlitePool) -> Result<Vec<Folder>, StorageError> {
    Ok(sqlx::query_as::<_, Folder>(
        "SELECT id, name, is_default, sort_order FROM folders ORDER BY sort_order, name",
    )
    .fetch_all(pool)
    .await?)
}

/// `folder_id` while that folder still exists, and `None` once it is gone.
///
/// For a folder chosen before the note it is for exists -- a meeting's,
/// chosen at Start and used at Stop (KNEG-365). `notes.folder_id` references
/// `folders` and the foreign key is enforced, so a note saved with a deleted
/// folder's id is refused outright rather than filed nowhere.
pub async fn existing_folder(
    pool: &SqlitePool,
    folder_id: Option<i64>,
) -> Result<Option<i64>, StorageError> {
    let Some(id) = folder_id else {
        return Ok(None);
    };
    Ok(sqlx::query_scalar("SELECT id FROM folders WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Delete a folder. Its notes survive, with no folder.
pub async fn delete_folder(pool: &SqlitePool, id: i64) -> Result<bool, StorageError> {
    let result = sqlx::query("DELETE FROM folders WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Move a note into a folder, or out of every folder with `None`.
///
/// Separate from [`update`] because that call's `folder_id: None` means
/// "leave it alone" -- the right reading for a partial update and the wrong
/// one for "no folder", so a caller could never unfile a note through it.
/// `updated_at` is deliberately not touched: filing a note is not working on
/// it, and the sidebar orders by that column. A note in Trash is not moved,
/// and answers as one that isn't there (KNEG-401).
pub async fn set_folder(
    pool: &SqlitePool,
    id: i64,
    folder_id: Option<i64>,
) -> Result<bool, StorageError> {
    let result = sqlx::query("UPDATE notes SET folder_id = ? WHERE id = ? AND trashed_at IS NULL")
        .bind(folder_id)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use kw_storage::Db;

    async fn db() -> Db {
        Db::open_in_memory().await.unwrap()
    }

    async fn add(pool: &SqlitePool, title: &str, content: &str) -> i64 {
        create(
            pool,
            &NewNote {
                title: title.to_owned(),
                content: content.to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn counts_cover_every_note_not_only_the_newest_hundred() {
        // KNEG-601: the library loads the newest hundred, so its folder counts
        // and the notes in no folder are read from here.
        let d = db().await;
        let p = d.pool();
        let kept = create_folder(p, "Kept").await.unwrap();
        let empty = create_folder(p, "Empty").await.unwrap();
        for i in 0..3 {
            create(
                p,
                &NewNote {
                    title: format!("filed {i}"),
                    folder_id: Some(kept),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
        let gone = add(p, "loose and trashed", "").await;
        add(p, "loose", "").await;
        crate::trash::trash(p, gone).await.unwrap();

        let counts = counts(p).await.unwrap();
        assert_eq!(counts.total, 4);
        assert_eq!(counts.unfiled, 1);
        assert_eq!(
            counts.folders,
            vec![FolderCount {
                folder_id: kept,
                count: 3
            }]
        );
        assert!(!counts.folders.iter().any(|f| f.folder_id == empty));
    }

    #[tokio::test]
    async fn the_notes_in_no_folder_can_be_listed_on_their_own() {
        let d = db().await;
        let p = d.pool();
        let folder = create_folder(p, "A").await.unwrap();
        let loose = add(p, "loose", "").await;
        create(
            p,
            &NewNote {
                title: "filed".to_owned(),
                folder_id: Some(folder),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let listed = list_unfiled_summaries(p, 10).await.unwrap();
        assert_eq!(listed.iter().map(|n| n.id).collect::<Vec<_>>(), [loose]);
    }

    #[tokio::test]
    async fn a_guarded_save_does_not_overwrite_text_changed_elsewhere() {
        // KNEG-598: the local API edits a note that is open in the app; the
        // app's next save, made from what it read before, must not replace it.
        let d = db().await;
        let p = d.pool();
        let id = add(p, "Plan", "first draft").await;
        let read = Expected {
            title: None,
            content: Some("first draft".to_owned()),
        };
        let api = NoteUpdate {
            content: Some("edited through the API".to_owned()),
            ..Default::default()
        };
        assert!(update(p, id, &api).await.unwrap());
        let typed = NoteUpdate {
            content: Some("first draft, typed on".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            update_if_unchanged(p, id, &typed, &read).await.unwrap(),
            Guarded::Changed
        );
        assert_eq!(
            get(p, id).await.unwrap().unwrap().content,
            "edited through the API"
        );
    }

    #[tokio::test]
    async fn a_guarded_save_goes_through_when_nothing_changed_and_moves_its_base() {
        let d = db().await;
        let p = d.pool();
        let id = add(p, "Plan", "first draft").await;
        let typed = NoteUpdate {
            content: Some("second draft".to_owned()),
            ..Default::default()
        };
        let read = Expected {
            title: None,
            content: Some("first draft".to_owned()),
        };
        assert_eq!(
            update_if_unchanged(p, id, &typed, &read).await.unwrap(),
            Guarded::Updated
        );
        assert_eq!(get(p, id).await.unwrap().unwrap().content, "second draft");
        // The same base again is now out of date.
        assert_eq!(
            update_if_unchanged(p, id, &typed, &read).await.unwrap(),
            Guarded::Changed
        );
    }

    #[tokio::test]
    async fn a_title_save_is_not_held_up_by_a_change_to_the_text() {
        let d = db().await;
        let p = d.pool();
        let id = add(p, "Plan", "first draft").await;
        let api = NoteUpdate {
            content: Some("edited elsewhere".to_owned()),
            ..Default::default()
        };
        assert!(update(p, id, &api).await.unwrap());
        let renamed = NoteUpdate {
            title: Some("Plan B".to_owned()),
            ..Default::default()
        };
        let read = Expected {
            title: Some("Plan".to_owned()),
            content: None,
        };
        assert_eq!(
            update_if_unchanged(p, id, &renamed, &read).await.unwrap(),
            Guarded::Updated
        );
        let note = get(p, id).await.unwrap().unwrap();
        assert_eq!(
            (note.title.as_str(), note.content.as_str()),
            ("Plan B", "edited elsewhere")
        );
    }

    #[tokio::test]
    async fn a_guarded_save_to_a_note_in_trash_or_gone_says_so() {
        let d = db().await;
        let p = d.pool();
        let id = add(p, "Plan", "first draft").await;
        crate::trash::trash(p, id).await.unwrap();
        let typed = NoteUpdate {
            content: Some("x".to_owned()),
            ..Default::default()
        };
        let read = Expected {
            title: None,
            content: Some("first draft".to_owned()),
        };
        assert_eq!(
            update_if_unchanged(p, id, &typed, &read).await.unwrap(),
            Guarded::Missing
        );
        assert_eq!(
            update_if_unchanged(p, 9_999, &typed, &read).await.unwrap(),
            Guarded::Missing
        );
    }

    #[tokio::test]
    async fn list_page_probes_at_the_storage_limit() {
        for count in [500usize, 501] {
            let db = db().await;
            for index in 0..count {
                add(db.pool(), &format!("note {index}"), "").await;
            }
            let (rows, has_more) = list_page(db.pool(), None, None, 500).await.unwrap();
            assert_eq!(rows.len(), 500);
            assert_eq!(has_more, count == 501);
        }

        let db = db().await;
        for index in 0..501 {
            add(db.pool(), &format!("note {index}"), "").await;
        }
        let (rows, has_more) = list_page(db.pool(), None, None, i64::MAX).await.unwrap();
        assert_eq!(rows.len(), 500);
        assert!(has_more);
    }

    #[tokio::test]
    async fn metadata_payload_does_not_grow_with_note_bodies_and_preserves_filters() {
        let db = db().await;
        let p = db.pool();
        let folder = create_folder(p, "Project").await.unwrap();
        let id = create(
            p,
            &NewNote {
                title: "Large meeting".into(),
                note_type: Some("meeting".into()),
                folder_id: Some(folder),
                participants: Some(r#"[{"email":" Anna@Example.com "}]"#.into()),
                transcript: Some(r#"[{"text":"hello","timestamp":1}]"#.into()),
                ..NewNote::default()
            },
        )
        .await
        .unwrap();
        let before = serde_json::to_string(&get_summary(p, id).await.unwrap()).unwrap();
        let massive = "x".repeat(1_000_000);
        let transcript = serde_json::json!([{"text":"hello", "timestamp":1, "words":[{"text":massive,"start":0,"end":1}]}]).to_string();
        sqlx::query("UPDATE notes SET content=?, enhanced_content=?, transcript=? WHERE id=?")
            .bind(&massive)
            .bind(&massive)
            .bind(&transcript)
            .bind(id)
            .execute(p)
            .await
            .unwrap();
        let after = serde_json::to_string(&get_summary(p, id).await.unwrap()).unwrap();
        assert_eq!(before, after);
        let json: serde_json::Value = serde_json::from_str(&after).unwrap();
        for excluded in [
            "transcript",
            "content",
            "enhancedContent",
            "recordingDetails",
            "transcribedBy",
        ] {
            assert!(json.get(excluded).is_none());
        }
        assert_eq!(json["hasTranscript"], true);
        assert_eq!(
            list_summaries(p, Some("meeting"), Some(folder), 1)
                .await
                .unwrap()[0]
                .id,
            id
        );
        assert!(list_summaries(p, Some("personal"), None, 10)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            crate::people::list_summaries_by_person(p, "anna@example.com", 10)
                .await
                .unwrap()[0]
                .id,
            id
        );
        assert_eq!(
            get(p, id).await.unwrap().unwrap().transcript.as_deref(),
            Some(transcript.as_str())
        );
        crate::trash::trash(p, id).await.unwrap();
        assert!(list_summaries(p, None, None, 10).await.unwrap().is_empty());
        assert!(
            crate::people::list_summaries_by_person(p, "anna@example.com", 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(get_summary(p, id)
            .await
            .unwrap()
            .unwrap()
            .trashed_at
            .is_some());
        assert!(get_summary(p, id + 1).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn search_timing_projection_matches_rows_and_excludes_word_and_text_payloads() {
        let db = db().await;
        let p = db.pool();
        for timestamps in [
            [Some(5.0), None, Some(10.0)],
            [Some(1_700_000_000_000.0), None, Some(1_700_000_007_000.0)],
        ] {
            let segments: Vec<_> = timestamps
                .into_iter()
                .enumerate()
                .map(|(index, timestamp)| transcript::Segment {
                    text: if index == 2 {
                        "needle".into()
                    } else {
                        "other".into()
                    },
                    timestamp,
                    words: vec![transcript::Word {
                        text: "x".repeat(10000),
                        start: 0.0,
                        end: 1.0,
                    }],
                    ..Default::default()
                })
                .collect();
            let id = create(
                p,
                &NewNote {
                    title: "Timing".into(),
                    transcript: Some(serde_json::to_string(&segments).unwrap()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let note = get(p, id).await.unwrap().unwrap();
            let meta = NoteMeta {
                title: note.title,
                created_at: note.created_at,
                participants: note.participants,
            };
            let rows = transcript::rows(&segments, &meta, &Default::default(), &Default::default());
            let hits = search(p, "needle", 10).await.unwrap();
            let hit = hits
                .iter()
                .find(|hit| hit.id == id)
                .unwrap()
                .transcript_row
                .as_ref()
                .unwrap();
            assert_eq!(hit.index, 2);
            assert_eq!(hit.start_seconds, rows[2].start_seconds);
            let projection: String = sqlx::query_scalar(&format!(
                "SELECT {} FROM notes WHERE id = ?",
                search_timing_projection()
            ))
            .bind(id)
            .fetch_one(p)
            .await
            .unwrap();
            assert!(projection.len() < 150);
            assert!(!projection.contains("words") && !projection.contains("needle"));
        }
        for invalid in [
            r#"[{"text":"needle","timestamp":"bad"}]"#,
            r#"[{"text":"needle","speaker":3}]"#,
            r#"[{"text":"needle","speakerIsPlaceholder":null}]"#,
            r#"[{"text":"needle","timestamp":1},null]"#,
            r#"[{"text":"needle","text":"other","timestamp":1}]"#,
            r#"[{"text":"needle","words":[],"words":null,"timestamp":1}]"#,
        ] {
            let id = create(
                p,
                &NewNote {
                    title: "Bad import".into(),
                    transcript: Some(invalid.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            assert!(search(p, "needle", 100)
                .await
                .unwrap()
                .iter()
                .find(|hit| hit.id == id)
                .unwrap()
                .transcript_row
                .is_none());
        }
    }

    /* --------------------------------------------------------------- crud */

    #[tokio::test]
    async fn creates_reads_updates_and_deletes() {
        let db = db().await;
        let p = db.pool();

        let id = add(p, "Kickoff", "we agreed on the warehouse plan").await;
        let note = get(p, id).await.unwrap().unwrap();
        assert_eq!(note.title, "Kickoff");
        assert_eq!(note.note_type, "personal");

        assert!(update(
            p,
            id,
            &NoteUpdate {
                title: Some("Kickoff (revised)".to_owned()),
                content: Some("we agreed on the office plan".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap());
        assert_eq!(
            get(p, id).await.unwrap().unwrap().title,
            "Kickoff (revised)"
        );

        assert!(delete(p, id).await.unwrap());
        assert_eq!(get(p, id).await.unwrap(), None);
        assert!(
            !delete(p, id).await.unwrap(),
            "deleting twice is not a second removal"
        );
    }

    /* ------------------------------------------- where it was transcribed */

    #[tokio::test]
    async fn where_a_note_was_transcribed_is_saved_and_read_back() {
        // KNEG-368. Stored as written: the reader parses it, leniently.
        let db = db().await;
        let by = TranscribedBy {
            provider: "openai".to_owned(),
            name: "OpenAI".to_owned(),
            on_this_computer: false,
            live_name: None,
        };
        let id = create(
            db.pool(),
            &NewNote {
                title: "Interview".to_owned(),
                transcribed_by: by.to_json(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let note = get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(
            note.transcribed_by.as_deref(),
            Some(r#"{"provider":"openai","name":"OpenAI","onThisComputer":false}"#)
        );
        assert_eq!(
            list(db.pool(), None, None, 10).await.unwrap()[0].transcribed_by,
            note.transcribed_by,
            "listed as it is got"
        );
    }

    #[tokio::test]
    async fn a_note_says_nothing_about_where_it_was_transcribed_unless_told() {
        assert_eq!(NewNote::default().transcribed_by, None);
        let db = db().await;
        let id = add(db.pool(), "Typed", "no transcript at all").await;
        assert_eq!(
            get(db.pool(), id).await.unwrap().unwrap().transcribed_by,
            None
        );
    }

    #[test]
    fn optional_live_caption_name_is_omitted_from_json_when_absent() {
        let local = TranscribedBy {
            provider: "local".to_owned(),
            name: "this computer".to_owned(),
            on_this_computer: true,
            live_name: None,
        };
        assert_eq!(
            local.to_json().as_deref(),
            Some(r#"{"provider":"local","name":"this computer","onThisComputer":true}"#)
        );
        let captioned = TranscribedBy {
            live_name: Some("Deepgram Realtime".to_owned()),
            ..local
        };
        let json = captioned.to_json().unwrap();
        assert_eq!(
            json,
            r#"{"provider":"local","name":"this computer","onThisComputer":true,"liveName":"Deepgram Realtime"}"#
        );
        assert_eq!(
            serde_json::from_str::<TranscribedBy>(&json).unwrap(),
            captioned
        );
    }

    #[tokio::test]
    async fn an_untitled_note_gets_a_placeholder_rather_than_an_empty_title() {
        let db = db().await;
        let id = create(
            db.pool(),
            &NewNote {
                title: "   ".to_owned(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            get(db.pool(), id).await.unwrap().unwrap().title,
            "Untitled Note"
        );
    }

    #[tokio::test]
    async fn listing_is_clamped_and_can_be_filtered_by_folder() {
        let db = db().await;
        let p = db.pool();

        let folder = create_folder(p, "Meetings").await.unwrap();
        for i in 0..3 {
            create(
                p,
                &NewNote {
                    title: format!("in folder {i}"),
                    folder_id: Some(folder),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
        add(p, "loose note", "").await;

        assert_eq!(list(p, None, None, 100).await.unwrap().len(), 4);
        assert_eq!(list(p, None, Some(folder), 100).await.unwrap().len(), 3);
        assert_eq!(list(p, None, None, i64::MAX).await.unwrap().len(), 4);
        assert_eq!(
            list(p, None, None, 0).await.unwrap().len(),
            1,
            "a zero limit is clamped to one"
        );
    }

    #[tokio::test]
    async fn a_note_can_be_filed_and_unfiled() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let pool = db.pool();
        let folder = create_folder(pool, "Work").await.unwrap();
        let id = create(
            pool,
            &NewNote {
                title: "n".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(set_folder(pool, id, Some(folder)).await.unwrap());
        assert_eq!(
            get(pool, id).await.unwrap().unwrap().folder_id,
            Some(folder)
        );

        // `update` cannot say "no folder" -- `None` there means leave it
        // alone -- which is the reason `set_folder` exists.
        assert!(set_folder(pool, id, None).await.unwrap());
        assert_eq!(get(pool, id).await.unwrap().unwrap().folder_id, None);

        assert!(!set_folder(pool, id + 100, Some(folder)).await.unwrap());
    }

    #[tokio::test]
    async fn deleting_a_folder_keeps_its_notes() {
        let db = db().await;
        let p = db.pool();

        let folder = create_folder(p, "Temporary").await.unwrap();
        let note = create(
            p,
            &NewNote {
                title: "survivor".to_owned(),
                folder_id: Some(folder),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(delete_folder(p, folder).await.unwrap());

        let survivor = get(p, note)
            .await
            .unwrap()
            .expect("the note should survive");
        assert_eq!(survivor.folder_id, None, "it should just lose its folder");
    }

    #[tokio::test]
    async fn a_folder_chosen_earlier_is_kept_only_while_it_exists() {
        // KNEG-365: a meeting's folder is chosen at Start and used at Stop,
        // and `notes.folder_id` refuses an id whose folder was deleted between.
        let db = db().await;
        let p = db.pool();
        let kept = create_folder(p, "Customer calls").await.unwrap();
        let gone = create_folder(p, "Temporary").await.unwrap();
        assert!(delete_folder(p, gone).await.unwrap());

        assert_eq!(existing_folder(p, Some(kept)).await.unwrap(), Some(kept));
        assert_eq!(existing_folder(p, Some(gone)).await.unwrap(), None);
        assert_eq!(existing_folder(p, None).await.unwrap(), None);
    }

    /* --------------------------------------------------------- query escaping */

    #[test]
    fn ordinary_words_become_an_and_query() {
        assert_eq!(
            escape_query("warehouse plan").as_deref(),
            Some("\"warehouse\"* AND \"plan\"*")
        );
    }

    #[test]
    fn fts_operators_are_escaped_rather_than_interpreted() {
        // Each of these is a syntax error or a silent no-match if passed
        // through, and users type prose rather than query expressions.
        for input in [
            "C++ (draft)",
            "-minus",
            "wild*",
            "colon:here",
            "^caret",
            "a AND b",
            "NEAR",
        ] {
            let escaped = escape_query(input).unwrap_or_default();
            // Every token is quoted, so nothing is an operator any more.
            assert!(
                escaped.is_empty() || escaped.starts_with('"'),
                "{input:?} produced {escaped:?}"
            );
        }
    }

    #[test]
    fn an_embedded_quote_is_doubled() {
        let escaped = escape_query("say \"hello\"").unwrap();
        assert_eq!(escaped, r#""say"* AND """hello""""#);
    }

    #[test]
    fn a_query_with_nothing_searchable_returns_none() {
        for input in ["", "   ", "--", "*", "()", "!!!"] {
            assert_eq!(escape_query(input), None, "{input:?}");
        }
    }

    /* ------------------------------------------------------------- searching */

    #[tokio::test]
    async fn finds_notes_by_content_and_ranks_them() {
        let db = db().await;
        let p = db.pool();

        add(
            p,
            "Warehouse move",
            "we will relocate the warehouse in March",
        )
        .await;
        add(p, "Office plan", "the office layout needs work").await;
        add(p, "Unrelated", "lunch options").await;

        let hits = search(p, "warehouse", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Warehouse move");
        assert!(
            hits[0].snippet.contains('['),
            "the match should be marked: {:?}",
            hits[0].snippet
        );
    }

    /// KNEG-726: Swedish puts the article on the word, so a search for the
    /// word itself found nothing.
    #[tokio::test]
    async fn a_word_finds_its_longer_forms() {
        let db = db().await;
        let p = db.pool();
        add(p, "Möte", "vi gick igenom budgeten för Åre").await;
        add(p, "Kurs", "a course on C").await;

        for query in ["budget", "budgeten", "bud åre", "möt"] {
            assert_eq!(search(p, query, 10).await.unwrap().len(), 1, "{query}");
        }
        for query in ["udget", "budgetens", "budget lunch"] {
            assert!(search(p, query, 10).await.unwrap().is_empty(), "{query}");
        }
        // Not every word that begins with a c.
        add(p, "Other", "coffee").await;
        assert_eq!(search(p, "C++", 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn more_words_narrows_the_search() {
        let db = db().await;
        let p = db.pool();

        add(p, "A", "warehouse in March").await;
        add(p, "B", "warehouse in April").await;

        assert_eq!(search(p, "warehouse", 10).await.unwrap().len(), 2);
        assert_eq!(search(p, "warehouse March", 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_query_that_would_be_a_syntax_error_searches_instead_of_failing() {
        let db = db().await;
        let p = db.pool();
        add(p, "Notes on C++", "the C++ (draft) standard").await;

        // Passed through unescaped, FTS5 rejects this outright.
        let hits = search(p, "C++ (draft)", 10).await.unwrap();
        assert_eq!(hits.len(), 1, "the search should work, not error");
    }

    #[tokio::test]
    async fn a_query_containing_an_fts_keyword_is_treated_as_text() {
        let db = db().await;
        let p = db.pool();
        add(
            p,
            "Proximity",
            "the NEAR keyword is part of the query language",
        )
        .await;

        let hits = search(p, "NEAR keyword", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[tokio::test]
    async fn swedish_letters_are_not_searched_as_their_plain_vowels() {
        // KNEG-405. å, ä and ö are letters of their own in Swedish, and folding
        // them collides on its commonest words: för/for, här/har, så/sa.
        let db = db().await;
        let p = db.pool();
        let har = add(p, "A", "Vi har ett möte").await;
        let har_upper = add(p, "B", "Vi ses HÄR").await;
        let for_sv = add(p, "C", "Detta är för dig").await;
        let for_en = add(p, "D", "This is for you").await;
        let sa = add(p, "E", "Hon sa nej").await;
        let sa_sv = add(p, "F", "Det var så").await;
        let in_transcript = create(
            p,
            &NewNote {
                title: "G".into(),
                transcript: Some(r#"[{"text":"Vi ses här i transkriptet","timestamp":0}]"#.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        for (query, mut expected) in [
            ("har", vec![har]),
            ("här", vec![har_upper, in_transcript]),
            ("for", vec![for_en]),
            ("för", vec![for_sv]),
            ("sa", vec![sa]),
            ("så", vec![sa_sv]),
            ("möte", vec![har]),
            ("mote", vec![]),
        ] {
            let mut found: Vec<i64> = search(p, query, 10)
                .await
                .unwrap()
                .into_iter()
                .map(|hit| hit.id)
                .collect();
            found.sort_unstable();
            expected.sort_unstable();
            assert_eq!(found, expected, "{query:?}");
        }
    }

    #[tokio::test]
    async fn an_empty_search_returns_nothing_rather_than_everything() {
        let db = db().await;
        let p = db.pool();
        add(p, "A", "content").await;
        add(p, "B", "content").await;

        for query in ["", "   ", "***"] {
            assert!(
                search(p, query, 10).await.unwrap().is_empty(),
                "{query:?} should find nothing"
            );
        }
    }

    #[tokio::test]
    async fn an_edited_note_is_searchable_by_its_new_text_and_not_its_old() {
        let db = db().await;
        let p = db.pool();

        let id = add(p, "Plan", "the warehouse option").await;
        assert_eq!(search(p, "warehouse", 10).await.unwrap().len(), 1);

        update(
            p,
            id,
            &NoteUpdate {
                title: Some("Plan".to_owned()),
                content: Some("the office option".to_owned()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(
            search(p, "warehouse", 10).await.unwrap().is_empty(),
            "the FTS index went stale"
        );
        assert_eq!(search(p, "office", 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_deleted_note_leaves_the_index() {
        let db = db().await;
        let p = db.pool();
        let id = add(p, "Gone", "ephemeral content").await;
        delete(p, id).await.unwrap();
        assert!(search(p, "ephemeral", 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_personal_notes_preserve_transcript_search_and_recording_details() {
        let db = db().await;
        let p = db.pool();
        let id = create(
            p,
            &NewNote {
                title: "Meeting".into(),
                transcript: Some(r#"[{"text":"Svenska lanseringen","timestamp":0}]"#.into()),
                recording_details: Some("Microphone was quiet".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let note = get(p, id).await.unwrap().unwrap();
        assert!(note.content.is_empty());
        assert_eq!(
            note.recording_details.as_deref(),
            Some("Microphone was quiet")
        );
        let hits = search(p, "lanseringen", 10).await.unwrap();
        assert_eq!(hits[0].id, id);
        assert!(hits[0].snippet.contains("[lanseringen]"));
        update(
            p,
            id,
            &NoteUpdate {
                content: Some("My lanseringen decision".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(search(p, "lanseringen", 10).await.unwrap()[0]
            .snippet
            .starts_with("My "));
        sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
            .bind("Legacy elephant")
            .bind(id)
            .execute(p)
            .await
            .unwrap();
        assert!(search(p, "elephant", 10).await.unwrap()[0]
            .snippet
            .contains("[elephant]"));
        delete(p, id).await.unwrap();
        assert!(search(p, "elephant", 10).await.unwrap().is_empty());
    }

    /* ------------------------------------------ the row a transcript hit names */

    async fn meeting(pool: &SqlitePool, title: &str, transcript: &str) -> i64 {
        create(
            pool,
            &NewNote {
                title: title.into(),
                note_type: Some("meeting".into()),
                transcript: Some(transcript.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    /// KNEG-406. A hit in a meeting transcript names the row its words are in
    /// and when they were said, in seconds from the start as the Transcript
    /// tab shows them -- epoch milliseconds normalised, not raw -- and its
    /// snippet is that row's, so the time and the words agree.
    #[tokio::test]
    async fn a_transcript_hit_names_its_row_and_when_it_was_said() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(
            p,
            "Weekly",
            r#"[{"text":"Opening words","timestamp":1759000000000},
                {"text":"Then the budget was agreed","timestamp":1759000760000},
                {"text":"Closing words","timestamp":1759000900000}]"#,
        )
        .await;

        let hits = search(p, "budget", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id);
        assert_eq!(
            hits[0].transcript_row,
            Some(SearchHitRow {
                index: 1,
                start_seconds: Some(760.0),
                speaker: None,
            })
        );
        assert_eq!(hits[0].snippet, "Then the [budget] was agreed");
    }

    /// The note matches because every word is in its transcript, but no one
    /// row holds them all. Naming a row that holds one of them would be a
    /// guess, so the hit opens the note as before.
    #[tokio::test]
    async fn words_said_in_different_rows_give_no_row() {
        let db = db().await;
        let p = db.pool();
        meeting(
            p,
            "Split",
            r#"[{"text":"the budget first","timestamp":0},{"text":"then the deadline","timestamp":5}]"#,
        )
        .await;

        let hits = search(p, "budget deadline", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].transcript_row, None);
    }

    /// A hit in what the person typed opens their notes, not a row.
    #[tokio::test]
    async fn a_body_match_opens_without_a_row() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(p, "Typed", r#"[{"text":"the budget again","timestamp":3}]"#).await;
        update(
            p,
            id,
            &NoteUpdate {
                content: Some("My budget note".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let hits = search(p, "budget", 10).await.unwrap();
        assert_eq!(hits[0].transcript_row, None);
        assert!(hits[0].snippet.starts_with("My "), "{}", hits[0].snippet);
    }

    /// The row index has the transcript index's tokenizer (KNEG-405): "har"
    /// is not "här", so a search for one names the row with it, not the first
    /// row with either.
    #[tokio::test]
    async fn a_row_is_found_by_its_swedish_letters() {
        let db = db().await;
        let p = db.pool();
        meeting(
            p,
            "Svenska",
            r#"[{"text":"Vi har en plan","timestamp":0},{"text":"Vi ses här","timestamp":4}]"#,
        )
        .await;

        for (query, index) in [("här", 1), ("har", 0)] {
            let hits = search(p, query, 10).await.unwrap();
            assert_eq!(
                hits[0].transcript_row.as_ref().map(|row| row.index),
                Some(index),
                "{query:?}"
            );
        }
    }

    /// A transcript that isn't a list of segments has no rows, so a hit in it
    /// names none: plain text from an old import, and an array the Transcript
    /// tab can't read either.
    #[tokio::test]
    async fn a_legacy_or_unparseable_transcript_gives_no_row() {
        let db = db().await;
        let p = db.pool();
        meeting(p, "Legacy", "a plain elephant transcript").await;
        meeting(
            p,
            "Mixed",
            r#"[null,{"text":"a mixed giraffe","timestamp":1}]"#,
        )
        .await;

        for query in ["elephant", "giraffe"] {
            let hits = search(p, query, 10).await.unwrap();
            assert_eq!(hits.len(), 1, "{query:?}");
            assert_eq!(hits[0].transcript_row, None, "{query:?}");
        }
    }

    /// KNEG-408. Both search indexes read a segment's `text` alone, so a word
    /// held only in its timed `words` -- which a note never shows on its own
    /// -- finds nothing, and the words beside it change nothing about a hit.
    #[tokio::test]
    async fn timed_words_are_not_searched() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(
            p,
            "Worded",
            r#"[{"text":"Hej då.","timestamp":1.0,"endTimestamp":2.0,
                 "words":[{"text":"Hej","start":1.0,"end":1.3},{"text":"giraffe","start":1.4,"end":1.8}]}]"#,
        )
        .await;

        assert!(search(p, "giraffe", 10).await.unwrap().is_empty());
        let hits = search(p, "Hej", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id);
        assert_eq!(hits[0].snippet, "[Hej] då.");
        assert_eq!(
            hits[0].transcript_row,
            Some(SearchHitRow {
                index: 0,
                start_seconds: Some(1.0),
                speaker: None,
            })
        );
    }

    /// A row with no timestamp is still the row the words are in. It is named
    /// with no time rather than dropped or put at 0:00.
    #[tokio::test]
    async fn a_row_without_a_time_is_still_named() {
        let db = db().await;
        let p = db.pool();
        meeting(
            p,
            "Untimed",
            r#"[{"text":"first"},{"text":"the zebra crossing"}]"#,
        )
        .await;

        let hits = search(p, "zebra", 10).await.unwrap();
        assert_eq!(
            hits[0].transcript_row,
            Some(SearchHitRow {
                index: 1,
                start_seconds: None,
                speaker: None,
            })
        );
    }

    /* --------------------------------------------- what a named speaker said */

    const TWO_SPEAKERS: &str = r#"[
        {"text":"Let us start with the budget.","timestamp":1.0,"speaker":"speaker_0"},
        {"text":"The roadmap comes first.","timestamp":5.0,"speaker":"speaker_1"},
        {"text":"Then the budget again.","timestamp":9.0,"speaker":"speaker_1"}]"#;

    #[tokio::test]
    async fn a_speakers_name_finds_what_they_said() {
        // KNEG-538. Nobody says "Anna"; she is the name given to speaker_1.
        let db = db().await;
        let p = db.pool();
        let id = meeting(p, "Planning", TWO_SPEAKERS).await;
        assert!(search(p, "anna", 10).await.unwrap().is_empty());

        crate::speakers::rename(p, id, "speaker_1", "Anna Berg")
            .await
            .unwrap();

        let hits = search(p, "anna", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, id);
        assert_eq!(
            hits[0].transcript_row,
            Some(SearchHitRow {
                index: 1,
                start_seconds: Some(5.0),
                speaker: Some("Anna Berg".to_owned()),
            })
        );

        // Her name and a word: the row she said it in, not the first row
        // anyone said it in.
        let hits = search(p, "anna budget", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "Then the [budget] again.");
        assert_eq!(
            hits[0].transcript_row.as_ref().map(|row| row.index),
            Some(2)
        );

        // A word she never said is not hers.
        assert!(search(p, "anna start", 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_voice_remembered_once_is_found_by_name_in_a_later_meeting() {
        // KNEG-538 part 2. Nobody names anyone in these meetings: Known voices
        // recognises speaker_1 as a remembered voice, its save writes her name
        // into the note's speaker mapping, and part 1's index finds her lines
        // by it. This runs the note save that runs Known voices, with the
        // switch set here; in this build nothing can set it (KNEG-319).
        use crate::known_voices as voices;
        let db = db().await;
        let p = db.pool();
        kw_storage::settings::set(p, voices::KNOWN_VOICES_ENABLED_KEY, &true)
            .await
            .unwrap();
        let unit = |axis: usize| {
            let mut v = vec![0.0_f32; voices::DIM];
            if let Some(x) = v.get_mut(axis) {
                *x = 1.0;
            }
            v
        };
        let stored: Vec<u8> = unit(0).iter().flat_map(|x| x.to_le_bytes()).collect();
        let voice: i64 = sqlx::query_scalar(
            "INSERT INTO speaker_profiles(display_name, embedding, model_id, embedding_format, speech_seconds) \
             VALUES ('Ada Lind', ?, ?, ?, 5.0) RETURNING id",
        )
        .bind(stored)
        .bind(voices::MODEL_ID)
        .bind(voices::FORMAT)
        .fetch_one(p)
        .await
        .unwrap();
        let later_meeting = |title: &'static str| async move {
            let sample = |speaker: &str, axis: usize| voices::Sample {
                speaker_id: speaker.into(),
                embedding: unit(axis),
                chunks: vec![unit(axis)],
                seconds: 5.0,
            };
            let analysis = voices::Analysis {
                // speaker_0 sounds like nobody remembered; speaker_1 like Ada.
                samples: vec![sample("speaker_0", 1), sample("speaker_1", 0)],
                generation: voices::generation(p).await.unwrap(),
                source: None,
                warning: None,
            };
            let note = NewNote {
                title: title.into(),
                note_type: Some("meeting".into()),
                transcript: Some(TWO_SPEAKERS.into()),
                ..Default::default()
            };
            let policy = voices::Policy {
                threshold: 0.9,
                margin: 0.1,
                min_seconds: 3.0,
                recover_fragments: false,
            };
            create_with_voices_policy(p, &note, None, &analysis, Some(policy), None)
                .await
                .unwrap()
        };

        let first = later_meeting("Planning").await;
        let hits = search(p, "ada budget", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, first);
        assert_eq!(
            hits[0].transcript_row,
            Some(SearchHitRow {
                index: 2,
                start_seconds: Some(9.0),
                speaker: Some("Ada Lind".to_owned()),
            })
        );
        // The speaker who matched no voice stays unnamed: her words are not Ada's.
        assert!(search(p, "ada start", 10).await.unwrap().is_empty());

        // Renaming the voice keeps the name each note already shows, as the
        // Transcript tab does (known_voices' own test of rename), and a
        // meeting saved afterwards carries the new name.
        voices::rename(p, voice, "Ada Berg").await.unwrap();
        assert!(search(p, "berg", 10).await.unwrap().is_empty());
        let second = later_meeting("Planning again").await;
        let hits = search(p, "berg budget", 10).await.unwrap();
        assert_eq!(hits.iter().map(|h| h.id).collect::<Vec<_>>(), vec![second]);
        assert_eq!(search(p, "lind budget", 10).await.unwrap().len(), 1);

        // A name typed for that speaker in a note wins, and search follows it.
        crate::speakers::rename(p, first, "speaker_1", "Bodil")
            .await
            .unwrap();
        assert!(search(p, "lind", 10).await.unwrap().is_empty());
        assert_eq!(search(p, "bodil budget", 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_rename_and_a_removed_name_change_what_is_found() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(p, "Planning", TWO_SPEAKERS).await;
        crate::speakers::rename(p, id, "speaker_1", "Anna")
            .await
            .unwrap();
        crate::speakers::rename(p, id, "speaker_1", "Bodil")
            .await
            .unwrap();
        assert!(search(p, "anna", 10).await.unwrap().is_empty());
        assert_eq!(search(p, "bodil", 10).await.unwrap().len(), 1);

        crate::speakers::rename(p, id, "speaker_1", "")
            .await
            .unwrap();
        assert!(search(p, "bodil", 10).await.unwrap().is_empty());
        // The words are still found, with no name on the row.
        let hits = search(p, "roadmap", 10).await.unwrap();
        assert_eq!(
            hits[0]
                .transcript_row
                .as_ref()
                .map(|row| row.speaker.clone()),
            Some(None)
        );
    }

    #[tokio::test]
    async fn a_name_given_before_the_transcript_is_rewritten_still_finds_the_rows() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(p, "Planning", TWO_SPEAKERS).await;
        crate::speakers::rename(p, id, "speaker_0", "Carl")
            .await
            .unwrap();
        sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
            .bind(r#"[{"text":"A new first line.","timestamp":2.0,"speaker":"speaker_0"}]"#)
            .bind(id)
            .execute(p)
            .await
            .unwrap();

        let hits = search(p, "carl", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet, "A new first line.");
    }

    #[tokio::test]
    async fn a_name_typed_on_the_segment_is_found_and_a_placeholder_is_not() {
        let db = db().await;
        let p = db.pool();
        meeting(
            p,
            "Imported",
            r#"[{"text":"Typed name.","timestamp":1.0,"speakerName":"Dagny"},
                {"text":"Generated name.","timestamp":2.0,"speakerName":"Edvard","speakerIsPlaceholder":true}]"#,
        )
        .await;

        assert_eq!(search(p, "dagny", 10).await.unwrap().len(), 1);
        assert!(search(p, "edvard", 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn notes_a_speaker_spoke_in_come_before_notes_that_mention_the_name() {
        let db = db().await;
        let p = db.pool();
        let spoke = meeting(p, "Spoke", TWO_SPEAKERS).await;
        crate::speakers::rename(p, spoke, "speaker_0", "Frida")
            .await
            .unwrap();
        let mentioned = meeting(
            p,
            "Mentioned",
            r#"[{"text":"Frida could not come.","timestamp":1.0}]"#,
        )
        .await;

        let hits = search(p, "frida", 10).await.unwrap();
        assert_eq!(
            hits.iter().map(|hit| hit.id).collect::<Vec<_>>(),
            [spoke, mentioned]
        );
        // One hit a note, even when it is found both ways.
        assert_eq!(search(p, "frida", 1).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_trashed_notes_speaker_is_not_found() {
        let db = db().await;
        let p = db.pool();
        let id = meeting(p, "Planning", TWO_SPEAKERS).await;
        crate::speakers::rename(p, id, "speaker_0", "Gustav")
            .await
            .unwrap();
        sqlx::query("UPDATE notes SET trashed_at = CURRENT_TIMESTAMP WHERE id = ?")
            .bind(id)
            .execute(p)
            .await
            .unwrap();
        assert!(search(p, "gustav", 10).await.unwrap().is_empty());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod voice_save_tests {
    use super::*;
    use crate::known_voices::{self as voices, Policy, Sample};
    #[tokio::test]
    async fn voice_write_failure_rolls_back_only_analysis_and_keeps_the_note() {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        kw_storage::settings::set(db.pool(), voices::KNOWN_VOICES_ENABLED_KEY, &true)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER fail_voice BEFORE INSERT ON note_voice_sources BEGIN SELECT RAISE(ABORT, 'fixture failure'); END").execute(db.pool()).await.unwrap();
        let mut vector = vec![0.0; voices::DIM];
        if let Some(first) = vector.first_mut() {
            *first = 1.0;
        }
        let sample = Sample {
            speaker_id: "speaker_0".into(),
            chunks: vec![vector.clone()],
            embedding: vector,
            seconds: 5.0,
        };
        let note = NewNote {
            title: "meeting".into(),
            transcript: Some(r#"[{"text":"hello","speaker":"speaker_0"}]"#.into()),
            ..Default::default()
        };
        let id = create_with_voices_policy(
            db.pool(),
            &note,
            None,
            &voices::Analysis {
                samples: vec![sample],
                generation: voices::generation(db.pool()).await.unwrap(),
                source: Some(voices::Source {
                    storage_key: "meeting.wav".into(),
                    sha256: "a".repeat(64),
                    pipeline: voices::MODEL_ID.into(),
                    duration: 5.0,
                    turns: vec![],
                }),
                warning: None,
            },
            Some(Policy {
                threshold: 0.9,
                margin: 0.1,
                min_seconds: 3.0,
                recover_fragments: false,
            }),
            None,
        )
        .await
        .unwrap();
        let saved = get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(saved.transcript, note.transcript);
        assert!(saved
            .recording_details
            .unwrap()
            .contains("Known voices could not be saved"));
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM note_speaker_embeddings")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
