//! SQLite storage: connection handling, versioned migrations, and the one-way
//! importer for an existing OpenWhispr database.
//!
//! Three things distinguish this from the upstream implementation it replaces.
//!
//! **Migrations are versioned.** Upstream rebuilds its schema on every boot from
//! `CREATE TABLE IF NOT EXISTS` plus roughly seventy `ALTER TABLE ... ADD COLUMN`
//! blocks with duplicate-column handlers, and uses `pragma user_version` only as
//! a one-time data-seed sentinel. The on-disk schema version is therefore
//! unknowable from the database. Here `sqlx::migrate!` owns it.
//!
//! **Credentials are not stored.** [`assert_no_credential_columns`] fails if a
//! column whose name suggests a credential appears anywhere in the schema. It is
//! run as a test and again at startup, because the specific defect being
//! guarded against — upstream's plaintext `refresh_token` columns — is the kind
//! of thing that gets ported faithfully by accident.
//!
//! **An OpenWhispr database is foreign, not old.** It gets [`import`], a
//! read-only one-way copy, rather than an in-place migration.
//!
//! Queries use the runtime `sqlx::query` API rather than the `query!` macros.
//! The macros need a live database or a checked-in cache at compile time, which
//! would mean either a `DATABASE_URL` in CI or a generated artifact to keep
//! fresh. The schema is asserted by tests instead.

pub mod activity;
pub mod dictionary;
pub mod import;
pub mod jobs;
pub mod paths;
pub mod settings;
pub mod transcriptions;

use std::path::Path;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
pub use sqlx::SqliteConnection;
use sqlx::{Row as _, SqlitePool};

/// Failure modes of the storage layer.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("stored setting {key} has an invalid value")]
    InvalidSetting { key: String },

    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),

    #[error("migration failed: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("could not save the pre-upgrade backup for {path}: {source}")]
    Backup {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("could not create the data directory {path}: {source}")]
    DataDir {
        path: String,
        #[source]
        source: std::io::Error,
    },

    /// The schema contains a column that looks like it holds a credential.
    /// Deliberately fatal: see the module documentation.
    #[error(
        "schema integrity: {table}.{column} looks like a credential column. \
         Secrets belong in the OS credential store, not in SQLite. If this name \
         is a false positive, add it to CREDENTIAL_COLUMN_ALLOWLIST with a reason."
    )]
    CredentialColumn { table: String, column: String },

    #[error("import failed: {0}")]
    Import(String),
}

/// Log only the failure category and numeric SQLite result. Driver prose
/// can contain paths, account names, SQL fragments or values from a row.
pub fn database_diagnostic(error: &sqlx::Error) -> String {
    match error {
        sqlx::Error::Database(db) => match db.code().and_then(|code| code.parse::<i32>().ok()) {
            Some(code) => format!("sqlite-{code}"),
            None => "database".to_owned(),
        },
        sqlx::Error::Io(error) => format!("io-{:?}", error.kind()),
        sqlx::Error::PoolClosed => "pool-closed".to_owned(),
        sqlx::Error::PoolTimedOut => "pool-timeout".to_owned(),
        sqlx::Error::RowNotFound => "row-missing".to_owned(),
        sqlx::Error::ColumnNotFound(_) => "column-missing".to_owned(),
        sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => "decode".to_owned(),
        _ => "sqlx".to_owned(),
    }
}

impl StorageError {
    #[must_use]
    pub fn diagnostic(&self) -> String {
        match self {
            Self::Sqlx(error) => database_diagnostic(error),
            Self::InvalidSetting { .. } => "setting-format".into(),
            Self::Migrate(_) => "migration".into(),
            Self::DataDir { source, .. } | Self::Backup { source, .. } => {
                format!("io-{:?}", source.kind())
            }
            Self::CredentialColumn { .. } => "schema".into(),
            Self::Import(_) => "import".into(),
        }
    }

