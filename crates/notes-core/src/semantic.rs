//! Search by meaning (KNEG-73): one vector per transcript row, and the rows
//! whose vectors lie closest to a question's.
//!
//! The vectors come from a local embedding model the application runs; this
//! module neither knows nor cares which, beyond the model id each vector was
//! made with. It holds the three rules the index lives by:
//!
//! * **A vector belongs to the text it was made from.** Each is stored with a
//!   hash of its row's text, never the text itself, so the index adds no copy of
//!   a transcript. A row whose text has changed since is pending again, and a hit
//!   whose text no longer matches its vector is not returned.
//! * **Only notes a person can open are indexed or found.** Notes in Trash are
//!   left out of both; a deleted note's vectors go with it (`ON DELETE CASCADE`).
//! * **One model at a time.** Vectors from another model are not comparable and
//!   are pruned, so changing the model rebuilds the index.
//!
//! Ranking is brute force: every vector, one cosine each. At a few thousand rows
//! of 1024 dimensions that is a few million multiplications, well under the
//! time the query's own embedding takes; an approximate index would be a large
//! dependency for nothing a person would notice.

use crate::note_error::NoteError;
use std::collections::{HashMap, VecDeque};

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use ts_rs::TS;

use crate::transcript::{self, NoteMeta};

#[cfg(test)]
thread_local! {
    static PARSED_TRANSCRIPTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A row waiting for its vector.
#[derive(Clone)]
pub struct PendingRow {
    pub note_id: i64,
    pub row_index: usize,
    pub text: String,
    pub hash: String,
}

impl std::fmt::Debug for PendingRow {
    /// Shape, never words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingRow")
            .field("note_id", &self.note_id)
            .field("row_index", &self.row_index)
            .finish_non_exhaustive()
    }
}

/// How far the index has got, for the screen.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct IndexCounts {
    /// Rows with a current vector.
    pub indexed: usize,
    /// Rows with text, in notes not in Trash.
    pub total: usize,
}

/// A row found by meaning.
#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MeaningHit {
    pub note_id: i64,
    pub title: String,
    /// The row's position in the stored transcript: `TranscriptRow::index`.
    pub row_index: usize,
    pub start_seconds: Option<f64>,
    pub text: String,
    /// Cosine similarity, -1 to 1; higher is closer.
    pub score: f32,
}

impl std::fmt::Debug for MeaningHit {
    /// Shape, never words.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MeaningHit")
            .field("note_id", &self.note_id)
            .field("row_index", &self.row_index)
            .field("score", &self.score)
            .finish_non_exhaustive()
    }
}

/// The hash a vector is stored with: of the row's text, exactly as stored.
#[must_use]
pub fn text_hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// A vector as stored: little-endian `f32`s.
#[must_use]
pub fn encode(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A stored vector, or `None` when its bytes are not whole `f32`s.
#[must_use]
pub fn decode(bytes: &[u8]) -> Option<Vec<f32>> {
    let (chunks, rest) = bytes.as_chunks::<4>();
    rest.is_empty().then(|| {
        chunks
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect()
    })
}

/// Cosine similarity, or `None` for vectors of different lengths or no length.
#[must_use]
pub fn cosine(a: &[f32], b: &[f32]) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let (mut dot, mut aa, mut bb) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (f64::from(*x), f64::from(*y));
        dot += x * y;
        aa += x * x;
        bb += y * y;
    }
    if aa == 0.0 || bb == 0.0 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    Some((dot / (aa.sqrt() * bb.sqrt())) as f32)
}

/// A note's rows on the Transcript tab's clock (KNEG-590). An unreadable
/// transcript has no rows: the tab could not open a hit on it either.
fn note_rows(
    note_id: i64,
    transcript: &str,
    created_at: Option<String>,
) -> Vec<(i64, usize, String, Option<f64>)> {
    #[cfg(test)]
    PARSED_TRANSCRIPTS.with(|count| count.set(count.get() + 1));
    let Ok(segments) = transcript::parse_stored(Some(transcript)) else {
        return Vec::new();
    };
    let note = NoteMeta {
        created_at,
        ..Default::default()
    };
    let starts = transcript::row_starts_seconds(&segments, &note);
    segments
        .into_iter()
        .zip(starts)
        .enumerate()
        .filter_map(|(row_index, (segment, start))| {
            (!segment.text.trim().is_empty()).then_some((note_id, row_index, segment.text, start))
        })
        .collect()
}

