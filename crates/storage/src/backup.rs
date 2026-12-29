//! A failed snapshot must stop the upgrade before SQLx touches the ledger.
//! VACUUM INTO includes committed WAL pages. Never copy a live main file alone.
//!
//! A copy holds everything the database did, including what is deleted later,
//! so it does not stay for good (KNEG-711). It goes [`KEEP`] after the upgrade,
//! or as soon as something is deleted permanently ([`crate::erase::finish`]).
use super::{SqliteConnectOptions, SqlitePool, StorageError};
use sha2::{Digest, Sha256};
use sqlx::{ConnectOptions, Connection};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How long a copy is kept after the upgrade it was made for.
const KEEP: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// How SQLite's check names a search index that does not match its rows. An
/// index is made again from the rows, so it is no reason to keep somebody out
/// of their notes. The bundled SQLite, 3.46.0, also says it of a sound index
/// with schema 30, once a note was edited or a dictation deleted.
const INDEX_MISMATCH: &str = "malformed inverted index for FTS5 table ";

async fn applied(connection: &mut sqlx::SqliteConnection) -> Result<Vec<i64>, sqlx::Error> {
    let ledger: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='_sqlx_migrations')",
    )
    .fetch_one(&mut *connection)
    .await?;
    if !ledger {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success=1 ORDER BY version")
        .fetch_all(connection)
        .await
}

/// Copy the database if an upgrade is pending. Returns whether one is.
pub(super) async fn before_upgrade(path: &Path, pool: &SqlitePool) -> Result<bool, StorageError> {
    let versions = applied(&mut *pool.acquire().await?).await?;
    if versions.is_empty() {
        let has_data: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name <> '_sqlx_migrations' AND name NOT GLOB 'sqlite_*')",
        ).fetch_one(pool).await?;
        if !has_data {
            return Ok(false);
        }
    }
    // SQLx can apply a missing earlier migration even with a newer version present.
    if !sqlx::migrate!("./migrations")
        .iter()
        .any(|m| versions.binary_search(&m.version).is_err())
    {
        return Ok(false);
    }
    let version = versions.last().copied().unwrap_or_default();

    let io = |source| StorageError::Backup {
        path: path.display().to_string(),
        source,
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let prefix = format!("{}{version}-", copy_prefix(path));
    let snapshot = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".partial")
        .tempfile_in(parent)
        .map_err(io)?;
    // A profile may have inherited broader access than a backup should.
    // Narrow the empty file first, before SQLite writes any private pages.
    #[cfg(windows)]
    kw_security::file_acl::apply(snapshot.path(), kw_security::PathKind::File)
        .map_err(|reason| io(std::io::Error::other(reason)))?;
    #[cfg(unix)]
    kw_security::private_content::secure_open_file(snapshot.as_file()).map_err(io)?;
    verify_permissions(snapshot.as_file()).map_err(io)?;
    let filename = snapshot
        .path()
        .to_str()
        .ok_or_else(|| io(std::io::Error::other("invalid database backup path")))?;
    sqlx::query("VACUUM INTO ?")
        .bind(filename)
        .execute(pool)
        .await?;
    let mut check = SqliteConnectOptions::new()
        .filename(snapshot.path())
        // VACUUM INTO finished writing this private, standalone file. Never
        // ask SQLite to create companion WAL or SHM files during verification.
        .immutable(true)
        .read_only(true)
        .connect()
        .await?;
    let found: Vec<String> = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_all(&mut check)
        .await?;
    let copied = applied(&mut check).await?;
    check.close().await?;
    let sound = !found.is_empty()
        && found
            .iter()
            .all(|row| row == "ok" || row.starts_with(INDEX_MISMATCH));
    if !sound || copied != versions {
        return Err(io(std::io::Error::other(
            "pre-upgrade backup verification failed",
        )));
    }
    let parent = parent.to_owned();
    tokio::task::spawn_blocking(move || publish(snapshot, &parent, &prefix))
        .await
        .map_err(|err| io(std::io::Error::other(err)))?
        .map_err(io)?;
    Ok(true)
}

fn copy_prefix(database: &Path) -> String {
    format!(
        "{}.pre-upgrade-v",
        database.file_name().unwrap_or_default().to_string_lossy()
    )
}

/// The copies beside `database`, and those a crash left unfinished.
fn copies(database: &Path) -> Vec<PathBuf> {
    let prefix = copy_prefix(database);
    let Some(Ok(entries)) = database.parent().map(std::fs::read_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.starts_with(&prefix)
                    && (name.ends_with(".sqlite") || name.ends_with(".partial"))
            }) && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
        .map(|entry| entry.path())
        .collect()
}

fn remove(copies: impl Iterator<Item = PathBuf>) {
    for copy in copies {
        match std::fs::remove_file(&copy) {
            Ok(()) => tracing::info!("removed a copy of the database made before an upgrade"),
            Err(error) => {
                tracing::warn!(%error, "could not remove a copy of the database");
            }
        }
    }
}

