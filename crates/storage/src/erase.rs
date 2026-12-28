//! What a person deletes leaves the disk, not only the screen (KNEG-710, KNEG-711).
//!
//! `DELETE` alone does not do that. SQLite leaves the bytes of a deleted row
//! in the file until something else needs the space, and a search index marks
//! an entry deleted while its words stay in the index. Four things together
//! make a deletion one:
//!
//! - every connection overwrites what it frees ([`connection`]);
//! - [`finish`] merges the search indexes, which drops what they had marked;
//! - it then empties the write-ahead log, which holds earlier versions of the
//!   pages, and removes the copies made before an upgrade;
//! - [`rewrite_once`] rewrites a file from before all this, one time.
//!
//! Text that an edit replaced is only marked in the index. It goes with the
//! next permanent deletion, or when SQLite merges that part itself.
//!
//! Two things are not reached. SQLite can leave a copy of a row in the unused
//! part of a page that it reorganized (KNEG-751). And there is the drive
//! itself: a file that is shortened or removed frees its space without
//! overwriting it, and an SSD moves data on its own. Disk encryption is the
//! answer to somebody reading the raw drive.

use std::path::{Path, PathBuf};

use sqlx::sqlite::SqliteConnectOptions;
use sqlx::SqlitePool;

use crate::{backup, StorageError};

/// `PRAGMA user_version` of a file whose old leftovers have been removed. The
/// schema version is sqlx's, so this header field is free to carry it.
const REWRITTEN: i64 = 1;

/// Above this a rewrite uses a temporary file instead of memory.
const REWRITE_IN_MEMORY_BYTES: i64 = 512 * 1024 * 1024;

/// Overwrite freed content with zeros, on every connection made from these.
pub(crate) fn connection(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options.pragma("secure_delete", "ON")
}

/// Finish a permanent deletion. Call it after the deletion is committed, with
/// no transaction open.
///
/// The row is already gone, so a failure here is logged and not returned. The
/// next deletion does all of it again, and the log is also emptied when the
/// application closes.
pub async fn finish(pool: &SqlitePool) {
    if let Err(error) = merge_indexes(pool).await {
        tracing::warn!(error = %crate::database_diagnostic(&error),
            "words of deleted text may stay in the search index until the next deletion");
    }
    if let Err(error) = empty_log(pool).await {
        tracing::warn!(error = %crate::database_diagnostic(&error),
            "deleted text may stay in the write-ahead log until the application closes");
    }
    if let Some(database) = file(pool) {
        backup::remove_all(&database);
    }
}

/// Merge each search index into one part. Only then are entries that were
/// marked as deleted left out, and [`connection`] overwrites the old parts.
///
/// FTS5 can also do this at every write (`secure-delete`). In the bundled
/// SQLite, 3.46.0, that damages the index (migration 0031).
async fn merge_indexes(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_schema WHERE type='table' AND sql LIKE '%USING fts5%'",
    )
    .fetch_all(pool)
    .await?;
    for index in indexes {
        sqlx::query(&format!("INSERT INTO {index}({index}) VALUES ('optimize')"))
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn empty_log(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    // While this waits for a reader it holds up every writer, and those give
    // up after `BUSY_TIMEOUT`. A meeting being recorded must not be one.
    sqlx::query("PRAGMA busy_timeout = 1000")
        .execute(&mut *connection)
        .await?;
    let emptied: Result<(i64, i64, i64), _> = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *connection)
        .await;
    sqlx::query(&format!(
        "PRAGMA busy_timeout = {}",
        crate::BUSY_TIMEOUT.as_millis()
    ))
    .execute(&mut *connection)
    .await?;
    if emptied?.0 != 0 {
        tracing::warn!("another reader kept the write-ahead log from being emptied");
    }
    Ok(())
}

/// The database's file, or `None` for one that is only in memory.
fn file(pool: &SqlitePool) -> Option<PathBuf> {
    let options = pool.connect_options();
    let path = options.get_filename();
    (path != Path::new(":memory:") && path.is_file()).then(|| path.to_owned())
}