/// Every row with text in every note not in Trash: `(note, row, text, start)`.
async fn rows(pool: &SqlitePool) -> Result<Vec<(i64, usize, String, Option<f64>)>, NoteError> {
    let notes: Vec<(i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, transcript, created_at FROM notes WHERE trashed_at IS NULL AND transcript IS NOT NULL",
    )
    .fetch_all(pool)
    .await
    ?;
    let mut out = Vec::new();
    for (note_id, transcript, created_at) in notes {
        out.extend(note_rows(note_id, &transcript, created_at));
    }
    Ok(out)
}

/// The stored hashes for `model`, by note and row.
async fn hashes(
    pool: &SqlitePool,
    model: &str,
) -> Result<HashMap<(i64, usize), String>, NoteError> {
    let stored: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT note_id, row_index, text_hash FROM note_row_vectors WHERE model = ?",
    )
    .bind(model)
    .fetch_all(pool)
    .await?;
    Ok(stored
        .into_iter()
        .filter_map(|(note, row, hash)| Some(((note, usize::try_from(row).ok()?), hash)))
        .collect())
}

/// One indexing pass over the rows waiting for a vector (KNEG-589): notes are
/// read in id order a few at a time, each parsed once, and their pending rows
/// handed out in batches. The queue holds a page's rows, or one long meeting,
/// rather than the library.
///
/// Queued rows need no re-check: after an edit, a row is stored with its old
/// text's hash, so the edited row is pending next pass and search skips that
/// mismatch. Store skips deleted notes; search filters trashed notes, and
/// later prunes remove their vectors.
#[derive(Debug)]
pub struct PendingPass {
    model: String,
    last_note_id: Option<i64>,
    queued: VecDeque<PendingRow>,
    exhausted: bool,
}

const NOTE_PAGE_SIZE: i64 = 16;

impl PendingPass {
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            last_note_id: None,
            queued: VecDeque::new(),
            exhausted: false,
        }
    }

    /// Up to `limit` more pending rows, in (note_id, row_index) order. Reads
    /// further notes only when the rows already read are used up. Empty once
    /// the pass has reached the last note.
    pub async fn next(
        &mut self,
        pool: &SqlitePool,
        limit: usize,
    ) -> Result<Vec<PendingRow>, NoteError> {
        let mut out = Vec::new();
        while out.len() < limit {
            if self.queued.is_empty() {
                if self.exhausted {
                    break;
                }
                self.refill(pool).await?;
            }
            let take = (limit - out.len()).min(self.queued.len());
            out.extend(self.queued.drain(..take));
        }
        Ok(out)
    }

    async fn refill(&mut self, pool: &SqlitePool) -> Result<(), NoteError> {
        let query = match self.last_note_id {
            Some(_) => "SELECT id, transcript, created_at FROM notes WHERE trashed_at IS NULL AND transcript IS NOT NULL AND id > ? ORDER BY id LIMIT ?",
            None => "SELECT id, transcript, created_at FROM notes WHERE trashed_at IS NULL AND transcript IS NOT NULL ORDER BY id LIMIT ?",
        };
        let mut query = sqlx::query_as::<_, (i64, String, Option<String>)>(query);
        if let Some(last) = self.last_note_id {
            query = query.bind(last);
        }
        let notes = query.bind(NOTE_PAGE_SIZE).fetch_all(pool).await?;
        let (Some(first), Some(last)) = (notes.first(), notes.last()) else {
            self.exhausted = true;
            return Ok(());
        };
        let last_id = last.0;
        let stored: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT note_id, row_index, text_hash FROM note_row_vectors WHERE model = ? AND note_id BETWEEN ? AND ?",
        )
        .bind(&self.model)
        .bind(first.0)
        .bind(last_id)
        .fetch_all(pool)
        .await
        ?;
        let stored: HashMap<_, _> = stored
            .into_iter()
            .filter_map(|(note, row, hash)| Some(((note, usize::try_from(row).ok()?), hash)))
            .collect();
        for (note_id, transcript, created_at) in notes {
            self.queued.extend(
                note_rows(note_id, &transcript, created_at)
                    .into_iter()
                    .filter_map(|(note_id, row_index, text, _)| {
                        let hash = text_hash(&text);
                        (stored.get(&(note_id, row_index)) != Some(&hash)).then_some(PendingRow {
                            note_id,
                            row_index,
                            text,
                            hash,
                        })
                    }),
            );
        }
        self.last_note_id = Some(last_id);
        Ok(())
    }
}

