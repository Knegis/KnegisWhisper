//! Application state, and the one place the database and credential store are
//! constructed.
//!
//! Held in Tauri's managed state so commands receive it rather than reaching for
//! a global. That is not ceremony: it is what makes the credential store
//! substitutable, and it means nothing can quietly open a second connection pool
//! to the same SQLite file.

use std::sync::Arc;

use kw_security::{CredentialStore, OsCredentialStore};
use kw_storage::Db;

/// Everything a command might need.
#[derive(Clone)]
pub struct AppState {
    db: Db,
    credentials: Arc<dyn CredentialStore>,
    /// The workspace's single HTTP client. Built once here so every feature
    /// shares one connection pool and one set of timeouts.
    policy: kw_network_policy::NetworkPolicy,
    recording_directory: std::path::PathBuf,
    #[cfg(test)]
    test_import_scratch: Option<Arc<tempfile::TempDir>>,
    pub(crate) incidents: crate::diagnostics::Incidents,
    pub(crate) downloads: crate::activity::DownloadProgress,
    pub(crate) transcript_pages:
        Arc<tokio::sync::Mutex<kw_notes_core::transcript_page::PendingPages>>,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No credential store internals, no connection string.
        f.write_str("AppState { db: <open>, credentials: <os> }")
    }
}

/// Open the application's database, saying so if it cannot be.
///
/// The step's own error is kept as the cause, not formatted into the message:
/// `{:#}` on an error chain joins every cause, and the startup message lists
/// the causes again, so "unable to open database file" was shown three times
/// (KNEG-570).
async fn open_database(path: &std::path::Path) -> anyhow::Result<Db> {
    use anyhow::Context as _;
    Db::open(path).await.context("could not open the database")
}

impl AppState {
    /// Open the database at its usual location and bring it up to date.
    ///
    /// Each step names itself as the context of its failure and keeps the
    /// failure as the cause, which the startup message lists once (KNEG-570).
    pub async fn open() -> anyhow::Result<Self> {
        use anyhow::Context as _;
        let path = kw_storage::paths::database_path();
        #[cfg(unix)]
        {
            kw_notes_core::private_files::prepare(&kw_storage::paths::data_dir())
                .context("could not prepare the private data folder")?;
            kw_notes_core::private_files::prepare_import_scratch(
                &kw_storage::paths::audio_temp_dir()
                    .context("could not find the folder for temporary audio")?,
            )
            .context("could not prepare the folder for temporary audio")?;
        }
        tracing::info!(path = %path.display(), "opening the database");
        let db = open_database(&path).await?;
        let policy = kw_network_policy::NetworkPolicy::new()
            .context("could not set up the network policy")?;
        crate::processing::restore(&db, &policy).await?;
        Ok(Self {
            db,
            credentials: if kw_storage::paths::debug_profile().is_some() {
                Arc::new(kw_security::MemoryCredentialStore::new())
            } else {
                Arc::new(OsCredentialStore::new())
            },
            policy,
            recording_directory: kw_notes_core::recordings::recording_dir(),
            #[cfg(test)]
            test_import_scratch: None,
            incidents: Default::default(),
            downloads: Default::default(),
            transcript_pages: Default::default(),
        })
    }

    /// For tests: an in-memory database and an in-memory credential store, so a
    /// test never touches the developer's real keychain.
    #[cfg(test)]
    pub async fn in_memory() -> anyhow::Result<Self> {
        Ok(Self {
            db: Db::open_in_memory().await?,
            credentials: Arc::new(kw_security::MemoryCredentialStore::new()),
            policy: kw_network_policy::NetworkPolicy::new()?,
            recording_directory: kw_notes_core::recordings::recording_dir(),
            test_import_scratch: Some(Arc::new(tempfile::tempdir()?)),
            incidents: Default::default(),
            downloads: Default::default(),
            transcript_pages: Default::default(),
        })
    }

    /// Reopen a disposable native-test database without using the user's profile.
    #[cfg(all(test, windows, feature = "tauri-test"))]
    pub(crate) fn with_test_db(mut self, db: Db) -> Self {
        self.db = db;
        self
    }

    #[must_use]
    pub const fn db(&self) -> &Db {
        &self.db
    }

    pub fn recording_directory(&self) -> &std::path::Path {
        &self.recording_directory
    }

    pub(crate) fn import_scratch_directory(&self) -> std::io::Result<std::path::PathBuf> {
        #[cfg(test)]
        if let Some(fixture) = &self.test_import_scratch {
            return Ok(fixture.path().to_owned());
        }
        kw_storage::paths::audio_temp_dir()
    }

    /// Keep native and mock IPC tests away from the user's real recordings.
    #[cfg(all(test, feature = "tauri-test"))]
    pub fn with_recording_directory(mut self, directory: std::path::PathBuf) -> Self {
        self.recording_directory = directory;
        self
    }

    #[must_use]
    pub fn credentials(&self) -> &dyn CredentialStore {
        self.credentials.as_ref()
    }

    /// The credential store as a shared handle, for the adapters that outlive a
    /// single command.
    #[must_use]
    pub fn credentials_arc(&self) -> Arc<dyn CredentialStore> {
        Arc::clone(&self.credentials)
    }

    #[must_use]
    pub const fn policy(&self) -> &kw_network_policy::NetworkPolicy {
        &self.policy
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod open_tests {
    use super::*;

    /// A directory where the database should be, the failure KNEG-570 was
    /// checked with by hand: the startup message names each cause once. On
    /// Windows SQLite refuses it ("unable to open database file"); on Unix the
    /// private-file check refuses it first, so the root cause is counted, not
    /// a phrase.
    #[tokio::test]
    async fn a_database_that_cannot_be_opened_is_explained_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("knegiswhisper.db");
        std::fs::create_dir(&path).unwrap();
        let error = open_database(&path)
            .await
            .map(drop)
            .expect_err("a directory is no database");
        let root = error.root_cause().to_string();
        let boxed: Box<dyn std::error::Error> = error.into();
        let message =
            crate::startup_failure::message(boxed.as_ref(), std::path::Path::new("app.log"));
        assert!(message.contains("could not open the database"), "{message}");
        assert!(!root.trim().is_empty());
        assert_eq!(message.matches(root.as_str()).count(), 1, "{message}");
        if cfg!(windows) {
            assert_eq!(
                message.matches("unable to open database file").count(),
                1,
                "{message}"
            );
        }
    }
}
