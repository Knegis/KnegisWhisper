//! Native selections retain the open file. Consumers that require a filename
//! receive private staging populated from that handle.
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use same_file::Handle;
use sha2::{Digest, Sha256};

const DATABASE_PREFIX: &str = "picked-database-";
const SNAPSHOT_FILES: [&str; 4] = [
    "source.sqlite",
    "source.sqlite-wal",
    "source.sqlite-shm",
    "source.sqlite-journal",
];

/// Called only while holding this profile's exclusive instance lock. An interrupted
/// migration may have left a private source copy containing legacy credentials.
pub(crate) fn clean_abandoned_databases(root: &Path) -> Result<()> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name
            .to_str()
            .and_then(|name| name.strip_prefix(DATABASE_PREFIX))
        else {
            continue;
        };
        if suffix.len() != 16
            || !suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let path = entry.path();
        for file in SNAPSHOT_FILES {
            match std::fs::remove_file(path.join(file)) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                result => result?,
            }
        }
        std::fs::remove_dir(path)?;
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct PickedInput {
    pub(crate) path: PathBuf,
    file: Handle,
    pub(crate) database: bool,
}

fn open(path: &Path) -> Result<Handle> {
    Handle::from_file(kw_security::private_directory::open_picker_input(path)?)
}

fn changed() -> Error {
    Error::new(
        ErrorKind::Interrupted,
        "The selected file changed during import. Choose it again.",
    )
}

impl PickedInput {
    pub(crate) fn new(selected: &Path, database: bool) -> Result<Self> {
        let file = open(selected)?;
        let path = selected.canonicalize()?;
        if open(&path)? != file {
            return Err(changed());
        }
        Ok(Self {
            path,
            file,
            database,
        })
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        open(path).is_ok_and(|other| other == self.file)
    }

    pub(crate) fn stage_media(&self, directory: &Path) -> Result<PathBuf> {
        if self.database {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "Choose an audio or video file for media import.",
            ));
        }
        let mut target = directory.join("picked-input");
        if let Some(extension) = self.path.extension() {
            target.set_extension(extension);
        }
        let len = self.file.as_file().metadata()?.len();
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        read_prefix(self.file.as_file(), len, &mut out, false)?;
        Ok(target)
    }

    pub(crate) async fn stage_database(
        self: Arc<Self>,
        scratch: PathBuf,
    ) -> Result<tempfile::TempDir> {
        if !self.database || !self.matches(&self.path) {
            return Err(changed());
        }
        let tx = kw_storage::import::hold_picker_read_transaction(&self.path)
            .await
            .map_err(Error::other)?;
        let stage = tokio::task::spawn_blocking(move || {
            for attempt in 0..3 {
                match self.copy_database_snapshot(&scratch) {
                    Err(error) if error.kind() == ErrorKind::Interrupted && attempt < 2 => continue,
                    result => return result,
                }
            }
            Err(changed())
        })
        .await
        .map_err(Error::other)??;
        tx.rollback().await.map_err(Error::other)?;
        Ok(stage)
    }

    fn copy_database_snapshot(&self, scratch: &Path) -> Result<tempfile::TempDir> {
        if !self.matches(&self.path) {
            return Err(changed());
        }
        let mut name = self.path.as_os_str().to_owned();
        name.push("-wal");
        let wal_path = PathBuf::from(name);
        let wal = match open(&wal_path) {
            Ok(wal) => Some(wal),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        // The source transaction prevents a checkpoint from overtaking its reader.
        // Appends from a writer may continue. Freeze the WAL prefix before copying
        // and verify the generation and bytes of that prefix before publishing it.
        let main_len = self.file.as_file().metadata()?.len();
        let wal_len = wal
            .as_ref()
            .map(|file| file.as_file().metadata().map(|m| m.len()))
            .transpose()?;
        let stage = tempfile::Builder::new()
            .prefix(DATABASE_PREFIX)
            .rand_bytes(16)
            .tempdir_in(scratch)?;
        let main_hash = copy_snapshot_file(
            self.file.as_file(),
            main_len,
            &stage.path().join("source.sqlite"),
        )?;
        if let (Some(wal), Some(len)) = (&wal, wal_len) {
            let copied =
                copy_snapshot_file(wal.as_file(), len, &stage.path().join("source.sqlite-wal"))?;
            if open(&wal_path)? != *wal
                || read_prefix(wal.as_file(), len, &mut std::io::sink(), true)? != copied
            {
                return Err(changed());
            }
        } else if !matches!(open(&wal_path), Err(e) if e.kind() == ErrorKind::NotFound) {
            return Err(changed());
        }
        if self.file.as_file().metadata()?.len() != main_len
            || !self.matches(&self.path)
            || read_prefix(self.file.as_file(), main_len, &mut std::io::sink(), true)? != main_hash
        {
            return Err(changed());
        }
        Ok(stage)
    }
}