/// Remove every copy. What was just deleted must not live on in one.
pub(super) fn remove_all(database: &Path) {
    remove(copies(database).into_iter());
}

/// Remove copies old enough, and unfinished ones. Only once the database has
/// opened without an upgrade pending: until then a copy may still be needed.
pub(super) fn remove_expired(database: &Path) {
    let expired = |copy: &PathBuf| {
        copy.extension().is_some_and(|end| end == "partial")
            || std::fs::metadata(copy)
                .and_then(|file| file.modified())
                .is_ok_and(|made| {
                    SystemTime::now()
                        .duration_since(made)
                        .is_ok_and(|age| age > KEEP)
                })
    };
    remove(copies(database).into_iter().filter(expired));
}

fn verify_permissions(file: &std::fs::File) -> std::io::Result<()> {
    let access = kw_security::file_acl::verify_open_file(file);
    if !access.is_confirmed() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            access.explain(),
        ));
    }
    Ok(())
}

fn digest(file: &mut std::fs::File) -> std::io::Result<String> {
    use std::io::Seek as _;
    file.rewind()?;
    let mut sha = Sha256::new();
    std::io::copy(file, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

// A failed migration can leave the same ledger pending on every launch.
// Share only byte-identical verified snapshots. Never replace or silently
// reuse an existing backup just because it has the right schema version.
fn publish(
    mut snapshot: tempfile::NamedTempFile,
    parent: &Path,
    prefix: &str,
) -> std::io::Result<()> {
    snapshot.as_file().sync_all()?;
    let fingerprint = digest(snapshot.as_file_mut())?;
    let dest = parent.join(format!("{prefix}{fingerprint}.sqlite"));
    if let Err(failure) = snapshot.persist_noclobber(&dest) {
        if failure.error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(failure.error);
        }
        if !dest.symlink_metadata()?.is_file() {
            return Err(std::io::Error::other(
                "expected a regular pre-upgrade backup",
            ));
        }
        let mut existing = std::fs::File::open(&dest)?;
        verify_permissions(&existing)?;
        if digest(&mut existing)? != fingerprint {
            return Err(std::io::Error::other(
                "pre-upgrade backup already exists with different contents",
            ));
        }
        // The time it is kept runs from this attempt, not from an earlier one
        // that failed.
        drop(existing);
        std::fs::File::options()
            .write(true)
            .open(&dest)?
            .set_modified(SystemTime::now())?;
    }
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Db;
    #[tokio::test]
    async fn fresh_and_current_stores_skip_backups_but_a_ledger_gap_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let db = Db::open(&path).await.unwrap();
        assert!(!before_upgrade(&path, db.pool()).await.unwrap());
        let backups = || {
            std::fs::read_dir(dir.path())
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .contains("pre-upgrade")
                })
                .count()
        };
        assert_eq!(backups(), 0);
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version=2")
            .execute(db.pool())
            .await
            .unwrap();
        before_upgrade(&path, db.pool()).await.unwrap();
        assert_eq!(backups(), 1);
        db.close().await;
    }

    /// Only a search index may disagree with its rows. Here one does, and a row
    /// lacks a value that its table requires.
    #[tokio::test]
    async fn a_copy_with_any_other_fault_stops_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let db = Db::open(&path).await.unwrap();
        let mut connection = db.pool().acquire().await.unwrap();
        for change in [
            "INSERT INTO transcriptions(text) VALUES ('hello')",
            "DELETE FROM transcriptions_fts_data WHERE id > 10",
            "CREATE TABLE fixture (value)",
            "INSERT INTO fixture VALUES (NULL)",
            "PRAGMA writable_schema = ON",
            "UPDATE sqlite_schema SET sql = 'CREATE TABLE fixture (value NOT NULL)' WHERE name = 'fixture'",
            "PRAGMA writable_schema = OFF",
            // Every connection reads the tables' rules again.
            "PRAGMA schema_version = 1000",
            "DELETE FROM _sqlx_migrations WHERE version = 2",
        ] {
            sqlx::query(change).execute(&mut *connection).await.unwrap();
        }
        let found: Vec<String> = sqlx::query_scalar("PRAGMA quick_check")
            .fetch_all(&mut *connection)
            .await
            .unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().any(|row| row.starts_with(INDEX_MISMATCH)));
        drop(connection);
        let refused = before_upgrade(&path, db.pool()).await.unwrap_err();
        assert!(
            refused.to_string().contains("verification failed"),
            "{refused}"
        );
        db.close().await;
    }

    /// KNEG-711: nothing ever removed a copy, so what was deleted lived on in it.
    #[tokio::test]
    async fn copies_go_after_a_while_or_when_something_is_deleted_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        let copy = |version: i64| {
            dir.path()
                .join(format!("notes.db.pre-upgrade-v{version}-abc.sqlite"))
        };
        let aged = |version: i64, days: u64| {
            let file = std::fs::File::create(copy(version)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60))
                .unwrap();
        };
        let unfinished = dir.path().join("notes.db.pre-upgrade-v9-x.partial");
        // Files that only look similar are somebody else's.
        let others = ["other.db.pre-upgrade-v1-abc.sqlite", "notes.db.mine.sqlite"]
            .map(|name| dir.path().join(name));
        for other in &others {
            std::fs::write(other, b"keep").unwrap();
        }
        Db::open(&path).await.unwrap().close().await;
        aged(14, 15);
        aged(28, 13);
        std::fs::write(&unfinished, b"part").unwrap();

        let db = Db::open(&path).await.unwrap();
        assert!(!copy(14).exists() && !unfinished.exists());
        assert!(copy(28).exists(), "still within its time");
        aged(14, 15);
        sqlx::query("DELETE FROM _sqlx_migrations WHERE version=30")
            .execute(db.pool())
            .await
            .unwrap();
        db.close().await;
        let db = Db::open(&path).await.unwrap();
        assert!(copy(14).exists(), "an upgrade was pending at this start");

        crate::transcriptions::clear(db.pool()).await.unwrap();
        assert!(copies(&path).is_empty(), "{:?}", copies(&path));
        assert!(others.iter().all(|other| other.exists()));
        db.close().await;
    }

    #[tokio::test]
    async fn identical_retries_share_a_backup_but_new_writes_are_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.db");
        // As `Db::open` connects: a copy's bytes depend on the setting.
        let pool = SqlitePool::connect_with(crate::erase::connection(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        ))
        .await
        .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations = old.iter().take(1).cloned().collect::<Vec<_>>().into();
        old.run(&pool).await.unwrap();
        let snapshots = || {
            std::fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|file| file.extension().is_some_and(|ext| ext == "sqlite"))
                .collect::<Vec<_>>()
        };
        assert!(before_upgrade(&path, &pool).await.unwrap());
        let long_ago = SystemTime::now() - Duration::from_secs(90 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(snapshots().first().unwrap())
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        before_upgrade(&path, &pool).await.unwrap();
        let first = snapshots();
        assert_eq!(first.len(), 1);
        // The retry starts its time over; else it could go right after.
        let made = first.first().unwrap().metadata().unwrap().modified();
        assert!(made.unwrap() > long_ago + KEEP);
        // An existing backup with altered contents must keep the database
        // at its old version. Nothing may overwrite that file on retry.
        let saved = first.first().unwrap();
        std::fs::write(saved, b"incomplete").unwrap();
        assert!(Db::open(&path).await.is_err());
        assert_eq!(std::fs::read(saved).unwrap(), b"incomplete");
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT max(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await
                .unwrap(),
            1
        );
        sqlx::query("INSERT INTO settings(key,value) VALUES ('later','true')")
            .execute(&pool)
            .await
            .unwrap();
        before_upgrade(&path, &pool).await.unwrap();
        assert_eq!(snapshots().len(), 2);
        pool.close().await;
    }

    #[tokio::test]
    async fn upgrade_preserves_committed_wal_and_reopen_does_not_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        // Desktop startup keeps the scratch guard alive while opening the
        // database. On Windows this also holds a handle to its parent.
        #[cfg(windows)]
        let _scratch = kw_security::private_directory::PrivateDirectory::create(
            dir.path(),
            "audio-private-v1",
        )
        .unwrap();
        let path = dir.path().join("user's data.db");
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal),
        )
        .await
        .unwrap();
        let mut old = sqlx::migrate!("./migrations");
        old.migrations = old
            .iter()
            .filter(|m| m.version <= 14)
            .cloned()
            .collect::<Vec<_>>()
            .into();
        old.run(&pool).await.unwrap();
        sqlx::query("INSERT INTO settings(key,value) VALUES ('preserved','42')")
            .execute(&pool)
            .await
            .unwrap();
        Db::open(&path).await.unwrap().close().await;
        pool.close().await;
        Db::open(&path).await.unwrap().close().await;
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "sqlite"))
            .collect();
        assert_eq!(backups.len(), 1);
        let saved = std::fs::File::open(backups.first().unwrap()).unwrap();
        let permissions = kw_security::file_acl::verify_open_file(&saved);
        assert!(permissions.is_confirmed(), "{}", permissions.explain());
        drop(saved);
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".partial")
        }));
        let restored = dir.path().join("restored.db");
        std::fs::copy(backups.first().unwrap(), &restored).unwrap();
        let mut db = SqliteConnectOptions::new()
            .filename(restored)
            .connect()
            .await
            .unwrap();
        old.run(&mut db).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key='preserved'")
                .fetch_one(&mut db)
                .await
                .unwrap(),
            "42"
        );
    }
}
