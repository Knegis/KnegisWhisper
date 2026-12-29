//! Dictation history.
//!
//! One row per dictation attempt, including the failures — a transcription that
//! errored is more useful in the history than absent from it, because it is the
//! only way the user can retry or see why nothing was inserted.
//!
//! Three rules are enforced here rather than left to callers:
//!
//! * History can be switched off. When it is, [`record`] is not called at all;
//!   nothing writes a row "just in case".
//! * `raw_text` — the transcript before cleanup — is stored only when the caller
//!   passes it. The default is not to keep it.
//! * **A transcript never reaches a log.** [`Transcription`] implements `Debug`
//!   by hand and prints lengths rather than words, because a transcript
//!   otherwise escapes through anything that derives `Debug` and holds one.
//!
//! ## One owner per table
//!
//! This module and a `notes-core::history` briefly both read and wrote this
//! table, each with its own row type, one used by the Tauri commands and the
//! other by the local API. They have been merged here: the schema and
//! `settings.rs` already live in this crate, and `notes-core` should stay about
//! notes. Two types for one table is how a column comes to mean two things.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use ts_rs::TS;

use crate::StorageError;

/// The largest page anything may ask for.
///
/// A caller asking for everything would have this process hold the whole table
/// in memory to serialise it.
pub const MAX_LIMIT: i64 = 500;

/// The `error_code` of a completed dictation whose recording reached the most a
/// dictation keeps: the text is of the part that was kept, and `error_message`
/// says how much (KNEG-602).
pub const CUT_SHORT: &str = "truncated";

/// How a dictation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Completed,
    Failed,
    Cancelled,
}

impl Status {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A new history entry.
#[derive(Debug, Clone, Default)]
pub struct NewTranscription {
    /// The text that was inserted, after any cleanup.
    pub text: String,
    /// The transcript before cleanup, if the user asked to keep it.
    pub raw_text: Option<String>,
    pub has_audio: bool,
    pub audio_duration_ms: Option<i64>,
    /// Provider id, e.g. `berget`. Never a credential.
    pub provider: Option<String>,
    pub model: Option<String>,
    /// Why a failed row failed. On a completed row, with `error_code`
    /// [`CUT_SHORT`], what the row should say of a dictation cut short.
    pub error_message: Option<String>,
    pub error_code: Option<String>,
    /// The dictation intent, so a retry re-runs the same route.
    pub route_kind: Option<String>,
}

/// A stored history entry.
///
/// Serialised in camelCase because that is what `apps/desktop/src/lib/ipc.ts`
/// declares. They disagreed once — the struct had no `rename_all`, so it sent
/// `error_message` where the UI read `errorMessage`, and a failed dictation
/// rendered as "(empty)" instead of its reason.
#[derive(Clone, FromRow, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
pub struct Transcription {
    pub id: i64,
    pub text: String,
    pub raw_text: Option<String>,
    pub created_at: Option<String>,
    pub has_audio: bool,
    pub audio_duration_ms: Option<i64>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub error_message: Option<String>,
    pub error_code: Option<String>,
    pub route_kind: Option<String>,
}

impl std::fmt::Debug for Transcription {
    /// Shape, never words. See the module comment.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transcription")
            .field("id", &self.id)
            .field("text_chars", &self.text.chars().count())
            .field("has_raw_text", &self.raw_text.is_some())
            .field("has_audio", &self.has_audio)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("status", &self.status)
            .field("error_code", &self.error_code)
            .finish_non_exhaustive()
    }
}

/// Every column, in one place, so the two queries cannot select different sets.
const COLUMNS: &str = "id, text, raw_text, created_at, has_audio, audio_duration_ms, \
                       provider, model, status, error_message, error_code, route_kind";

/// Insert a history entry, returning its id.
pub async fn record(
    pool: &SqlitePool,
    entry: &NewTranscription,
    status: Status,
) -> Result<i64, StorageError> {
    insert(pool, entry, status, None)
        .await?
        .ok_or_else(|| sqlx::Error::RowNotFound.into())
}

/// Check retention in the same statement as the insert. A setting changed
/// during cleanup or paste takes precedence over an earlier snapshot.
pub async fn record_dictation(
    pool: &SqlitePool,
    entry: &NewTranscription,
    status: Status,
    history_key: &str,
    raw_key: &str,
) -> Result<Option<i64>, StorageError> {
    insert(pool, entry, status, Some((history_key, raw_key))).await
}

