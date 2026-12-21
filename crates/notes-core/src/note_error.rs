//! Preserve the storage cause in Rust. IPC publishes stable recovery codes
//! and a safe message, never raw database diagnostics.
use crate::write_error::WriteError;

#[derive(Debug, thiserror::Error)]
pub enum NoteError {
    #[error("This note no longer exists.")]
    Missing,
    #[error("{0}")]
    Trashed(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("{0}")]
    Rejected(String),
    #[error("Could not access note storage. Please retry.")]
    Database(#[from] sqlx::Error),
    /// A database failure in an operation that can say what failed.
    #[error("{message}")]
    During {
        message: &'static str,
        source: sqlx::Error,
    },
    #[error("could not delete {}: {source}", path.display())]
    Undeleted {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("Could not read the recording record.")]
    Storage(#[from] kw_storage::StorageError),
    #[error("Could not inspect the recording.")]
    File(#[from] std::io::Error),
    #[error("Could not encode the saved note data.")]
    Format(#[from] serde_json::Error),
    #[error("Could not read the note's speaker names.")]
    SpeakerNames(#[source] serde_json::Error),
    #[error("The transcript row exceeds the supported range.")]
    Range(#[from] std::num::TryFromIntError),
    #[error("The save could not be confirmed. Reload before retrying.")]
    Commit(#[source] sqlx::Error),
    #[error(transparent)]
    Write(#[from] WriteError),
}

impl From<&'static str> for NoteError {
    fn from(message: &'static str) -> Self {
        Self::Rejected(message.to_owned())
    }
}
impl From<String> for NoteError {
    fn from(message: String) -> Self {
        Self::Rejected(message)
    }
}
impl NoteError {
    /// Names what a database failure interrupted, and keeps its cause.
    pub(crate) fn during(message: &'static str) -> impl Fn(sqlx::Error) -> Self + Copy {
        move |source| Self::During { message, source }
    }

    fn log_cause(&self, reference: &str) {
        let failure = match self {
            Self::Database(error) | Self::Commit(error) | Self::During { source: error, .. } => {
                kw_storage::database_diagnostic(error)
            }
            Self::Storage(error) => error.diagnostic(),
            Self::File(error) | Self::Undeleted { source: error, .. } => {
                format!("io-{:?}", error.kind())
            }
            Self::Format(error) | Self::SpeakerNames(error) => {
                format!("format-{:?}", error.classify())
            }
            Self::Range(_) => "integer-range".to_owned(),
            Self::Missing
            | Self::Trashed(_)
            | Self::Conflict(_)
            | Self::Rejected(_)
            | Self::Write(_) => return,
        };
        tracing::warn!(%reference, %failure, "note operation failed");
    }

    /// No write was committed. Keep the specific recovery text while
    /// retaining the safe cause for the same support reference.
    pub fn before_write(self, message: &'static str) -> WriteError {
        let response = WriteError::rejected(message);
        self.log_cause(&response.reference);
        response
    }

    /// The caller already committed a change. A failed follow-up read
    /// cannot safely advise retrying the original mutation.
    pub fn after_write(self, message: &'static str) -> WriteError {
        let response = WriteError::unknown(message);
        self.log_cause(&response.reference);
        response
    }
}

impl From<NoteError> for WriteError {
    fn from(error: NoteError) -> Self {
        let response = match error {
            NoteError::Missing => Self::missing(),
            NoteError::Trashed(message) => Self::trashed_for(message),
            NoteError::Conflict(message) => Self::conflict(message),
            NoteError::Write(error) => return error,
            NoteError::Commit(_) => Self::unknown(error.to_string()),
            _ => Self::rejected(error.to_string()),
        };
        error.log_cause(&response.reference);
        response
    }
}

/// A read has no commit to reconcile. The UI can close a missing note
/// or retry the read without offering to repeat a mutation.
#[derive(Debug, serde::Serialize, ts_rs::TS)]
#[serde(tag = "code", rename_all = "kebab-case")]
pub enum NoteReadError {
    Missing { message: String },
    Unavailable { message: String, reference: String },
}

impl From<NoteError> for NoteReadError {
    fn from(error: NoteError) -> Self {
        let message = error.to_string();
        if matches!(error, NoteError::Missing) {
            Self::Missing { message }
        } else {
            let reference = uuid::Uuid::new_v4().simple().to_string();
            error.log_cause(&reference);
            Self::Unavailable { message, reference }
        }
    }
}

// Compatibility for background workers that persist a human-readable job outcome.
impl From<NoteError> for String {
    fn from(error: NoteError) -> Self {
        error.log_cause("worker");
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write_error::{WriteCode, WriteRecovery};

    #[test]
    fn read_failure_and_post_commit_failure_need_different_recovery() {
        let read = NoteReadError::from(NoteError::Database(sqlx::Error::PoolClosed));
        assert!(matches!(read, NoteReadError::Unavailable { .. }));
        let missing = NoteReadError::from(NoteError::Missing);
        assert!(matches!(missing, NoteReadError::Missing { .. }));
        let response =
            NoteError::Database(sqlx::Error::PoolClosed).after_write("Reload the saved result.");
        assert_eq!(response.code, WriteCode::UnknownCommit);
        assert_eq!(response.recovery, WriteRecovery::ReadBack);
        assert!(!response.unchanged);
    }

    #[test]
    fn a_named_database_failure_keeps_its_sentence_and_its_cause() {
        let error = NoteError::during("Could not read the transcription state.")(
            sqlx::Error::ColumnNotFound("private marker".into()),
        );
        assert!(
            matches!(&error, NoteError::During { source, .. }
                if kw_storage::database_diagnostic(source) == "column-missing"),
            "{error:?}"
        );
        assert_eq!(
            String::from(error),
            "Could not read the transcription state."
        );
    }

    #[test]
    fn database_diagnostics_do_not_repeat_content() {
        let database = sqlx::Error::ColumnNotFound("private marker".into());
        assert_eq!(kw_storage::database_diagnostic(&database), "column-missing");
        let response: WriteError = NoteError::Database(database).into();
        assert_eq!(response.code, WriteCode::Rejected);
        assert!(!response.message.contains("private marker"));
    }
}