/// How many rows have a current vector for `model`, of how many could.
pub async fn counts(pool: &SqlitePool, model: &str) -> Result<IndexCounts, NoteError> {
    let stored = hashes(pool, model).await?;
    let all = rows(pool).await?;
    let indexed = all
        .iter()
        .filter(|(note, row, text, _)| stored.get(&(*note, *row)) == Some(&text_hash(text)))
        .count();
    Ok(IndexCounts {
        indexed,
        total: all.len(),
    })
}

/// The index's generation. Work is started under one and stored under it.
pub async fn generation(pool: &SqlitePool) -> Result<i64, NoteError> {
    sqlx::query_scalar("SELECT generation FROM semantic_index WHERE id = 1")
        .fetch_one(pool)
        .await
        .map_err(NoteError::from)
}

/// Move the generation on, so nothing started before now is stored.
pub async fn invalidate(pool: &SqlitePool) -> Result<(), NoteError> {
    sqlx::query("UPDATE semantic_index SET generation = generation + 1 WHERE id = 1")
        .execute(pool)
        .await
        .map(|_| ())
        .map_err(NoteError::from)
}

/// Store vectors for `model`, replacing whatever each row had, but only while
/// the index is still at `generation`, the one the batch was started under: a
/// batch that finishes after search by meaning was turned off or removed
/// stores nothing. Each insert checks the generation itself, so a clear
/// cannot fall between the check and the write. Returns how many were stored.
pub async fn store(
    pool: &SqlitePool,
    model: &str,
    generation: i64,
    made: &[(PendingRow, Vec<f32>)],
) -> Result<u64, NoteError> {
    let mut tx = pool.begin().await?;
    let mut stored = 0;
    for (row, vector) in made {
        let index = i64::try_from(row.row_index)?;
        // A note deleted while its rows were being embedded is skipped, not an error.
        stored += sqlx::query(
            "INSERT INTO note_row_vectors(note_id, row_index, model, text_hash, vector)
             SELECT ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM notes WHERE id = ?)
               AND (SELECT generation FROM semantic_index WHERE id = 1) = ?
             ON CONFLICT(note_id, row_index) DO UPDATE SET
               model = excluded.model, text_hash = excluded.text_hash, vector = excluded.vector",
        )
        .bind(row.note_id)
        .bind(index)
        .bind(model)
        .bind(&row.hash)
        .bind(encode(vector))
        .bind(row.note_id)
        .bind(generation)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    }
    tx.commit().await.map_err(NoteError::Commit)?;
    Ok(stored)
}

/// The most vectors one prune removes, about 2 MB to overwrite. A longer write,
/// or several back to back, would hold up the other saves in the application.
const PRUNE_LIMIT: i64 = 500;