async fn insert(
    pool: &SqlitePool,
    entry: &NewTranscription,
    status: Status,
    retention: Option<(&str, &str)>,
) -> Result<Option<i64>, StorageError> {
    let id = sqlx::query_scalar(
        "INSERT INTO transcriptions
            (text, raw_text, has_audio, audio_duration_ms, provider, model,
             status, error_message, error_code, route_kind)
         SELECT ?, CASE WHEN ? IS NULL OR EXISTS(
             SELECT 1 FROM settings WHERE key=? AND trim(value)='true'
         ) THEN ? END, ?, ?, ?, ?, ?, ?, ?, ?
         WHERE NOT EXISTS(SELECT 1 FROM settings WHERE key=? AND trim(value) IS NOT 'true')
         RETURNING id",
    )
    .bind(&entry.text)
    .bind(retention.map(|(_, raw)| raw))
    .bind(retention.map(|(_, raw)| raw))
    .bind(&entry.raw_text)
    .bind(i64::from(entry.has_audio))
    .bind(entry.audio_duration_ms)
    .bind(&entry.provider)
    .bind(&entry.model)
    .bind(status.as_str())
    .bind(&entry.error_message)
    .bind(&entry.error_code)
    .bind(&entry.route_kind)
    .bind(retention.map(|(enabled, _)| enabled))
    .fetch_optional(pool)
    .await?;

    Ok(id)
}

pub const DELIVERY_UNCONFIRMED: &str = "delivery-unconfirmed";

