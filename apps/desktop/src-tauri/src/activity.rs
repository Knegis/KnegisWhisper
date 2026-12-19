//! The dashboard observes existing work. Reading Activity never starts or
//! resumes anything, requests a credential, or touches a recording.
use crate::{
    meeting::{finalisation::FinalisationUpdate, MeetingRuntime, MeetingState},
    state::AppState,
};
use kw_notes_core::activity::ActivityRecord;
use kw_storage::{activity, Db};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Manager, Runtime, State};
use ts_rs::TS;

#[derive(Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySnapshot {
    records: Vec<ActivityRecord>,
    meeting: MeetingState,
    finalisation: FinalisationUpdate,
}

#[tauri::command]
pub async fn activity_snapshot(
    state: State<'_, AppState>,
    meeting: State<'_, Arc<MeetingRuntime>>,
) -> Result<ActivitySnapshot, String> {
    let mut records = kw_notes_core::activity::list(state.db().pool())
        .await
        .map_err(|_| "Could not read Activity. Try refreshing.".to_owned())?;
    state.downloads.overlay(&mut records);
    Ok(ActivitySnapshot {
        records,
        meeting: meeting.state().await,
        finalisation: meeting.finalisation_update().await,
    })
}

struct Progress {
    phase: &'static str,
    bytes: Option<i64>,
    total: Option<i64>,
}

/// Bytes refer to the current file, never to the entire installation. Keep
/// hot updates out of SQLite. The durable receipt is enough after a restart.
#[derive(Clone, Default)]
pub(crate) struct DownloadProgress(Arc<Mutex<HashMap<String, Progress>>>);

impl DownloadProgress {
    fn overlay(&self, records: &mut [ActivityRecord]) {
        let Ok(current) = self.0.lock() else { return };
        for row in records.iter_mut().filter(|row| {
            row.kind == kw_notes_core::activity::ActivityKind::Download && row.stage == "running"
        }) {
            if let Some(p) = current.get(&row.operation) {
                row.stage = p.phase.to_owned();
                row.completed = p.bytes;
                row.total = p.total;
            }
        }
    }
}

/// Begin only after resolving an id against the trusted catalog.
pub(crate) struct Download {
    incidents: crate::diagnostics::Incidents,
    db: Db,
    progress: DownloadProgress,
    id: String,
    finished: bool,
}

impl Download {
    pub(crate) async fn begin<R: Runtime>(
        app: &AppHandle<R>,
        kind: &str,
        asset: &str,
    ) -> Result<Self, String> {
        Self::claim(&app.state::<AppState>(), kind, asset).await
    }

    async fn claim(state: &AppState, kind: &str, asset: &str) -> Result<Self, String> {
        let download = Self {
            incidents: state.incidents.clone(),
            db: state.db().clone(),
            progress: state.downloads.clone(),
            id: uuid::Uuid::new_v4().to_string(),
            finished: false,
        };
        if !activity::begin_download(download.db.pool(), kind, asset, &download.id)
            .await
            .map_err(|_| "Could not save download status. Try again.".to_owned())?
        {
            return Err("This download is already running. See Activity for progress.".into());
        }
        Ok(download)
    }

    fn set(&self, phase: &'static str, bytes: Option<i64>, total: Option<i64>) {
        if let Ok(mut meter) = self.progress.0.lock() {
            meter.insert(
                self.id.clone(),
                Progress {
                    phase,
                    bytes,
                    total,
                },
            );
        }
    }

    pub(crate) fn phase(&self, phase: &'static str) {
        self.set(phase, None, None);
    }

    pub(crate) fn bytes(&self, written: u64, total: Option<u64>) {
        self.set(
            "downloading",
            written.try_into().ok(),
            total.and_then(|n| n.try_into().ok()),
        );
    }

