//! Stable mutation failures shared by the desktop and editor recovery logic.
//! Never classify a committed write by a translated display string.

use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum WriteCode {
    Conflict,
    Missing,
    Trashed,
    Rejected,
    UnknownCommit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum WriteRecovery {
    Review,
    Copy,
    Restore,
    Retry,
    ReadBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct WriteError {
    pub code: WriteCode,
    pub message: String,
    pub recovery: WriteRecovery,
    /// False means the caller must read storage before deciding what survived.
    pub unchanged: bool,
    pub reference: String,
}

impl WriteError {
    fn new(code: WriteCode, message: impl Into<String>) -> Self {
        let recovery = match code {
            WriteCode::Conflict => WriteRecovery::Review,
            WriteCode::Missing => WriteRecovery::Copy,
            WriteCode::Trashed => WriteRecovery::Restore,
            WriteCode::Rejected => WriteRecovery::Retry,
            WriteCode::UnknownCommit => WriteRecovery::ReadBack,
        };
        let reference = uuid::Uuid::new_v4().simple().to_string();
        tracing::warn!(?code, %reference, "Write could not be confirmed");
        Self {
            code,
            message: message.into(),
            recovery,
            unchanged: code != WriteCode::UnknownCommit,
            reference,
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(WriteCode::Conflict, message)
    }
    pub fn missing() -> Self {
        Self::new(WriteCode::Missing, "This note no longer exists.")
    }
    pub fn trashed() -> Self {
        Self::trashed_for("This note is in Trash. Restore it to edit it.")
    }
    pub(crate) fn trashed_for(message: &'static str) -> Self {
        Self::new(WriteCode::Trashed, message)
    }
    pub fn rejected(message: impl Into<String>) -> Self {
        Self::new(WriteCode::Rejected, message)
    }
    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(WriteCode::UnknownCommit, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_recovery_contract_does_not_depend_on_the_display_language() {
        let conflict = serde_json::json!(WriteError::conflict("Sammanfattningen har ändrats."));
        assert_eq!(conflict.get("code"), Some(&serde_json::json!("conflict")));
        assert_eq!(conflict.get("recovery"), Some(&serde_json::json!("review")));
        let ambiguous = WriteError::unknown("Check storage.");
        assert_eq!(ambiguous.recovery, WriteRecovery::ReadBack);
        assert!(!ambiguous.unchanged);
        assert!(WriteError::rejected("Validation failed").unchanged);
        assert_ne!(ambiguous.reference, WriteError::missing().reference);
    }
}