/// Finish a staged paste in place. A cleared history row must never be recreated.
pub async fn finish_delivery(
    pool: &SqlitePool,
    id: i64,
    status: Status,
    message: Option<&str>,
    code: Option<&str>,
) -> Result<bool, StorageError> {
    let result = sqlx::query(
        "UPDATE transcriptions SET status=?,error_message=?,error_code=?
        WHERE id=? AND error_code=? AND route_kind='dictation'",
    )
    .bind(status.as_str())
    .bind(message)
    .bind(code)
    .bind(id)
    .bind(DELIVERY_UNCONFIRMED)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Put a retried dictation's text on the row that says it failed.
///
/// `false` when there is nothing to put it on: the row was deleted, or history
/// is off now. Neither may be undone by a retry (KNEG-706).
pub async fn recover_dictation(
    pool: &SqlitePool,
    id: i64,
    entry: &NewTranscription,
    history_key: &str,
    raw_key: &str,
) -> Result<bool, StorageError> {
    let result = sqlx::query(
        "UPDATE transcriptions
            SET text=?, provider=?, model=?, status=?, error_message=?, error_code=?,
                raw_text=CASE WHEN EXISTS(
                    SELECT 1 FROM settings WHERE key=? AND trim(value)='true'
                ) THEN ? END
          WHERE id=? AND status=? AND text='' AND route_kind='dictation'
            AND NOT EXISTS(SELECT 1 FROM settings WHERE key=? AND trim(value) IS NOT 'true')",
    )
    .bind(&entry.text)
    .bind(&entry.provider)
    .bind(&entry.model)
    .bind(Status::Completed.as_str())
    .bind(&entry.error_message)
    .bind(&entry.error_code)
    .bind(raw_key)
    .bind(&entry.raw_text)
    .bind(id)
    .bind(Status::Failed.as_str())
    .bind(history_key)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// The most recent entries, newest first.
///
/// `after` is a cursor: rows with an id below it. Ids are monotonic and
/// newest-first is id-descending, so a page stays stable while new dictations
/// arrive — which an offset would not. `limit` is clamped rather than trusted,
/// because it arrives from a frontend or from an HTTP query.
pub async fn recent(
    pool: &SqlitePool,
    limit: i64,
    after: Option<i64>,
) -> Result<Vec<Transcription>, StorageError> {
    let limit = limit.clamp(1, MAX_LIMIT);

    recent_rows(pool, limit, after).await
}

/// A page of [`recent`], and whether at least one more entry follows it.
pub async fn recent_page(
    pool: &SqlitePool,
    limit: i64,
    after: Option<i64>,
) -> Result<(Vec<Transcription>, bool), StorageError> {
    let limit = limit.clamp(1, MAX_LIMIT);
    let mut rows = recent_rows(pool, limit + 1, after).await?;
    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    Ok((rows, has_more))
}

async fn recent_rows(
    pool: &SqlitePool,
    row_limit: i64,
    after: Option<i64>,
) -> Result<Vec<Transcription>, StorageError> {
    let rows = match after {
        Some(after) => {
            let sql = format!(
                "SELECT {COLUMNS} FROM transcriptions WHERE id < ? ORDER BY id DESC LIMIT ?"
            );
            sqlx::query_as::<_, Transcription>(&sql)
                .bind(after)
                .bind(row_limit)
                .fetch_all(pool)
                .await?
        }
        None => {
            let sql = format!("SELECT {COLUMNS} FROM transcriptions ORDER BY id DESC LIMIT ?");
            sqlx::query_as::<_, Transcription>(&sql)
                .bind(row_limit)
                .fetch_all(pool)
                .await?
        }
    };

    Ok(rows)
}

/// One entry.
pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<Transcription>, StorageError> {
    let sql = format!("SELECT {COLUMNS} FROM transcriptions WHERE id = ?");
    Ok(sqlx::query_as::<_, Transcription>(&sql)
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// Delete one entry. Returns whether a row was removed.
///
/// Deleting means deleting: the row goes, rather than gaining a flag. A
/// "deleted" transcript still on disk is not what anyone means by deleted.
pub async fn delete(pool: &SqlitePool, id: i64) -> Result<bool, StorageError> {
    Ok(erase_history(pool, Some(id)).await? != 0)
}

/// Delete every entry. Returns how many were removed.
pub async fn clear(pool: &SqlitePool) -> Result<u64, StorageError> {
    erase_history(pool, None).await
}

async fn erase_history(pool: &SqlitePool, id: Option<i64>) -> Result<u64, StorageError> {
    use crate::erase::Indexes;
    let mut tx = pool.begin().await?;
    let query = match id {
        Some(id) => sqlx::query("DELETE FROM transcriptions WHERE id = ?").bind(id),
        None => sqlx::query("DELETE FROM transcriptions"),
    };
    let result = query.execute(&mut *tx).await?;
    // Clearing an already empty history still removes pre-upgrade copies.
    Indexes::Dictations.erase(&mut tx).await?;
    tx.commit().await?;
    crate::erase::finish(pool, Some(Indexes::Dictations)).await;
    Ok(result.rows_affected())
}

/// What [`forget_audio`] did.
///
/// Three outcomes rather than a `()`, because "deleted it", "there was nothing
/// to delete", and "no such entry" are different answers, and someone asking for
/// a recording to be destroyed deserves the right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioForgotten {
    Cleared,
    NoAudioToForget,
    NoSuchRow,
}

/// Mark the audio for an entry as no longer retained.
///
/// Only the flag: removing the file is the caller's job, because this crate does
/// not know where recordings are kept. Called *after* the file is gone, so
/// `has_audio` never claims a file that is not there.
pub async fn forget_audio(pool: &SqlitePool, id: i64) -> Result<AudioForgotten, StorageError> {
    let existing: Option<i64> =
        sqlx::query_scalar("SELECT has_audio FROM transcriptions WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;

    let Some(has_audio) = existing else {
        return Ok(AudioForgotten::NoSuchRow);
    };
    if has_audio == 0 {
        return Ok(AudioForgotten::NoAudioToForget);
    }

    sqlx::query("UPDATE transcriptions SET has_audio = 0, audio_duration_ms = NULL WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;

    Ok(AudioForgotten::Cleared)
}

/// Whether any dictation has worked: completed, with text.
///
/// A failed, cancelled or empty attempt is a row too, and a first try that
/// failed is exactly when the setup guide is still needed (KNEG-329).
///
/// "Text" is what Rust's `str::trim` leaves something of, as dictation itself
/// decides. SQLite's one-argument `trim` strips only spaces, so a row of tabs
/// or no-break spaces (an import can carry one) would count; the second
/// argument lists every character `char::is_whitespace` accepts.
pub async fn any_with_text(pool: &SqlitePool) -> Result<bool, StorageError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM transcriptions
                        WHERE status = 'completed'
                          AND trim(text, char(9, 10, 11, 12, 13, 32, 133, 160, 5760,
                                              8192, 8193, 8194, 8195, 8196, 8197, 8198,
                                              8199, 8200, 8201, 8202, 8232, 8233, 8239,
                                              8287, 12288)) <> '')",
    )
    .fetch_one(pool)
    .await?)
}

/// How many entries exist.
pub async fn count(pool: &SqlitePool) -> Result<i64, StorageError> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM transcriptions")
        .fetch_one(pool)
        .await?)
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
    use crate::Db;

    async fn db() -> Db {
        Db::open_in_memory().await.unwrap()
    }

    fn entry(text: &str) -> NewTranscription {
        NewTranscription {
            text: text.to_owned(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn records_and_reads_back_newest_first() {
        let db = db().await;
        let p = db.pool();

        record(p, &entry("first"), Status::Completed).await.unwrap();
        record(p, &entry("second"), Status::Completed)
            .await
            .unwrap();
        record(p, &entry("third"), Status::Completed).await.unwrap();

        let rows = recent(p, 10, None).await.unwrap();
        assert_eq!(
            rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["third", "second", "first"]
        );
        assert_eq!(count(p).await.unwrap(), 3);
    }

    #[tokio::test]
    async fn a_retried_dictation_takes_over_its_failed_row_and_no_other() {
        let db = db().await;
        let p = db.pool();
        let dictation = |text: &str| NewTranscription {
            route_kind: Some("dictation".to_owned()),
            raw_text: Some("raw".to_owned()),
            ..entry(text)
        };
        let failed = record(p, &dictation(""), Status::Failed).await.unwrap();
        let other = record(p, &dictation("kept"), Status::Failed).await.unwrap();
        let retry = |id| {
            let row = dictation("what was said");
            async move { recover_dictation(p, id, &row, "h", "r").await.unwrap() }
        };

        // Off now means nothing new is written down.
        crate::settings::set(p, "h", &false).await.unwrap();
        assert!(!retry(failed).await);
        crate::settings::set(p, "h", &true).await.unwrap();

        assert!(!retry(other).await, "a row that has text is left alone");
        assert!(retry(failed).await);
        let row = get(p, failed).await.unwrap().unwrap();
        assert_eq!(
            (row.text.as_str(), row.status.as_str()),
            ("what was said", "completed")
        );
        assert_eq!(row.raw_text, None, "keeping the raw text is off");
        assert!(!retry(failed).await, "once");

        delete(p, failed).await.unwrap();
        assert!(!retry(failed).await, "a deleted row stays deleted");
        assert_eq!(count(p).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn a_failure_is_recorded_with_its_reason() {
        let db = db().await;
        let id = record(
            db.pool(),
            &NewTranscription {
                text: String::new(),
                error_message: Some("provider returned 429".to_owned()),
                error_code: Some("rate_limited".to_owned()),
                provider: Some("openai".to_owned()),
                ..Default::default()
            },
            Status::Failed,
        )
        .await
        .unwrap();

        let rows = recent(db.pool(), 1, None).await.unwrap();
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].status, "failed");
        assert_eq!(rows[0].error_code.as_deref(), Some("rate_limited"));
    }

    #[tokio::test]
    async fn only_a_dictation_that_gave_text_counts_as_one_that_worked() {
        let db = db().await;
        let p = db.pool();
        assert!(!any_with_text(p).await.unwrap());

        record(p, &entry(""), Status::Failed).await.unwrap();
        record(p, &entry("half a sentence"), Status::Cancelled)
            .await
            .unwrap();
        record(p, &entry("   "), Status::Completed).await.unwrap();
        // Every character `str::trim` strips, which is how dictation decides
        // that nothing was heard, so the two cannot disagree.
        let every_space: String = (0..=0x10_FFFF_u32)
            .filter_map(char::from_u32)
            .filter(|c| c.is_whitespace())
            .collect();
        assert!(every_space.trim().is_empty());
        record(p, &entry(&every_space), Status::Completed)
            .await
            .unwrap();
        assert!(!any_with_text(p).await.unwrap());
        record(p, &entry("\u{a0}x\u{3000}"), Status::Completed)
            .await
            .unwrap();
        assert!(
            any_with_text(p).await.unwrap(),
            "text between spaces is text"
        );
        clear(p).await.unwrap();
        record(p, &entry("half a sentence"), Status::Cancelled)
            .await
            .unwrap();
        assert!(!any_with_text(p).await.unwrap());

        record(p, &entry("hello"), Status::Completed).await.unwrap();
        assert!(any_with_text(p).await.unwrap());
    }

    #[tokio::test]
    async fn stale_history_and_raw_choices_cannot_override_the_current_settings() {
        let db = db().await;
        let p = db.pool();
        let row = NewTranscription {
            raw_text: Some("private raw".into()),
            ..entry("clean")
        };
        let save = || record_dictation(p, &row, Status::Completed, "test.history", "test.raw");
        let id = save().await.unwrap().unwrap();
        assert_eq!(get(p, id).await.unwrap().unwrap().raw_text, None);
        crate::settings::set(p, "test.raw", &true).await.unwrap();
        let id = save().await.unwrap().unwrap();
        assert_eq!(
            get(p, id).await.unwrap().unwrap().raw_text.as_deref(),
            Some("private raw")
        );
        crate::settings::set(p, "test.history", &false)
            .await
            .unwrap();
        assert_eq!(save().await.unwrap(), None);
        crate::settings::set(p, "test.history", &"invalid")
            .await
            .unwrap();
        assert_eq!(save().await.unwrap(), None);
        assert_eq!(count(p).await.unwrap(), 2);
    }

    #[tokio::test]
    async fn raw_text_is_absent_unless_asked_for() {
        let db = db().await;
        record(db.pool(), &entry("cleaned up"), Status::Completed)
            .await
            .unwrap();
        assert_eq!(recent(db.pool(), 1, None).await.unwrap()[0].raw_text, None);

        record(
            db.pool(),
            &NewTranscription {
                text: "cleaned up".to_owned(),
                raw_text: Some("uh cleaned up".to_owned()),
                ..Default::default()
            },
            Status::Completed,
        )
        .await
        .unwrap();
        assert_eq!(
            recent(db.pool(), 1, None).await.unwrap()[0]
                .raw_text
                .as_deref(),
            Some("uh cleaned up")
        );
    }

    #[tokio::test]
    async fn limit_is_clamped_rather_than_trusted() {
        let db = db().await;
        for i in 0..5 {
            record(db.pool(), &entry(&format!("n{i}")), Status::Completed)
                .await
                .unwrap();
        }
        // A frontend asking for everything, or for nothing, gets something sane.
        assert_eq!(recent(db.pool(), i64::MAX, None).await.unwrap().len(), 5);
        assert_eq!(recent(db.pool(), 0, None).await.unwrap().len(), 1);
        assert_eq!(recent(db.pool(), -10, None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn recent_page_probes_at_the_storage_limit() {
        for count in [MAX_LIMIT as usize, MAX_LIMIT as usize + 1] {
            let db = db().await;
            for i in 0..count {
                record(db.pool(), &entry(&format!("n{i}")), Status::Completed)
                    .await
                    .unwrap();
            }
            let (rows, has_more) = recent_page(db.pool(), MAX_LIMIT, None).await.unwrap();
            assert_eq!(rows.len(), MAX_LIMIT as usize);
            assert_eq!(has_more, count > MAX_LIMIT as usize);
        }

        let db = db().await;
        for i in 0..=MAX_LIMIT {
            record(db.pool(), &entry(&format!("n{i}")), Status::Completed)
                .await
                .unwrap();
        }
        let (rows, has_more) = recent_page(db.pool(), i64::MAX, None).await.unwrap();
        assert_eq!(rows.len(), MAX_LIMIT as usize);
        assert!(has_more);
    }

    #[tokio::test]
    async fn recent_page_continues_after_its_cursor() {
        let db = db().await;
        for i in 0..3 {
            record(db.pool(), &entry(&format!("n{i}")), Status::Completed)
                .await
                .unwrap();
        }
        let (first, has_more) = recent_page(db.pool(), 2, None).await.unwrap();
        assert!(has_more);
        let cursor = first.last().map(|row| row.id).unwrap();
        let (second, has_more) = recent_page(db.pool(), 2, Some(cursor)).await.unwrap();
        assert!(!has_more);
        assert_eq!(second.len(), 1);
        assert!(second[0].id < cursor);
    }

    #[tokio::test]
    async fn the_cursor_pages_stably_while_rows_are_added() {
        // The reason for a cursor rather than an offset: an offset skips or
        // repeats rows as new dictations arrive between pages.
        let db = db().await;
        for text in ["a", "b", "c", "d"] {
            record(db.pool(), &entry(text), Status::Completed)
                .await
                .unwrap();
        }

        let first = recent(db.pool(), 2, None).await.unwrap();
        assert_eq!(first.len(), 2);
        let cursor = first.last().map(|row| row.id).unwrap();

        record(db.pool(), &entry("e"), Status::Completed)
            .await
            .unwrap();

        let second = recent(db.pool(), 2, Some(cursor)).await.unwrap();
        assert_eq!(
            second.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["b", "a"],
            "no row skipped and none repeated"
        );
    }

    #[tokio::test]
    async fn one_entry_can_be_read_by_id() {
        let db = db().await;
        let id = record(db.pool(), &entry("hello"), Status::Completed)
            .await
            .unwrap();
        assert_eq!(get(db.pool(), id).await.unwrap().unwrap().text, "hello");
        assert!(get(db.pool(), 999).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn delete_and_clear() {
        let db = db().await;
        let p = db.pool();
        let id = record(p, &entry("x"), Status::Completed).await.unwrap();
        record(p, &entry("y"), Status::Completed).await.unwrap();

        assert!(delete(p, id).await.unwrap());
        assert!(
            !delete(p, id).await.unwrap(),
            "deleting twice is not a second removal"
        );
        assert_eq!(count(p).await.unwrap(), 1);

        assert_eq!(clear(p).await.unwrap(), 1);
        assert_eq!(count(p).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn forgetting_audio_distinguishes_the_three_cases() {
        let db = db().await;
        let id = record(
            db.pool(),
            &NewTranscription {
                text: "x".to_owned(),
                has_audio: true,
                audio_duration_ms: Some(4200),
                ..Default::default()
            },
            Status::Completed,
        )
        .await
        .unwrap();
        assert!(recent(db.pool(), 1, None).await.unwrap()[0].has_audio);

        assert_eq!(
            forget_audio(db.pool(), id).await.unwrap(),
            AudioForgotten::Cleared
        );
        assert_eq!(
            forget_audio(db.pool(), id).await.unwrap(),
            AudioForgotten::NoAudioToForget
        );
        assert_eq!(
            forget_audio(db.pool(), 999).await.unwrap(),
            AudioForgotten::NoSuchRow
        );

        let row = &recent(db.pool(), 1, None).await.unwrap()[0];
        assert!(!row.has_audio);
        assert_eq!(row.audio_duration_ms, None);
    }

    #[tokio::test]
    async fn a_transcript_never_appears_in_debug_output() {
        // A transcript reaches a log through anything that derives Debug and
        // holds one of these, so this is the only place that can stop it.
        let db = db().await;
        record(
            db.pool(),
            &entry("my private medical history"),
            Status::Completed,
        )
        .await
        .unwrap();

        let rendered = format!("{:?}", recent(db.pool(), 1, None).await.unwrap()[0]);
        assert!(!rendered.contains("medical"), "{rendered}");
        assert!(rendered.contains("text_chars"));
    }

    #[tokio::test]
    async fn the_json_keys_are_the_ones_the_frontend_declares() {
        // They disagreed once: no rename_all here meant `error_message` on the
        // wire against `errorMessage` in ipc.ts, so a failed dictation rendered
        // as "(empty)" rather than its reason.
        let db = db().await;
        record(
            db.pool(),
            &NewTranscription {
                text: String::new(),
                has_audio: true,
                audio_duration_ms: Some(1000),
                error_message: Some("provider returned 429".to_owned()),
                error_code: Some("rate_limited".to_owned()),
                route_kind: Some("dictation".to_owned()),
                raw_text: Some("uh".to_owned()),
                ..Default::default()
            },
            Status::Failed,
        )
        .await
        .unwrap();

        let row = &recent(db.pool(), 1, None).await.unwrap()[0];
        let json = serde_json::to_value(row).unwrap();

        for key in [
            "rawText",
            "createdAt",
            "hasAudio",
            "audioDurationMs",
            "errorMessage",
            "errorCode",
            "routeKind",
        ] {
            assert!(json.get(key).is_some(), "{key} missing from {json}");
        }
        assert_eq!(json["errorMessage"], "provider returned 429");
    }
}