    pub(crate) fn speech(&self, progress: &crate::local_model::InstallProgress) {
        use crate::local_model::InstallProgress as P;
        match progress {
            P::Server { written, total } | P::Model { written, total, .. } => {
                self.bytes(*written, *total)
            }
            P::Verifying => self.phase("verifying"),
            P::Extracting => self.phase("extracting"),
            P::Done { .. } => self.phase("finishing"),
        }
    }

    // The text installer emits exact whole-byte counters as JS numbers.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn text(&self, progress: &crate::local_llm::LocalLlmProgress) {
        use crate::local_llm::LocalLlmProgress as P;
        match progress {
            P::Server { written, total }
            | P::Model { written, total, .. }
            | P::Draft { written, total, .. } => self.set(
                "downloading",
                Some(*written as i64),
                total.map(|n| n as i64),
            ),
            P::Verifying { .. } => self.phase("verifying"),
            P::Extracting => self.phase("extracting"),
            P::Done { .. } => self.phase("finishing"),
            P::StoppedWhenIdle => {}
        }
    }

    pub(crate) async fn finish<T>(mut self, result: Result<T, String>) -> Result<T, String> {
        self.finished = activity::finish_download(self.db.pool(), &self.id, result.is_ok())
            .await
            .is_ok();
        if !self.finished {
            tracing::warn!("download status could not be saved, retrying receipt");
            self.retry_finish(result.is_ok());
            self.finished = true;
        }
        result.map_err(|message| self.incidents.install(&self.id, &message))
    }

    fn retry_finish(&self, success: bool) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let (db, id) = (self.db.clone(), self.id.clone());
            handle.spawn(async move {
                if activity::finish_download(db.pool(), &id, success)
                    .await
                    .is_err()
                {
                    tracing::warn!("could not close download receipt");
                }
            });
        }
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if let Ok(mut meter) = self.progress.0.lock() {
            meter.remove(&self.id);
        }
        // Tasks cancelled mid-download also release their claim. An abrupt
        // process exit is reconciled at startup before any commands run.
        if !self.finished {
            self.retry_finish(false);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_a_current_receipt_gets_bytes_and_aborted_commands_release_the_asset() {
        let state = AppState::in_memory().await.unwrap();
        let db = state.db().pool();
        let receipt = Download::claim(&state, "speech", "test").await.unwrap();
        assert!(Download::claim(&state, "speech", "test").await.is_err());
        receipt.bytes(19, Some(41));
        let mut rows = kw_notes_core::activity::list(db).await.unwrap();
        state.downloads.overlay(&mut rows);
        assert_eq!(
            (rows.first().unwrap().completed, rows.first().unwrap().total),
            (Some(19), Some(41))
        );
        receipt.phase("verifying");
        let mut rows = kw_notes_core::activity::list(db).await.unwrap();
        state.downloads.overlay(&mut rows);
        assert_eq!(rows.first().unwrap().stage, "verifying");
        assert_eq!(rows.first().unwrap().completed, None);
        drop(receipt);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while kw_notes_core::activity::list(db)
                .await
                .unwrap()
                .first()
                .unwrap()
                .stage
                != "failed"
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let retry = Download::claim(&state, "speech", "test").await.unwrap();
        let failed_id = retry.id.clone();
        let error = retry
            .finish::<()>(Err("SENTINEL_TOKEN".into()))
            .await
            .unwrap_err();
        assert!(error.contains("KW-MDL-01"));
        let reports = serde_json::to_string(&state.incidents.recent()).unwrap();
        assert!(reports.contains(&failed_id.replace('-', "")) && !reports.contains("SENTINEL"));
        let retry = Download::claim(&state, "speech", "test").await.unwrap();
        assert_ne!(retry.id, failed_id);
        retry.finish(Ok(())).await.unwrap();
        let mut rows = kw_notes_core::activity::list(db).await.unwrap();
        state.downloads.overlay(&mut rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.first().unwrap().stage, "succeeded");
        assert!(state.downloads.0.lock().unwrap().is_empty());
    }
}