    /// Lock contention can clear without user intervention. This says
    /// nothing about whether an arbitrary operation is safe to repeat.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        match self {
            Self::Sqlx(sqlx::Error::PoolTimedOut) => true,
            Self::Sqlx(sqlx::Error::Database(cause)) => cause
                .code()
                .and_then(|code| code.parse::<i32>().ok())
                // Extended SQLite result codes preserve the primary low byte.
                .is_some_and(|code| {
                    matches!(
                        code & 0xff,
                        libsqlite3_sys::SQLITE_BUSY | libsqlite3_sys::SQLITE_LOCKED
                    )
                }),
            _ => false,
        }
    }

    /// Whether SQLite refused the statement on a foreign key: a row naming a
    /// parent that does not exist. Foreign keys are enforced here, so a caller
    /// holding an id read earlier -- a meeting's folder, chosen at Start and
    /// used at Stop (KNEG-365) -- can tell "that parent has gone" from any
    /// other failure, and save without it.
    #[must_use]
    pub fn is_foreign_key_violation(&self) -> bool {
        matches!(self, Self::Sqlx(sqlx::Error::Database(error)) if error.is_foreign_key_violation())
    }
}

/// Substrings that mark a column name as a probable credential.
const CREDENTIAL_COLUMN_MARKERS: [&str; 7] = [
    "token",
    "secret",
    "password",
    "credential",
    "apikey",
    "api_key",
    "passphrase",
];

/// Column names that match a marker but are demonstrably not credentials.
///
/// Every entry needs a reason. Anything not listed here fails the check, so a
/// newly added `oauth_token` column is a test failure rather than a leak.
const CREDENTIAL_COLUMN_ALLOWLIST: [(&str, &str); 3] = [
    (
        "token_ref",
        "names a slot in the OS credential store; holds no secret",
    ),
    (
        "sync_token",
        "a calendar delta cursor issued by Google/Microsoft, not an auth token",
    ),
    ("sync_token_expires_at", "expiry of the above cursor"),
];

mod backup;
pub mod erase;

/// How long a statement waits for another connection before it gives up.
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// An open database.
#[derive(Debug, Clone)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Open (creating if absent) the database at `path` and bring it to the
    /// latest schema version.
    pub async fn open(path: &Path) -> Result<Self, StorageError> {
        #[cfg(unix)]
        kw_security::private_content::prepare_sqlite(path).map_err(|source| {
            StorageError::DataDir {
                path: path.display().to_string(),
                source,
            }
        })?;
        #[cfg(not(unix))]
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| StorageError::DataDir {
                path: parent.display().to_string(),
                source,
            })?;
        }

        let options = erase::connection(SqliteConnectOptions::new())
            .filename(path)
            .create_if_missing(!cfg!(unix))
            // WAL so a long read (a full-text search over every note) does not
            // block the write that records a finished dictation.
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT);

        // One connection until the file is ready. When `rewrite_once` ran with
        // others open, one of them answered its next statement with "no such
        // table" in 48 of 500 tries, and in none of 500 this way.
        let setup = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await?;
        let upgrading = backup::before_upgrade(path, &setup).await?;
        let ready = Self::from_pool(setup).await?;
        erase::rewrite_once(ready.pool()).await;
        ready.close().await;
        if !upgrading {
            backup::remove_expired(path);
        }

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    /// Open a private in-memory database, migrated. For tests, and for the
    /// dry-run half of an import.
    ///
    /// Pinned to a single connection: an in-memory SQLite database belongs to
    /// its connection, so a pool that opened a second one would hand out an
    /// empty, unmigrated database.
    pub async fn open_in_memory() -> Result<Self, StorageError> {
        let options = erase::connection(SqliteConnectOptions::new())
            .in_memory(true)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .min_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await?;

        Self::from_pool(pool).await
    }

    async fn from_pool(pool: SqlitePool) -> Result<Self, StorageError> {
        sqlx::migrate!("./migrations").run(&pool).await?;
        assert_no_credential_columns(&pool).await?;
        dictionary::migrate_vocabulary(&pool).await?;
        Ok(Self { pool })
    }

    #[must_use]
    pub const fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Flush and close, called on shutdown.
    ///
    /// **This does not guarantee the WAL has been checkpointed**, and the
    /// comment here used to say it did. Measured on 2026-08-31: on two runs in
    /// four hundred, under load, a committed row was still only in `-wal` after
    /// this returned. SQLite checkpoints when the last connection closes and
    /// skips it if it cannot take the lock, so this is best effort.
    ///
    /// Nothing in the application depends on it, because SQLite recovers the
    /// WAL on the next open. What did depend on it was a *test* that read the
    /// main file directly and drew a conclusion from what it did not find —
    /// see `import::tests::every_database_file` (KNEG-88).
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

