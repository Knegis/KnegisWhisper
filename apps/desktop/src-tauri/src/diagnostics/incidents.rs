//! Support references are per profile and volatile. Only fixed advice and a
//! generated operation ID cross this boundary, never a Display error, path,
//! clipboard format, provider response, credential or content value.
use kw_app_core::dictation::{DictationError, Outcome, SessionState};
use kw_notes_core::write_error::{WriteCode, WriteError};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use ts_rs::TS;
use uuid::Uuid;

const LIMIT: usize = 8;

#[derive(Clone, Debug, Serialize, TS)]
pub struct Incident {
    code: &'static str,
    reference: String,
    problem: &'static str,
    action: &'static str,
}

#[derive(Copy, Clone)]
pub(crate) enum Issue {
    Microphone,
    Capture,
    Destination,
    Provider,
    InsertHistory,
    InsertMemory,
    Install,
    MeetingProvider,
    Devices,
    MeetingSave,
    RecoveryList,
    Recovery,
    Write(WriteCode),
}

impl Issue {
    const fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Microphone => ("KW-MIC-01","Dictation could not start the microphone. No speech was sent.",
                "Check microphone access in system settings, select an available input and run the microphone check before trying again."),
            Self::Capture => ("KW-MIC-02","Dictation could not finish capturing audio. No transcript is available.",
                "Reconnect the microphone, check the selected input and try a short dictation."),
            Self::Destination => ("KW-ASR-01","Dictation could not use the selected speech service. Recording did not start.",
                "Check the speech selection in Settings. For local dictation, finish installing and starting a speech model. Then try again."),
            Self::Provider => ("KW-ASR-02","The speech service could not transcribe this dictation. There is no transcript to paste.",
                "Check the speech service in Settings. For cloud processing, check connectivity and credentials, or select an installed local model. Then choose Try again in the main window. The recording is kept until you do, discard it or quit."),
            Self::InsertHistory => ("KW-INS-01","Automatic insertion failed. The transcript was saved in Dictation history.",
                "Check the destination for partial text. Open Dictation history to copy the missing text."),
            Self::InsertMemory => ("KW-INS-02","Automatic insertion failed. The transcript was kept in this session until dismissal.",
                "Check for partial text. Copy from Dictation recovery before quitting. If the clipboard is busy, show the transcript and select the text."),
            Self::Install => ("KW-MDL-01","A model or tool did not finish installing. Existing notes are unaffected.",
                "Check free space and connectivity. Open Activity to review the download, then retry from the original setup screen."),
            Self::MeetingProvider => ("KW-MTG-01","Live transcription could not start. Meeting audio capture did not begin.",
                "Check the provider and language in Meetings. For offline recording, choose a supported installed local model and retry."),
            Self::Devices => ("KW-MTG-02","The recorder could not start. A complete recording is unavailable.",
                "Check microphone permissions, input selection and free disk space. Look in Meetings for any retained audio before trying again."),
            Self::MeetingSave => ("KW-MTG-03","Recording stopped. Saving the final note could not be confirmed.",
                "Copy any pending draft before quitting. Check Notes and Activity, free up space and recover any remaining recording from Meetings."),
            Self::RecoveryList => ("KW-REC-01","The list of interrupted meetings could not be read. An empty list cannot be confirmed.",
                "Check storage access and refresh Meetings. Leave the recording files in place."),
            Self::Recovery => ("KW-REC-02","Recovery could not confirm a saved note. The app did not request deletion of the source.",
                "Check Notes and Activity before retrying. Check disk space and your speech model. Retry from Meetings if the recording is still listed."),
            Self::Write(WriteCode::Conflict) => ("KW-SAV-01","Another edit prevented this save. The newer version was left intact.",
                "Copy your draft before reloading. Review both versions before making another edit."),
            Self::Write(WriteCode::Missing) => ("KW-SAV-02","The note could not be found. This change was not saved.",
                "Copy your draft before leaving. Check Trash or paste it into a new note."),
            Self::Write(WriteCode::Trashed) => ("KW-SAV-03","The note is in Trash. This change was not saved.",
                "Copy your draft before leaving, restore the note and review the saved version."),
            Self::Write(WriteCode::Rejected) => ("KW-SAV-04","The edit was rejected. The saved version was left unchanged.",
                "Copy your draft. Review the message in the editor, correct the problem and retry."),
            Self::Write(WriteCode::UnknownCommit) => ("KW-SAV-05","The save could not be confirmed. The edit may already be on disk.",
                "Copy your draft before quitting. Check free disk space and retry in the editor to verify the saved version."),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Incidents(Arc<Mutex<VecDeque<Incident>>>);

impl Incidents {
    pub(crate) fn for_app(app: &tauri::AppHandle) -> Self {
        use tauri::Manager as _;
        app.try_state::<crate::state::AppState>()
            .map(|state| state.incidents.clone())
            .unwrap_or_default()
    }

