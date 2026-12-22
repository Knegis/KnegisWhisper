//! Recording ownership in one SQLite snapshot. File leases are process-local.
//! All acquisitions are nonblocking, including those under SQLite's writer lock.
use crate::note_error::NoteError;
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
    Copying,
    Conflict,
}

pub async fn owners(
    connection: &mut SqliteConnection,
) -> Result<HashMap<String, Owner>, sqlx::Error> {
    let rows: Vec<(String, i64, bool, bool, bool)> = sqlx::query_as(
        "SELECT storage_key,note_id,1,0,0 FROM note_recordings
         UNION ALL SELECT storage_key,note_id,0,n.trashed_at IS NOT NULL,0
         FROM meeting_provisional_notes p JOIN notes n ON n.id=p.note_id
         UNION ALL SELECT storage_key,0,0,0,1 FROM recording_copy_reservations",
    )
    .fetch_all(connection)
    .await?;
    let mut result = HashMap::new();
    for (key, id, attached, trashed, copying) in rows {
        let owner = if copying {
            Owner::Copying
        } else if attached {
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

pub fn reading(path: &Path) -> Result<OwnedRwLockReadGuard<()>, NoteError> {
    gate(path)
        .try_read_owned()
        .map_err(|_| NoteError::Conflict("The recording is being removed. Refresh and try again."))
}

pub fn exclusive(path: &Path) -> Result<OwnedRwLockWriteGuard<()>, NoteError> {
    gate(path).try_write_owned().map_err(|_| {
        NoteError::Conflict("The recording is in use. Try again when processing or playback ends.")
    })
}

/// Reconcile a lost publish reply using the unique copy key, even in Trash.
pub async fn attached_note(pool: &sqlx::SqlitePool, key: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT note_id FROM note_recordings WHERE storage_key=?")
        .bind(key)
        .fetch_optional(pool)
        .await
}

pub async fn snapshot(pool: &sqlx::SqlitePool) -> Result<HashMap<String, Owner>, NoteError> {
    Ok(owners(&mut *pool.acquire().await?).await?)
}

/// Reserve a newly generated, application-private copy name before the first
/// byte is written. Meeting recovery must never claim a half-written import.
pub async fn reserve_copy(pool: &sqlx::SqlitePool) -> Result<String, sqlx::Error> {
    let key = format!("copy-{}.wav", uuid::Uuid::new_v4());
    sqlx::query("INSERT INTO recording_copy_reservations(storage_key) VALUES(?)")
        .bind(&key)
        .execute(pool)
        .await?;
    Ok(key)
}

/// Called once at startup before imports or attachments can start. Only an
/// exact reservation without any other owner can be cleaned. Never inspect a
/// picker path, user input, or a filename derived from the source recording.
pub async fn recover_copies(pool: &sqlx::SqlitePool, root: &Path) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    for (key, owner) in owners(&mut tx).await? {
        if owner != Owner::Copying {
            continue;
        }
        let Some(id) = key
            .strip_prefix("copy-")
            .and_then(|s| s.strip_suffix(".wav"))
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
        else {
            continue;
        };
        if key != format!("copy-{id}.wav") {
            continue;
        }
        let path = root.join(&key);
        let Ok(_lock) = exclusive(&path) else {
            continue;
        };
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                if super::companions::remove_if_present(&path).is_err() {
                    continue;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => continue,
        }
        sqlx::query("DELETE FROM recording_copy_reservations WHERE storage_key=?")
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Re-check selection under the same writer lock as the filesystem work.
/// For claimed audio record consent first, so a failed final commit after
/// unlink can be reconciled on restart without guessing from a missing file.
pub async fn remove_recoverable(
    pool: &sqlx::SqlitePool,
    path: &Path,
    expected: Option<i64>,
    validate: impl Fn() -> Result<(), NoteError>,
    remove: impl FnOnce() -> Result<(), NoteError>,
) -> Result<(), NoteError> {
    let key = super::storage_key_for(path).ok_or("Invalid meeting filename")?;
    let _lease = exclusive(path)?;
    let error = NoteError::during("Could not confirm recording deletion.");
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(error)?;
    if owners(&mut tx).await.map_err(error)?.get(&key).copied() != expected.map(Owner::Pending) {
        return Err(NoteError::Conflict(
            "The recording changed. Review the list again.",
        ));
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
            return Err(NoteError::Conflict(
                "The recording changed. Review the list again.",
            ));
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
        THEN '(The recording was deleted before this meeting had finished saving, so the transcript may be the running one from during the meeting.)'
        ELSE '(The recording was deleted before this meeting had finished saving. This note holds what was typed during the meeting.)' END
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

pub async fn reconcile(pool: &sqlx::SqlitePool, directory: &Path) -> Result<(), NoteError> {
    let error = NoteError::during("Could not finish a confirmed recording deletion.");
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