/// Remove vectors that can no longer be found: another model's, a note's in
/// Trash, and rows past the end of a transcript that got shorter. Returns how
/// many went, at most `PRUNE_LIMIT`; the next pass goes on.
///
/// There is nearly always nothing to remove, and a `DELETE` takes the write lock
/// before it looks, so a read looks first. A note that comes back from Trash
/// between the two may lose its vectors, and the pass that follows makes them
/// again.
pub async fn prune(pool: &SqlitePool, model: &str) -> Result<u64, NoteError> {
    // Without `MATERIALIZED` SQLite would measure a transcript again for each
    // of its rows, which takes seconds for a long meeting.
    let stale: Vec<i64> = sqlx::query_scalar(
        "WITH lengths(note_id, row_count) AS MATERIALIZED (
           SELECT id, CASE WHEN trashed_at IS NULL AND json_valid(transcript)
                                AND json_type(transcript) = 'array'
                           THEN json_array_length(transcript) ELSE 0 END
           FROM notes)
         SELECT v.rowid FROM note_row_vectors v JOIN lengths l ON l.note_id = v.note_id
         WHERE v.model <> ? OR v.row_index >= l.row_count LIMIT ?",
    )
    .bind(model)
    .bind(PRUNE_LIMIT)
    .fetch_all(pool)
    .await?;
    if stale.is_empty() {
        return Ok(0);
    }
    // SQLite takes no list as a parameter, so the rows go in as a JSON array.
    sqlx::query("DELETE FROM note_row_vectors WHERE rowid IN (SELECT value FROM json_each(?))")
        .bind(serde_json::to_string(&stale)?)
        .execute(pool)
        .await
        .map(|done| done.rows_affected())
        .map_err(NoteError::from)
}

/// Remove the whole index, moving the generation on in the same transaction
/// so a batch still in flight cannot fill it again.
pub async fn clear(pool: &SqlitePool) -> Result<u64, NoteError> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE semantic_index SET generation = generation + 1 WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    let removed = sqlx::query("DELETE FROM note_row_vectors")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await.map_err(NoteError::Commit)?;
    Ok(removed)
}

/// The `limit` rows closest to `query`, at least `min_score` close, at most
/// two from any one note so one long meeting does not fill the list. A row
/// whose text changed after its vector was made is left out.
pub async fn search(
    pool: &SqlitePool,
    model: &str,
    query: &[f32],
    limit: usize,
    min_score: f32,
) -> Result<Vec<MeaningHit>, NoteError> {
    let stored: Vec<(i64, i64, String, Vec<u8>)> = sqlx::query_as(
        "SELECT v.note_id, v.row_index, v.text_hash, v.vector FROM note_row_vectors v
         JOIN notes n ON n.id = v.note_id WHERE v.model = ? AND n.trashed_at IS NULL",
    )
    .bind(model)
    .fetch_all(pool)
    .await?;
    let mut scored: Vec<(f32, i64, usize, String)> = stored
        .into_iter()
        .filter_map(|(note, row, hash, bytes)| {
            let score = cosine(query, &decode(&bytes)?)?;
            (score >= min_score).then_some((score, note, usize::try_from(row).ok()?, hash))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));

    let current: HashMap<(i64, usize), (String, Option<f64>)> = rows(pool)
        .await?
        .into_iter()
        .map(|(note, row, text, start)| ((note, row), (text, start)))
        .collect();
    let titles: HashMap<i64, String> =
        sqlx::query_as::<_, (i64, String)>("SELECT id, title FROM notes WHERE trashed_at IS NULL")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();

    let mut per_note: HashMap<i64, usize> = HashMap::new();
    let mut hits = Vec::new();
    for (score, note_id, row_index, hash) in scored {
        if hits.len() >= limit {
            break;
        }
        let Some((text, start)) = current.get(&(note_id, row_index)) else {
            continue;
        };
        if text_hash(text) != hash {
            continue;
        }
        let taken = per_note.entry(note_id).or_insert(0);
        if *taken >= 2 {
            continue;
        }
        *taken += 1;
        hits.push(MeaningHit {
            note_id,
            title: titles.get(&note_id).cloned().unwrap_or_default(),
            row_index,
            start_seconds: *start,
            text: text.clone(),
            score,
        });
    }
    Ok(hits)
}

#[cfg(test)]
#[path = "semantic_tests.rs"]
mod tests;