/// Fail if any column in the schema looks like it holds a credential.
///
/// Runs over `sqlite_schema` rather than a hardcoded table list, so a table
/// added by a future migration is covered without anyone remembering to add it.
pub async fn assert_no_credential_columns(pool: &SqlitePool) -> Result<(), StorageError> {
    let tables = sqlx::query(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(pool)
    .await?;

    for table_row in tables {
        let table: String = table_row.try_get("name")?;

        // pragma_table_info is a table-valued function, so the table name is a
        // bindable parameter rather than string-interpolated SQL.
        let columns = sqlx::query("SELECT name FROM pragma_table_info(?)")
            .bind(&table)
            .fetch_all(pool)
            .await?;

        for column_row in columns {
            let column: String = column_row.try_get("name")?;
            let lower = column.to_lowercase();

            let allowed = CREDENTIAL_COLUMN_ALLOWLIST
                .iter()
                .any(|(name, _)| *name == lower);
            if allowed {
                continue;
            }

            if CREDENTIAL_COLUMN_MARKERS.iter().any(|m| lower.contains(m)) {
                return Err(StorageError::CredentialColumn { table, column });
            }
        }
    }

    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    #[cfg(target_os = "macos")]
    fn named_sqlite_acl(path: &std::path::Path, install: bool) {
        // Both external tools operate in another process, so inspecting
        // ACLs in the test itself cannot release the writer's POSIX locks.
        if install {
            let set = std::process::Command::new("/bin/chmod")
                .args(["+a", "everyone allow read"])
                .arg(path)
                .output()
                .unwrap();
            assert!(
                set.status.success(),
                "{}",
                String::from_utf8_lossy(&set.stderr)
            );
        }
        let list = std::process::Command::new("/bin/ls")
            .arg("-le")
            .arg(path)
            .env("LC_ALL", "C")
            .output()
            .unwrap();
        assert!(list.status.success());
        assert_eq!(
            String::from_utf8_lossy(&list.stdout).contains("allow read"),
            install
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn sqlite_modes_cover_fresh_and_live_legacy_files_without_dropping_writer_locks() {
        use sqlx::{Connection, Executor};
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        const CHILD: &str = "KW_TEST_PRIVATE_SQLITE_LOCK";
        if let Some(path) = std::env::var_os(CHILD) {
            let options = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(path)
                .busy_timeout(std::time::Duration::from_millis(100));
            let mut db = sqlx::SqliteConnection::connect_with(&options)
                .await
                .unwrap();
            let error = db.execute("BEGIN IMMEDIATE").await.unwrap_err();
            assert_eq!(
                error.as_database_error().and_then(|e| e.code()).as_deref(),
                Some("5")
            );
            return;
        }
        let temp = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o755))
            .tempdir()
            .unwrap();
        let path = temp.path().join("legacy.sqlite");
        let db = super::Db::open(&path).await.unwrap();
        let mut held = db.pool().acquire().await.unwrap();
        held.execute("BEGIN IMMEDIATE").await.unwrap();
        held.execute("CREATE TABLE private_fixture(value TEXT)")
            .await
            .unwrap();
        held.execute("INSERT INTO private_fixture VALUES ('preserved')")
            .await
            .unwrap();
        let files = [
            path.clone(),
            temp.path().join("legacy.sqlite-wal"),
            temp.path().join("legacy.sqlite-shm"),
        ];
        for file in &files {
            assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
            #[cfg(target_os = "macos")]
            named_sqlite_acl(file, true);
            #[cfg(not(target_os = "macos"))]
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        kw_security::private_content::prepare_sqlite(&path).unwrap();
        for file in &files {
            assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
            #[cfg(target_os = "macos")]
            named_sqlite_acl(file, false);
        }
        let test_name =
            "tests::sqlite_modes_cover_fresh_and_live_legacy_files_without_dropping_writer_locks";
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name])
            .env(CHILD, &path)
            .output()
            .unwrap();
        assert!(
            child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        held.execute("COMMIT").await.unwrap();
        drop(held);
        db.close().await;
        let db = super::Db::open(&path).await.unwrap();
        let value: String = sqlx::query_scalar("SELECT value FROM private_fixture")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(value, "preserved");
        db.close().await;

        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Delete);
        let mut legacy = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        legacy.execute("BEGIN IMMEDIATE").await.unwrap();
        legacy
            .execute("UPDATE private_fixture SET value = 'uncommitted'")
            .await
            .unwrap();
        let journal = temp.path().join("legacy.sqlite-journal");
        assert_eq!(journal.metadata().unwrap().mode() & 0o777, 0o600);
        #[cfg(target_os = "macos")]
        named_sqlite_acl(&journal, true);
        #[cfg(not(target_os = "macos"))]
        std::fs::set_permissions(&journal, std::fs::Permissions::from_mode(0o644)).unwrap();
        kw_security::private_content::prepare_sqlite(&path).unwrap();
        assert_eq!(journal.metadata().unwrap().mode() & 0o777, 0o600);
        #[cfg(target_os = "macos")]
        named_sqlite_acl(&journal, false);
        legacy.execute("ROLLBACK").await.unwrap();
        let value: String = sqlx::query_scalar("SELECT value FROM private_fixture")
            .fetch_one(&mut legacy)
            .await
            .unwrap();
        assert_eq!(value, "preserved");
    }
    use super::*;
    use sqlx::Executor as _;

    #[test]
    fn checked_in_migrations_have_lf_line_endings() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut checked = 0;
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|extension| extension != "sql") {
                continue;
            }
            checked += 1;
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                !bytes.contains(&b'\r'),
                "{} contains CR bytes; sqlx checksums migration bytes, so normalize it to LF",
                path.display()
            );
        }
        assert!(checked > 0, "no SQL migrations were checked");
    }

    async fn db() -> Db {
        Db::open_in_memory()
            .await
            .expect("in-memory db should migrate")
    }

    #[tokio::test]
    async fn migrations_apply_and_are_recorded() {
        let db = db().await;
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert!(
            applied >= 1,
            "at least the initial migration should be recorded"
        );
    }

    #[tokio::test]
    async fn migrations_are_idempotent_across_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kw.db");

        let first = Db::open(&path).await.unwrap();
        first.close().await;

        // The second open must not re-apply any migration.
        let second = Db::open(&path).await.unwrap();
        let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
            .fetch_one(second.pool())
            .await
            .unwrap();
        assert_eq!(
            applied,
            sqlx::migrate!("./migrations").iter().count() as i64,
            "each storage migration must be recorded exactly once"
        );
        second.close().await;
    }

    #[tokio::test]
    async fn every_expected_table_exists_and_no_cloud_table_does() {
        let db = db().await;
        let rows = sqlx::query("SELECT name FROM sqlite_schema WHERE type = 'table'")
            .fetch_all(db.pool())
            .await
            .unwrap();
        let names: Vec<String> = rows.iter().map(|r| r.get::<String, _>("name")).collect();

        for expected in [
            "transcriptions",
            "custom_dictionary",
            "snippets",
            "folders",
            "notes",
            "actions",
            "agent_conversations",
            "agent_messages",
            "google_calendar_tokens",
            "google_calendars",
            "microsoft_calendar_tokens",
            "microsoft_calendars",
            "apple_calendars",
            "calendar_events",
            "calendar_cache_bindings",
            "contacts",
            "speaker_profiles",
            "speaker_mappings",
            "note_speaker_embeddings",
            "note_recordings",
            "note_recording_state",
            "folder_share_operations",
            "settings",
        ] {
            assert!(
                names.iter().any(|n| n == expected),
                "missing table {expected}"
            );
        }

        // These three exist upstream only to serve the hosted sync service.
        for gone in [
            "spaces",
            "pending_vector_purges",
            "optimistic_folder_delete_rows",
        ] {
            assert!(!names.iter().any(|n| n == gone), "{gone} should not exist");
        }
    }

    #[tokio::test]
    async fn no_sync_or_cloud_columns_survive_anywhere() {
        let db = db().await;
        let tables = sqlx::query(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(db.pool())
        .await
        .unwrap();

        for t in tables {
            let table: String = t.get("name");
            let cols = sqlx::query("SELECT name FROM pragma_table_info(?)")
                .bind(&table)
                .fetch_all(db.pool())
                .await
                .unwrap();
            for c in cols {
                let col: String = c.get("name");
                for forbidden in [
                    "cloud_id",
                    "sync_status",
                    "deleted_at",
                    "space_id",
                    "left_team",
                    "is_shared",
                    "share_token",
                    "owner_user_id",
                    "updated_by_user_id",
                    "cloud_updated_at",
                ] {
                    assert_ne!(col, forbidden, "{table}.{col} is a sync column");
                }
                assert!(
                    !col.starts_with("client_") || col == "client_id",
                    "{table}.{col} looks like a sync client id"
                );
            }
        }
    }

    #[tokio::test]
    async fn credential_column_check_passes_on_our_own_schema() {
        let db = db().await;
        assert_no_credential_columns(db.pool()).await.unwrap();
    }

    #[tokio::test]
    async fn credential_column_check_catches_a_reintroduced_refresh_token() {
        let db = db().await;

        // Exactly the upstream defect: a plaintext OAuth token column.
        db.pool()
            .execute("ALTER TABLE google_calendar_tokens ADD COLUMN refresh_token TEXT")
            .await
            .unwrap();

        let err = assert_no_credential_columns(db.pool()).await.unwrap_err();
        match err {
            StorageError::CredentialColumn { table, column } => {
                assert_eq!(table, "google_calendar_tokens");
                assert_eq!(column, "refresh_token");
            }
            other => panic!("expected CredentialColumn, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn credential_column_check_catches_a_new_table_too() {
        let db = db().await;
        db.pool()
            .execute("CREATE TABLE plugins (id INTEGER PRIMARY KEY, api_key TEXT)")
            .await
            .unwrap();
        assert!(matches!(
            assert_no_credential_columns(db.pool()).await,
            Err(StorageError::CredentialColumn { .. })
        ));
    }

    #[tokio::test]
    async fn allowlisted_names_do_not_trip_the_check() {
        // token_ref and sync_token are both in the shipped schema and both match
        // a marker; if the allowlist stopped working, migration itself would fail.
        let db = db().await;
        let cols = sqlx::query("SELECT name FROM pragma_table_info('google_calendars')")
            .fetch_all(db.pool())
            .await
            .unwrap();
        let names: Vec<String> = cols.iter().map(|r| r.get::<String, _>("name")).collect();
        assert!(names.iter().any(|n| n == "sync_token"));
    }

    #[tokio::test]
    async fn fts_triggers_keep_the_index_in_step_with_notes() {
        let db = db().await;
        let p = db.pool();

        sqlx::query("INSERT INTO notes (title, content) VALUES (?, ?)")
            .bind("Quarterly review")
            .bind("discussed the budget for the warehouse")
            .execute(p)
            .await
            .unwrap();

        let hits: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                .bind("warehouse")
                .fetch_one(p)
                .await
                .unwrap();
        assert_eq!(hits, 1, "insert trigger should have indexed the note");

        // Update: the old terms must stop matching, the new ones must start.
        sqlx::query("UPDATE notes SET content = ? WHERE title = ?")
            .bind("discussed the budget for the office")
            .bind("Quarterly review")
            .execute(p)
            .await
            .unwrap();

        let stale: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                .bind("warehouse")
                .fetch_one(p)
                .await
                .unwrap();
        assert_eq!(stale, 0, "update trigger should have removed the old terms");

        let fresh: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                .bind("office")
                .fetch_one(p)
                .await
                .unwrap();
        assert_eq!(fresh, 1);

        sqlx::query("DELETE FROM notes").execute(p).await.unwrap();
        let after_delete: i64 =
            sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                .bind("office")
                .fetch_one(p)
                .await
                .unwrap();
        assert_eq!(
            after_delete, 0,
            "delete trigger should have removed the row"
        );
    }

    #[tokio::test]
    async fn foreign_keys_are_enforced() {
        let db = db().await;
        let orphan = sqlx::query("INSERT INTO agent_messages (conversation_id, role, content) VALUES (9999, 'user', 'hi')")
            .execute(db.pool())
            .await;
        assert!(
            orphan.is_err(),
            "foreign_keys pragma should reject the orphan"
        );
    }

    #[tokio::test]
    async fn a_refused_foreign_key_says_so_and_other_failures_do_not() {
        let db = db().await;
        let orphan: StorageError =
            sqlx::query("INSERT INTO notes (title, folder_id) VALUES ('m', 9999)")
                .execute(db.pool())
                .await
                .unwrap_err()
                .into();
        assert!(orphan.is_foreign_key_violation(), "{orphan}");

        let other: StorageError = sqlx::query("INSERT INTO no_such_table VALUES (1)")
            .execute(db.pool())
            .await
            .unwrap_err()
            .into();
        assert!(!other.is_foreign_key_violation(), "{other}");
        assert!(!StorageError::Import("x".into()).is_foreign_key_violation());
    }

    #[tokio::test]
    async fn deleting_a_note_cascades_to_its_speaker_rows() {
        let db = db().await;
        let p = db.pool();

        let id: i64 = sqlx::query_scalar("INSERT INTO notes (title) VALUES ('m') RETURNING id")
            .fetch_one(p)
            .await
            .unwrap();
        sqlx::query("INSERT INTO speaker_mappings (note_id, speaker_id, display_name) VALUES (?, 'S1', 'Ada')")
            .bind(id)
            .execute(p)
            .await
            .unwrap();

        sqlx::query("DELETE FROM notes WHERE id = ?")
            .bind(id)
            .execute(p)
            .await
            .unwrap();

        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM speaker_mappings")
            .fetch_one(p)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }
    #[tokio::test]
    async fn workspace_migration_backfills_transcripts_without_changing_bodies() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../migrations/0001_initial.sql"))
            .execute(&pool)
            .await
            .unwrap();
        for transcript in [
            r#"[{"text":"migrationword"}]"#,
            "legacyword",
            r#"[null,12,"ignored",{"text":"mixedword"}]"#,
        ] {
            sqlx::query(
                "INSERT INTO notes(title,content,transcript) VALUES ('Title','# Title body',?)",
            )
            .bind(transcript)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::raw_sql(include_str!("../migrations/0006_note_workspace.sql"))
            .execute(&pool)
            .await
            .unwrap();
        for word in ["migrationword", "legacyword", "mixedword"] {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?")
                    .bind(word)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(count, 1);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM notes WHERE content='# Title body' AND recording_details IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 3);
    }

    async fn matches(pool: &SqlitePool, table: &str, query: &str) -> i64 {
        sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {table} WHERE {table} MATCH ?"
        ))
        .bind(query)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn dictation_history_search_keeps_swedish_letters_apart() {
        // KNEG-405, for the index the local API's transcription search reads.
        let db = db().await;
        let p = db.pool();
        for text in ["Detta är för dig", "This is for you", "Vi ses HÄR"] {
            sqlx::query("INSERT INTO transcriptions (text) VALUES (?)")
                .bind(text)
                .execute(p)
                .await
                .unwrap();
        }
        for (query, expected) in [("för", 1), ("for", 1), ("här", 1), ("har", 0)] {
            assert_eq!(
                matches(p, "transcriptions_fts", query).await,
                expected,
                "{query:?}"
            );
        }
    }

    #[tokio::test]
    async fn search_tokenizer_migration_reindexes_what_was_already_there() {
        // An existing profile has both indexes built with the old tokenizer, so
        // the migration has to refill them, not just change how new rows go in.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in [
            include_str!("../migrations/0001_initial.sql"),
            include_str!("../migrations/0002_note_recordings.sql"),
            include_str!("../migrations/0003_automation.sql"),
            include_str!("../migrations/0004_desktop_import_origin.sql"),
            include_str!("../migrations/0005_meeting_summaries.sql"),
            include_str!("../migrations/0006_note_workspace.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO notes (title, content, transcript) VALUES ('Plan', 'Vi ses här', ?)",
        )
        .bind(r#"[{"text":"ett möte i morgon","timestamp":0}]"#)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO transcriptions (text) VALUES ('Detta är för dig')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            matches(&pool, "notes_fts", "har").await,
            1,
            "the old tokenizer folds ä"
        );

        sqlx::raw_sql(include_str!("../migrations/0007_search_tokenizer.sql"))
            .execute(&pool)
            .await
            .unwrap();

        for (table, query, expected) in [
            ("notes_fts", "här", 1),
            ("notes_fts", "har", 0),
            ("notes_fts", "möte", 1),
            ("notes_fts", "mote", 0),
            ("transcriptions_fts", "för", 1),
            ("transcriptions_fts", "for", 0),
        ] {
            assert_eq!(
                matches(&pool, table, query).await,
                expected,
                "{table} {query:?}"
            );
        }

        // The triggers came back with the tables.
        sqlx::query("UPDATE notes SET content = 'Det var så'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(matches(&pool, "notes_fts", "så").await, 1);
        assert_eq!(matches(&pool, "notes_fts", "här").await, 0);
        sqlx::query("UPDATE transcriptions SET text = 'Hon sa nej'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(matches(&pool, "transcriptions_fts", "sa").await, 1);
        assert_eq!(matches(&pool, "transcriptions_fts", "för").await, 0);
        sqlx::query("DELETE FROM notes")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM transcriptions")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(matches(&pool, "notes_fts", "så").await, 0);
        assert_eq!(matches(&pool, "transcriptions_fts", "sa").await, 0);
    }

    /// What `note_segments_fts` holds, as (rowid, text) in rowid order.
    async fn segment_rows(pool: &SqlitePool) -> Vec<(i64, String)> {
        sqlx::query_as("SELECT rowid, text FROM note_segments_fts ORDER BY rowid")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    /// 2^20: each note's transcript rows are the range id * SPAN .. + SPAN - 1.
    const SPAN: i64 = 1 << 20;

    #[tokio::test]
    async fn transcript_row_migration_backfills_what_was_already_there() {
        // KNEG-406. A profile that already has meetings must get their rows
        // indexed by the migration, not only the meetings recorded after it.
        // Only segments that are objects with text are indexed, each at its
        // position in the stored array -- not its position among the indexed
        // ones -- and a transcript that isn't an array, isn't JSON, or is
        // missing adds nothing and fails nothing.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in [
            include_str!("../migrations/0001_initial.sql"),
            include_str!("../migrations/0002_note_recordings.sql"),
            include_str!("../migrations/0003_automation.sql"),
            include_str!("../migrations/0004_desktop_import_origin.sql"),
            include_str!("../migrations/0005_meeting_summaries.sql"),
            include_str!("../migrations/0006_note_workspace.sql"),
            include_str!("../migrations/0007_search_tokenizer.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        let meeting: i64 = sqlx::query_scalar(
            "INSERT INTO notes (title, content, transcript) VALUES ('Meeting', '', ?) RETURNING id",
        )
        .bind(r#"[{"text":"first row","timestamp":0},7,{"text":"third row","timestamp":2},{"timestamp":3}]"#)
        .fetch_one(&pool)
        .await
        .unwrap();
        for transcript in [
            Some("plain text from an old import"),
            Some(r#"{"text":"an object, not a list"}"#),
            Some("[{\"text\":"),
            None,
        ] {
            sqlx::query("INSERT INTO notes (title, content, transcript) VALUES ('Other', '', ?)")
                .bind(transcript)
                .execute(&pool)
                .await
                .unwrap();
        }

        sqlx::raw_sql(include_str!("../migrations/0008_transcript_rows.sql"))
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(
            segment_rows(&pool).await,
            [
                (meeting * SPAN, "first row".to_owned()),
                (meeting * SPAN + 2, "third row".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn segment_index_follows_transcript_rewrites_and_deletes() {
        // The triggers keep each note's range and only its range: two notes
        // with adjacent ids, so an off-by-one in the range reaches the
        // neighbour's first row.
        let db = db().await;
        let pool = db.pool();
        let insert = |transcript: &'static str| async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO notes (title, content, transcript) VALUES ('M', '', ?) RETURNING id",
            )
            .bind(transcript)
            .fetch_one(pool)
            .await
            .unwrap()
        };
        let first = insert(r#"[{"text":"alpha"},{"text":"beta"}]"#).await;
        let second = insert(r#"[{"text":"gamma"}]"#).await;
        assert_eq!(second, first + 1);
        assert_eq!(
            segment_rows(pool).await,
            [
                (first * SPAN, "alpha".to_owned()),
                (first * SPAN + 1, "beta".to_owned()),
                (second * SPAN, "gamma".to_owned()),
            ]
        );

        sqlx::query("UPDATE notes SET transcript = ? WHERE id = ?")
            .bind(r#"[{"text":"delta"}]"#)
            .bind(first)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            segment_rows(pool).await,
            [
                (first * SPAN, "delta".to_owned()),
                (second * SPAN, "gamma".to_owned()),
            ]
        );

        sqlx::query("DELETE FROM notes WHERE id = ?")
            .bind(first)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            segment_rows(pool).await,
            [(second * SPAN, "gamma".to_owned())]
        );
    }

    #[tokio::test]
    async fn transcribed_by_migration_leaves_existing_notes_unattributed() {
        // KNEG-368. Where a note saved before this was transcribed was never
        // recorded, so the migration must not guess it: NULL, which the note
        // shows as nothing.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in [
            include_str!("../migrations/0001_initial.sql"),
            include_str!("../migrations/0002_note_recordings.sql"),
            include_str!("../migrations/0003_automation.sql"),
            include_str!("../migrations/0004_desktop_import_origin.sql"),
            include_str!("../migrations/0005_meeting_summaries.sql"),
            include_str!("../migrations/0006_note_workspace.sql"),
            include_str!("../migrations/0007_search_tokenizer.sql"),
            include_str!("../migrations/0008_transcript_rows.sql"),
            include_str!("../migrations/0009_folder_sharing.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO notes (title, content, transcript) VALUES ('Meeting', '', ?) RETURNING id",
        )
        .bind(r#"[{"text":"from before","timestamp":0}]"#)
        .fetch_one(&pool)
        .await
        .unwrap();

        sqlx::raw_sql(include_str!("../migrations/0010_transcribed_by.sql"))
            .execute(&pool)
            .await
            .unwrap();

        let recorded: Option<String> =
            sqlx::query_scalar("SELECT transcribed_by FROM notes WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(recorded, None);
    }

    #[tokio::test]
    async fn trash_migration_leaves_every_note_live() {
        // KNEG-401. Trash is new: no note was deleted into it before this, so
        // every note the migration finds stays where it was, and the index
        // holds only the notes in Trash -- none yet.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in [
            include_str!("../migrations/0001_initial.sql"),
            include_str!("../migrations/0002_note_recordings.sql"),
            include_str!("../migrations/0003_automation.sql"),
            include_str!("../migrations/0004_desktop_import_origin.sql"),
            include_str!("../migrations/0005_meeting_summaries.sql"),
            include_str!("../migrations/0006_note_workspace.sql"),
            include_str!("../migrations/0007_search_tokenizer.sql"),
            include_str!("../migrations/0008_transcript_rows.sql"),
            include_str!("../migrations/0009_folder_sharing.sql"),
            include_str!("../migrations/0010_transcribed_by.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await.unwrap();
        }
        for title in ["Kickoff", "Weekly", "Scratch"] {
            sqlx::query("INSERT INTO notes (title, content) VALUES (?, 'from before')")
                .bind(title)
                .execute(&pool)
                .await
                .unwrap();
        }

        sqlx::raw_sql(include_str!("../migrations/0011_note_trash.sql"))
            .execute(&pool)
            .await
            .unwrap();

        let trashed: Vec<Option<String>> =
            sqlx::query_scalar("SELECT trashed_at FROM notes ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(trashed, vec![None, None, None]);
        let index: String = sqlx::query_scalar(
            "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'idx_notes_trashed'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            index.contains("WHERE trashed_at IS NOT NULL"),
            "only notes in Trash are indexed: {index}"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod voice_retention_tests {
    #[tokio::test]
    async fn upgrade_removes_every_meeting_embedding_but_preserves_explicit_profiles_and_names() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for migration in sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version < 14)
        {
            sqlx::raw_sql(&migration.sql).execute(&pool).await.unwrap();
        }
        sqlx::raw_sql("INSERT INTO notes(id,title) VALUES(1,'one'),(2,'two'); INSERT INTO speaker_profiles(id,display_name,embedding) VALUES(1,'Ada',X'010203'); INSERT INTO speaker_mappings VALUES(1,'speaker_0',1,'Ada','manual'); INSERT INTO note_speaker_embeddings(note_id,speaker_id,embedding,enrolled_profile_id) VALUES(1,'speaker_0',X'040506',1),(2,'speaker_4',X'070809',NULL);").execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/0014_voice_retention.sql"))
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM note_speaker_embeddings")
                .fetch_one(&pool)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            sqlx::query_scalar::<_, Vec<u8>>("SELECT embedding FROM speaker_profiles")
                .fetch_one(&pool)
                .await
                .unwrap(),
            vec![1, 2, 3]
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT display_name FROM speaker_mappings")
                .fetch_one(&pool)
                .await
                .unwrap(),
            "Ada"
        );
        assert!(sqlx::query("INSERT INTO note_speaker_embeddings(note_id,speaker_id,embedding) VALUES(1,'speaker_1',X'01')").execute(&pool).await.is_err());
    }
}