fn copy_snapshot_file(source: &File, len: u64, target: &Path) -> Result<[u8; 32]> {
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    read_prefix(source, len, &mut out, true)
}

/// Independent offsets make simultaneous imports and retries read the same object from byte zero.
fn read_prefix(file: &File, len: u64, out: &mut impl Write, hash: bool) -> Result<[u8; 32]> {
    let mut buf = vec![0; 64 * 1024];
    let mut offset = 0;
    let mut digest = Sha256::new();
    while offset < len {
        buf.truncate((len - offset).min(buf.len() as u64) as usize);
        #[cfg(windows)]
        let read = std::os::windows::fs::FileExt::seek_read(file, &mut buf, offset)?;
        #[cfg(unix)]
        let read = std::os::unix::fs::FileExt::read_at(file, &mut buf, offset)?;
        if read == 0 {
            return Err(changed());
        }
        let bytes = buf.get(..read).ok_or_else(changed)?;
        out.write_all(bytes)?;
        if hash {
            digest.update(bytes);
        }
        offset += read as u64;
    }
    Ok(digest.finalize().into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};

    #[test]
    fn startup_removes_interrupted_snapshot_files_from_its_own_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = tempfile::Builder::new()
            .prefix(DATABASE_PREFIX)
            .rand_bytes(16)
            .tempdir_in(root.path())
            .unwrap()
            .keep();
        std::fs::write(directory.join("source.sqlite"), b"fixture").unwrap();
        std::fs::create_dir(root.path().join("unrelated")).unwrap();
        clean_abandoned_databases(root.path()).unwrap();
        assert!(!directory.exists());
        assert!(root.path().join("unrelated").is_dir());
    }
    #[test]
    fn staged_media_keeps_the_selected_object_and_restarts_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selected.wav");
        std::fs::write(&path, b"chosen fixture").unwrap();
        let input = PickedInput::new(&path, false).unwrap();
        std::fs::rename(&path, dir.path().join("moved.wav")).unwrap();
        std::fs::write(&path, b"replacement fixture").unwrap();
        assert!(!input.matches(&path.canonicalize().unwrap()));
        for _ in 0..2 {
            let stage = tempfile::tempdir().unwrap();
            assert_eq!(
                std::fs::read(input.stage_media(stage.path()).unwrap()).unwrap(),
                b"chosen fixture"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn picked_database_preserves_commits_during_live_wal_writes_and_checkpoints() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chosen.db");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .pragma("wal_autocheckpoint", "0");
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE a (n INTEGER PRIMARY KEY); CREATE TABLE b (n INTEGER PRIMARY KEY);",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql("BEGIN; INSERT INTO a VALUES(1); INSERT INTO b VALUES(1); COMMIT;")
            .execute(&pool)
            .await
            .unwrap();
        let input = Arc::new(PickedInput::new(&path, true).unwrap());
        let check = |stage: tempfile::TempDir| async move {
            let options = SqliteConnectOptions::new()
                .filename(stage.path().join("source.sqlite"))
                .read_only(true);
            let db = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .unwrap();
            let counts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM a), (SELECT count(*) FROM b), (SELECT count(*) FROM a JOIN b ON a.n=b.n)")
                .fetch_one(&db).await.unwrap();
            assert!(counts.0 >= 1);
            assert_eq!(counts, (counts.0, counts.0, counts.0));
            db.close().await;
            counts.0
        };
        assert_eq!(
            check(
                input
                    .clone()
                    .stage_database(dir.path().to_owned())
                    .await
                    .unwrap()
            )
            .await,
            1
        );
        let writer = pool.clone();
        let writes = tokio::spawn(async move {
            for n in 2..=32 {
                let mut tx = writer.begin().await.unwrap();
                sqlx::query("INSERT INTO a VALUES(?)")
                    .bind(n)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                sqlx::query("INSERT INTO b VALUES(?)")
                    .bind(n)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
                if n % 3 == 0 {
                    sqlx::query("PRAGMA wal_checkpoint(PASSIVE)")
                        .execute(&writer)
                        .await
                        .unwrap();
                }
                tokio::task::yield_now().await;
            }
        });
        for _ in 0..3 {
            check(
                input
                    .clone()
                    .stage_database(dir.path().to_owned())
                    .await
                    .unwrap(),
            )
            .await;
        }
        writes.await.unwrap();
        assert_eq!(
            check(
                input
                    .clone()
                    .stage_database(dir.path().to_owned())
                    .await
                    .unwrap()
            )
            .await,
            32
        );
        pool.close().await;
    }
}
