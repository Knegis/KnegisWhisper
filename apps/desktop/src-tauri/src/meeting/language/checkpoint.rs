//! A language switch must be replayable after the process ends. A single
//! writer coalesces updates away from the recorder. Only a completed temporary
//! file is renamed, and the writer is joined before final save or discard.
use super::{limitation, Client};
use crate::meeting::{correction, draft, MeetingShell};
use kw_meeting_core::language::{Change, Timeline};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::watch;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::meeting) struct Saved {
    pub(in crate::meeting) model: String,
    pub(in crate::meeting) changes: Vec<Change>,
    pub(in crate::meeting) requested: Option<String>,
}

impl Saved {
    fn valid(&self) -> bool {
        let supported = |code: &str| code.is_empty() || correction::supports(&self.model, code);
        limitation(Client::LocalWindow, Some(&self.model)).is_none()
            && self
                .changes
                .first()
                .is_some_and(|change| change.sample == 0)
            && self
                .changes
                .windows(2)
                .all(|pair| matches!(pair,[a,b] if a.sample<b.sample && a.language!=b.language))
            && self
                .changes
                .iter()
                .all(|change| supported(&change.language))
            && self.requested.as_deref().is_none_or(supported)
    }
}

/// Ignore malformed or obsolete data. The WAV and notes can still be recovered.
pub(in crate::meeting) fn load(recording: &Path) -> Result<Option<Saved>, ()> {
    let path = recording.with_extension("languages.json");
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() && meta.len() <= 1024 * 1024 => {}
        _ => return Err(()),
    }
    let file = kw_security::private_directory::open_local_input(&path).map_err(|_| ())?;
    let saved: Saved = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|_| ())?;
    saved.valid().then_some(Some(saved)).ok_or(())
}

// A Windows reader can briefly deny replacement of the earlier snapshot.
// Retry the same synced temporary file without stalling either audio input.
async fn persist(mut file: tempfile::NamedTempFile, path: &Path) -> bool {
    for delay_ms in [10, 30, 90] {
        match file.persist(path) {
            Ok(_) => return true,
            Err(error)
                if error.error.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(error.error.raw_os_error(), Some(32 | 33)) =>
            {
                file = error.file;
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            Err(_) => return false,
        }
    }
    file.persist(path).is_ok()
}

pub(super) struct Writer {
    pub(super) signal: watch::Sender<bool>,
    pub(super) failed: Arc<AtomicBool>,
    worker: tokio::task::JoinHandle<()>,
}
impl Writer {
    pub(super) fn start(
        recording: &Path,
        model: String,
        line: Timeline,
        shell: Arc<dyn MeetingShell>,
    ) -> Self {
        let failed = Arc::new(AtomicBool::new(false));
        let failure = failed.clone();
        let path = recording.with_extension("languages.json");
        let (signal, mut changes) = watch::channel(false);
        let worker = tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let last = *changes.borrow_and_update();
                let (status, history) = line.recorded();
                if status.revision > 0 || !status.current.is_empty() {
                    let saved = Saved {
                        model: model.clone(),
                        changes: history,
                        requested: status.requested,
                    };
                    let target = path.clone();
                    let prepared = tokio::task::spawn_blocking(move || {
                        let bytes = serde_json::to_vec(&saved).ok()?;
                        if !saved.valid() || bytes.len() > 1024 * 1024 {
                            return None;
                        }
                        draft::prepare_sidecar(&target, &bytes).ok()
                    })
                    .await
                    .ok()
                    .flatten();
                    let error = match prepared {
                        Some(file) => !persist(file, &path).await,
                        None => true,
                    };
                    if error != failure.swap(error, Ordering::Relaxed) {
                        if error {
                            tracing::warn!("could not save the live language timeline");
                        }
                        shell.plan_changed();
                    }
                }
                if last {
                    break;
                }
            }
        });
        signal.send_replace(false);
        Self {
            signal,
            failed,
            worker,
        }
    }
    pub(super) async fn finish(mut self) {
        self.signal.send_replace(true);
        match tokio::time::timeout(std::time::Duration::from_secs(2), &mut self.worker).await {
            Ok(Ok(())) => {}
            _ => {
                self.worker.abort();
                tracing::warn!("language timeline was not confirmed before finalisation");
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[tokio::test]
    async fn a_brief_reader_does_not_cost_the_last_language_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.languages.json");
        std::fs::write(&path, "previous").unwrap();
        let locked = kw_security::private_directory::open_local_input(&path).unwrap();
        let file = draft::prepare_sidecar(&path, b"applied").unwrap();
        let (written, ()) = tokio::join!(biased;persist(file,&path),async {drop(locked);});
        assert!(written);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "applied");
    }
    #[test]
    fn only_a_bounded_chronological_verified_timeline_can_choose_a_model_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("test.wav");
        let checkpoint = recording.with_extension("languages.json");
        assert!(load(&recording).unwrap().is_none());
        let valid = Saved {
            model: "base".into(),
            changes: vec![
                Change {
                    sample: 0,
                    language: "sv".into(),
                },
                Change {
                    sample: 16_000,
                    language: "en".into(),
                },
            ],
            requested: Some("de".into()),
        };
        let put = |saved: &Saved| {
            std::fs::write(&checkpoint, serde_json::to_vec(saved).unwrap()).unwrap()
        };
        put(&valid);
        let got = load(&recording).unwrap().unwrap();
        assert_eq!(got.changes, valid.changes);
        assert_eq!(got.requested.as_deref(), Some("de"));
        for bad in [
            Saved {
                model: "../unknown".into(),
                ..valid.clone()
            },
            Saved {
                requested: Some("unknown".into()),
                ..valid.clone()
            },
            Saved {
                changes: vec![],
                ..valid.clone()
            },
            Saved {
                changes: vec![
                    Change {
                        sample: 0,
                        language: "sv".into(),
                    },
                    Change {
                        sample: 0,
                        language: "en".into(),
                    },
                ],
                ..valid.clone()
            },
            Saved {
                changes: vec![Change {
                    sample: 1,
                    language: "en".into(),
                }],
                ..valid
            },
        ] {
            put(&bad);
            assert!(load(&recording).is_err());
        }
        std::fs::write(&checkpoint, "{").unwrap();
        assert!(load(&recording).is_err());
        std::fs::write(&checkpoint, vec![b' '; 1024 * 1024 + 1]).unwrap();
        assert!(load(&recording).is_err());
    }
}