/// Remove what earlier versions left behind in a file: text in unused pages,
/// from before [`connection`] overwrote it. Migration 0031 rebuilds the search
/// indexes; this rewrites the file so their old pages go too.
///
/// Once per file. It needs room for a second copy while it runs, and a failure
/// leaves the database as it was, to be tried at the next start.
pub(crate) async fn rewrite_once(pool: &SqlitePool) {
    match rewrite(pool).await {
        Ok(false) => {}
        Ok(true) => tracing::info!("rewrote the database without what was deleted from it"),
        Err(error) => {
            tracing::warn!(error = %error.diagnostic(),
                "could not rewrite the database; text deleted earlier may remain in it");
        }
    }
}

async fn rewrite(pool: &SqlitePool) -> Result<bool, StorageError> {
    let mut connection = pool.acquire().await?;
    let done: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *connection)
        .await?;
    if done >= REWRITTEN {
        return Ok(false);
    }
    let bytes: i64 = sqlx::query_scalar(
        "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
    )
    .fetch_one(&mut *connection)
    .await?;
    // The rewrite builds a whole copy first. In memory it never becomes a
    // second file of private text in the shared temporary folder.
    if bytes <= REWRITE_IN_MEMORY_BYTES {
        sqlx::query("PRAGMA temp_store = MEMORY")
            .execute(&mut *connection)
            .await?;
    }
    let rewritten = sqlx::query("VACUUM").execute(&mut *connection).await;
    sqlx::query("PRAGMA temp_store = DEFAULT")
        .execute(&mut *connection)
        .await?;
    rewritten?;
    sqlx::query(&format!("PRAGMA user_version = {REWRITTEN}"))
        .execute(&mut *connection)
        .await?;
    drop(connection);
    empty_log(pool).await?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;
    use crate::transcriptions;
    use crate::Db;

    /// The files in `dir` that hold `word`, in any letter case.
    fn holding(dir: &Path, word: &str) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let bytes = std::fs::read(path).unwrap().to_ascii_lowercase();
                bytes
                    .windows(word.len())
                    .any(|window| window == word.as_bytes())
            })
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    async fn check(pool: &SqlitePool) -> Vec<String> {
        sqlx::query_scalar("PRAGMA quick_check")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    async fn dictate(db: &Db, text: &str) {
        sqlx::query("INSERT INTO transcriptions(text) VALUES (?)")
            .bind(text)
            .execute(db.pool())
            .await
            .unwrap();
    }

    async fn note(pool: &SqlitePool, id: i64, words: &str) {
        let transcript = serde_json::json!([{ "text": format!("{words} said"), "speaker": "s1" }]);
        sqlx::query("INSERT INTO notes(id,title,content,transcript) VALUES (?,?,?,?)")
            .bind(id)
            .bind(format!("{words} title"))
            .bind(format!("{words} typed ").repeat(400))
            .bind(transcript.to_string())
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO speaker_mappings(note_id,speaker_id,display_name) VALUES (?,?,?)")
            .bind(id)
            .bind("s1")
            .bind(format!("{words} person"))
            .execute(pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn deleted_text_is_in_no_file_while_the_application_still_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let db = Db::open(&path).await.unwrap();
        for i in 0..30 {
            dictate(&db, &format!("The zebrafish{i} budget was agreed")).await;
        }
        note(db.pool(), 1, "quagmire").await;
        note(db.pool(), 2, "keepsake").await;
        // An edit writes the note to the index a second time.
        sqlx::query("UPDATE notes SET title='renamed' WHERE id=1")
            .execute(db.pool())
            .await
            .unwrap();
        assert!(!holding(dir.path(), "zebrafish").is_empty());
        assert!(!holding(dir.path(), "quagmire").is_empty());

        assert_eq!(transcriptions::clear(db.pool()).await.unwrap(), 30);
        sqlx::query("DELETE FROM notes WHERE id=1")
            .execute(db.pool())
            .await
            .unwrap();
        finish(db.pool()).await;

        assert_eq!(holding(dir.path(), "zebrafish"), Vec::<String>::new());
        assert_eq!(holding(dir.path(), "quagmire"), Vec::<String>::new());
        assert!(
            !holding(dir.path(), "keepsake").is_empty(),
            "the other note stays"
        );
        let found: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH 'keepsake'")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(found, 1);
        assert_eq!(check(db.pool()).await, ["ok"]);
        db.close().await;
    }

    #[tokio::test]
    async fn one_deleted_dictation_goes_and_the_rest_stay_searchable() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("notes.db")).await.unwrap();
        dictate(&db, "The zebrafish budget").await;
        dictate(&db, "The heron budget").await;
        let zebrafish = transcriptions::recent(db.pool(), 10, None)
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.text.contains("zebrafish"))
            .unwrap();
        assert!(transcriptions::delete(db.pool(), zebrafish.id)
            .await
            .unwrap());
        assert_eq!(holding(dir.path(), "zebrafish"), Vec::<String>::new());
        let left: Vec<i64> = sqlx::query_scalar(
            "SELECT rowid FROM transcriptions_fts WHERE transcriptions_fts MATCH 'budget'",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();
        assert_eq!(left.len(), 1);
        db.close().await;
    }

    /// A profile from before 0030 opens with its old leftovers in the file.
    #[tokio::test]
    async fn the_first_open_removes_what_earlier_versions_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations = old
            .iter()
            .filter(|m| m.version < 30)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        old.run(&pool).await.unwrap();
        note(&pool, 1, "quagmire").await;
        note(&pool, 2, "keepsake").await;
        for i in 0..30 {
            sqlx::query("INSERT INTO transcriptions(text) VALUES (?)")
                .bind(format!("The zebrafish{i} budget was agreed"))
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query("DELETE FROM transcriptions")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM notes WHERE id=1")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        assert_eq!(
            holding(dir.path(), "zebrafish"),
            ["notes.db"],
            "the fixture"
        );
        assert_eq!(holding(dir.path(), "quagmire"), ["notes.db"], "the fixture");

        let db = Db::open(&path).await.unwrap();
        for word in ["zebrafish", "quagmire"] {
            let left = holding(dir.path(), word);
            // The copy made before this upgrade is the file as it was, kept for
            // a time in case the upgrade went wrong.
            assert!(
                left.iter().all(|name| name.contains(".pre-upgrade-v29-")),
                "{left:?}"
            );
        }
        finish(db.pool()).await;
        assert_eq!(holding(dir.path(), "zebrafish"), Vec::<String>::new());
        assert_eq!(holding(dir.path(), "quagmire"), Vec::<String>::new());
        assert!(!holding(dir.path(), "keepsake").is_empty());

        // Only once: a second open has nothing to do.
        assert!(!rewrite(db.pool()).await.unwrap());
        db.close().await;
        let check = Db::open(&path).await.unwrap();
        let ok: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(check.pool())
            .await
            .unwrap();
        assert_eq!(ok, "ok");
        check.close().await;
    }

    /// The rewrite made another connection of the pool fail its next statement
    /// in about one opening of ten.
    #[tokio::test]
    async fn a_new_database_answers_its_first_statement() {
        let first = |_| async {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("notes.db")).await.unwrap();
            note(db.pool(), 1, "first").await;
            db.close().await;
        };
        futures::future::join_all((0..60).map(first)).await;
    }

    /// With `secure-delete`, which 0030 turned on, the index forgot to remove a
    /// word that a note says often. Such a database upgrades and is put right.
    #[tokio::test]
    async fn an_index_that_kept_words_of_a_deleted_note_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let pool = SqlitePool::connect_with(connection(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        ))
        .await
        .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations = old
            .iter()
            .filter(|m| m.version < 31)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        old.run(&pool).await.unwrap();
        note(&pool, 1, "quagmire").await;
        note(&pool, 2, "keepsake").await;
        for change in [
            "UPDATE notes SET title='renamed' WHERE id=1",
            "DELETE FROM notes WHERE id=1",
            "PRAGMA user_version = 1",
        ] {
            sqlx::query(change).execute(&pool).await.unwrap();
        }
        assert_ne!(check(&pool).await, ["ok"], "the fixture");
        pool.close().await;
        assert!(!holding(dir.path(), "quagmire").is_empty(), "the fixture");

        let db = Db::open(&path).await.unwrap();
        assert_eq!(check(db.pool()).await, ["ok"]);
        finish(db.pool()).await;
        assert_eq!(holding(dir.path(), "quagmire"), Vec::<String>::new());
        assert!(!holding(dir.path(), "keepsake").is_empty());
        db.close().await;
    }
}
