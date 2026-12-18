//! Recording ownership in one SQLite snapshot. File leases are process-local.
//! All acquisitions are nonblocking, including those under SQLite's writer lock.
use sqlx::SqliteConnection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    Attached(i64),
    Pending(i64),
    Trashed(i64),
    Conflict,
}

pub async fn owners(
    connection: &mut SqliteConnection,
) -> Result<HashMap<String, Owner>, sqlx::Error> {
    let rows: Vec<(String, i64, bool, bool)> = sqlx::query_as(
        "SELECT storage_key,note_id,1,0 FROM note_recordings
         UNION ALL SELECT storage_key,note_id,0,n.trashed_at IS NOT NULL
         FROM meeting_provisional_notes p JOIN notes n ON n.id=p.note_id",
    )
    .fetch_all(connection)
    .await?;
    let mut result = HashMap::new();
    for (key, id, attached, trashed) in rows {
        let owner = if attached {
            Owner::Attached(id)
        } else if trashed {
            Owner::Trashed(id)
        } else {
            Owner::Pending(id)
        };
        result
            .entry(key)
            .and_modify(|prior| {
                if *prior != Owner::Attached(id) {
                    *prior = Owner::Conflict;
                }
            })
            .or_insert(owner);
    }
    Ok(result)
}

type Registry = HashMap<PathBuf, Weak<RwLock<()>>>;
static FILES: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

fn gate(path: &Path) -> Arc<RwLock<()>> {
    let mut entries = FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    entries.retain(|_, entry| entry.strong_count() > 0);
    if let Some(existing) = entries.get(path).and_then(Weak::upgrade) {
        return existing;
    }
    let entry = Arc::new(RwLock::new(()));
    entries.insert(path.to_owned(), Arc::downgrade(&entry));
    entry
}

pub fn reading(path: &Path) -> Result<OwnedRwLockReadGuard<()>, String> {
    gate(path)
        .try_read_owned()
        .map_err(|_| "The recording is being removed. Refresh and try again.".to_owned())
}

pub fn exclusive(path: &Path) -> Result<OwnedRwLockWriteGuard<()>, String> {
    gate(path).try_write_owned().map_err(|_| {
        "The recording is in use. Try again when processing or playback ends.".to_owned()
    })
}

pub async fn snapshot(pool: &sqlx::SqlitePool) -> Result<HashMap<String, Owner>, String> {
    let mut conn = pool.acquire().await.map_err(|e| e.to_string())?;
    owners(&mut conn).await.map_err(|e| e.to_string())
}

/// Re-check selection under the same writer lock as the filesystem work.
/// For claimed audio record consent first, so a failed final commit after
/// unlink can be reconciled on restart without guessing from a missing file.
pub async fn remove_recoverable(
    pool: &sqlx::SqlitePool,
    path: &Path,
    expected: Option<i64>,
    validate: impl Fn() -> Result<(), String>,
    remove: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let key = super::storage_key_for(path).ok_or("Invalid meeting filename")?;
    let _lease = exclusive(path)?;
    let error = |e: sqlx::Error| format!("Could not confirm recording deletion: {e}");
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(error)?;
    if owners(&mut tx).await.map_err(error)?.get(&key).copied() != expected.map(Owner::Pending) {
        return Err("The recording changed. Review the list again.".into());
    }
    validate()?;
    if let Some(id) = expected {
        sqlx::query(
            "INSERT OR REPLACE INTO pending_recording_deletions(storage_key,note_id) VALUES(?,?)",
        )
        .bind(&key)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(error)?;
        tx.commit().await.map_err(error)?;
        tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(error)?;
        if owners(&mut tx).await.map_err(error)?.get(&key) != Some(&Owner::Pending(id)) {
            return Err("The recording changed. Review the list again.".into());
        }
        validate()?;
    }
    remove()?;
    if let Some(id) = expected {
        finish_removal(&mut tx, &key, id).await.map_err(error)?;
    }
    tx.commit().await.map_err(error)
}

async fn finish_removal(
    conn: &mut SqliteConnection,
    key: &str,
    id: i64,
) -> Result<(), sqlx::Error> {
    let removed = sqlx::query(
        "DELETE FROM meeting_provisional_notes WHERE storage_key=?1 AND note_id=?2
        AND EXISTS(SELECT 1 FROM pending_recording_deletions WHERE storage_key=?1 AND note_id=?2)",
    )
    .bind(key)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    if removed.rows_affected() == 1 {
        sqlx::query("UPDATE notes SET recording_details=CASE WHEN length(trim(COALESCE(transcript,'')))>0
        THEN '(The recording was deleted before it was transcribed whole, so the transcript is the running one from during the meeting.)'
        ELSE '(The recording was deleted before it was transcribed. This note holds what was typed during the meeting.)' END
        WHERE id=?").bind(id).execute(&mut *conn).await?;
        crate::summary::enqueue_automatic(conn, id).await?;
    }
    sqlx::query("DELETE FROM pending_recording_deletions WHERE storage_key=? AND note_id=?")
        .bind(key)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub async fn reconcile(pool: &sqlx::SqlitePool, directory: &Path) -> Result<(), String> {
    let error = |e: sqlx::Error| format!("Could not finish a confirmed recording deletion: {e}");
    let pending: Vec<(String, i64)> =
        sqlx::query_as("SELECT storage_key,note_id FROM pending_recording_deletions")
            .fetch_all(pool)
            .await
            .map_err(error)?;
    for (key, id) in pending {
        let path = super::resolve(directory, &key).ok_or("Invalid recovery filename")?;
        let Ok(_lease) = exclusive(&path) else {
            continue;
        };
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(error)?;
        if matches!(std::fs::symlink_metadata(&path), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
            && owners(&mut tx).await.map_err(error)?.get(&key) == Some(&Owner::Pending(id))
        {
            finish_removal(&mut tx, &key, id).await.map_err(error)?;
        } else {
            // A file that still exists requires fresh confirmation. Never
            // delete a replacement or release a different owner's claim.
            sqlx::query(
                "DELETE FROM pending_recording_deletions WHERE storage_key=? AND note_id=?",
            )
            .bind(&key)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(error)?;
        }
        tx.commit().await.map_err(error)?;
    }
    Ok(())
}