    pub(crate) fn recent(&self) -> Vec<Incident> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    fn record(&self, issue: Issue, operation: Uuid) -> Incident {
        let (code, problem, action) = issue.describe();
        let reference = operation.simple().to_string();
        tracing::warn!(code,%reference,"Desktop operation needs attention");
        let entry = Incident {
            code,
            problem,
            action,
            reference,
        };
        let mut recent = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        recent.truncate(LIMIT - 1);
        recent.push_front(entry.clone());
        entry
    }

    pub(crate) fn write(&self, error: &WriteError) {
        if let Ok(id) = Uuid::parse_str(&error.reference) {
            self.record(Issue::Write(error.code), id);
        }
    }

    pub(crate) fn explain(&self, issue: Issue) -> String {
        let entry = self.record(issue, Uuid::new_v4());
        format!("{} {} {}", entry.problem, entry.action, entry.label())
    }

    /// Keep actionable local context in the immediate UI only. It is never
    /// part of the diagnostic payload or log line.
    pub(crate) fn annotate(&self, issue: Issue, message: &str) -> String {
        let entry = self.record(issue, Uuid::new_v4());
        if matches!(issue, Issue::InsertHistory | Issue::InsertMemory) {
            format!("{message} {}", entry.label())
        } else {
            format!("{message} {} {}", entry.action, entry.label())
        }
    }

    pub(crate) fn install(&self, operation: &str, message: &str) -> String {
        let id = Uuid::parse_str(operation).unwrap_or_else(|_| Uuid::new_v4());
        let entry = self.record(Issue::Install, id);
        format!("{message} {} {}", entry.action, entry.label())
    }

    pub(crate) fn start_dictation(&self, error: &DictationError) -> String {
        match error {
            DictationError::Microphone(_) => self.explain(Issue::Microphone),
            _ => error.to_string(),
        }
    }

    pub(crate) fn finish_dictation(&self, mut outcome: Outcome) -> Outcome {
        if let Outcome::Failed {
            at,
            history_id,
            message,
        } = &mut outcome
        {
            *message = match at {
                SessionState::Idle => return outcome,
                SessionState::Recording => self.explain(Issue::Capture),
                SessionState::Transcribing => self.explain(Issue::Provider),
                SessionState::Inserting => self.annotate(
                    if history_id.is_some() {
                        Issue::InsertHistory
                    } else {
                        Issue::InsertMemory
                    },
                    message,
                ),
            };
        }
        outcome
    }
}
impl Incident {
    fn label(&self) -> String {
        let short = self.reference.get(..10).unwrap_or_default();
        format!("({} / {short})", self.code)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    const PRIVATE: &str = "SENTINEL_KEY SENTINEL_RECORDING.wav SENTINEL_NOTE SENTINEL_TRANSCRIPT";

    #[test]
    fn failed_steps_select_actions_without_exporting_private_errors() {
        let log = Incidents::default();
        let err = log.start_dictation(&DictationError::Microphone(PRIVATE.into()));
        assert!(err.contains("KW-MIC-01") && err.contains("microphone check"));
        assert!(!err.contains("SENTINEL"));
        for (at, id, expected, action) in [
            (SessionState::Recording, None, "KW-MIC-02", "Reconnect"),
            (SessionState::Transcribing, None, "KW-ASR-02", "Try again"),
            (
                SessionState::Inserting,
                None,
                "KW-INS-02",
                "before quitting",
            ),
            (SessionState::Inserting, Some(12), "KW-INS-01", "history"),
        ] {
            let outcome = log.finish_dictation(Outcome::Failed {
                at,
                history_id: id,
                message: PRIVATE.into(),
            });
            let Outcome::Failed { message, .. } = outcome else {
                panic!()
            };
            assert!(message.contains(expected));
            let row = log.recent().remove(0);
            assert!(message.contains(&row.label()));
            assert!(row.action.contains(action));
            if at != SessionState::Inserting {
                assert!(!message.contains("SENTINEL"));
            }
        }
        let write = WriteError::unknown(PRIVATE);
        log.write(&write);
        let receipt = Uuid::new_v4();
        let message = log.install(&receipt.to_string(), PRIVATE);
        let reports = log.recent();
        assert_eq!(
            reports.first().unwrap().reference,
            receipt.simple().to_string()
        );
        assert!(message.contains(&reports.first().unwrap().label()));
        assert!(reports.iter().any(|r| r.code == "KW-SAV-05"
            && r.reference == write.reference
            && r.action.contains("verify")));
        let packet = serde_json::to_string(&reports).unwrap();
        assert!(!packet.contains("SENTINEL"));
    }

    #[test]
    fn bounded_volatile_log_keeps_separate_attempts_and_profiles_apart() {
        let log = Incidents::default();
        for _ in 0..=LIMIT {
            log.annotate(Issue::Recovery, PRIVATE);
        }
        let reports = log.recent();
        assert_eq!(reports.len(), LIMIT);
        assert_eq!(
            reports
                .iter()
                .map(|r| &r.reference)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            LIMIT
        );
        assert!(!serde_json::to_string(&reports)
            .unwrap()
            .contains("SENTINEL"));
        assert!(Incidents::default().recent().is_empty());
    }
}
