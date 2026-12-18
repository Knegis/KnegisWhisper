//! A live request is attached to a future recorder block, never to audio
//! already waiting in the provider queue. The recorder never waits for a
//! network response, an inference or a UI lock. Only the single consumer
//! confirms a change, after flushing both sources in the previous language.
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Change {
    /// Position on the mixed recording's 16 kHz sample clock.
    pub sample: u64,
    /// Empty selects automatic language detection.
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub revision: u32,
    pub current: String,
    pub since: u64,
    pub requested: Option<String>,
}

#[derive(Debug, Default)]
struct State {
    status: Snapshot,
    history: Vec<Change>,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    // Zero is never a request revision. Readers can copy a checkpoint without
    // either delaying the recorder or moving the switch to a later block.
    pending: AtomicU32,
}

#[derive(Clone, Debug, Default)]
pub struct Timeline(Arc<Shared>);

impl Timeline {
    /// Called once by the session owner, before exposing a running session.
    pub(crate) fn initialize(&self, language: Option<String>) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.history.is_empty() {
            let code = language.unwrap_or_default();
            state.status.current.clone_from(&code);
            state.history.push(Change {
                sample: 0,
                language: code,
            });
        }
    }

    pub fn request(&self, revision: u32, language: &str) -> Result<(), &'static str> {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.history.is_empty() {
            return Err("Live language changes are unavailable for this session.");
        }
        let status = &mut state.status;
        if status.revision != revision {
            return Err("The language changed in another window. Check the current language.");
        }
        if status.requested.is_some() {
            return Err("A language switch is already pending.");
        }
        if status.current != language {
            status.requested = Some(language.to_owned());
            status.revision = status.revision.saturating_add(1);
            self.0.pending.store(status.revision, Ordering::Release);
        }
        Ok(())
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .status
            .clone()
    }

    #[must_use]
    pub fn recorded(&self) -> (Snapshot, Vec<Change>) {
        let state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (state.status.clone(), state.history.clone())
    }
    #[must_use]
    pub fn history(&self) -> Vec<Change> {
        self.0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .history
            .clone()
    }

    /// A full queue leaves the request pending for the next accepted block.
    pub(crate) fn pending(&self) -> Option<u32> {
        let revision = self.0.pending.load(Ordering::Acquire);
        (revision != 0).then_some(revision)
    }

    pub(crate) fn requested(&self, revision: u32) -> Option<String> {
        let status = self.snapshot();
        status.requested.filter(|_| status.revision == revision)
    }

    pub(crate) fn applied(&self, revision: u32, sample: u64) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.status.revision != revision {
            return;
        }
        if let Some(language) = state.status.requested.take() {
            state.status.current.clone_from(&language);
            state.status.revision = state.status.revision.saturating_add(1);
            state.status.since = sample;
            state.history.push(Change { language, sample });
            self.0.pending.store(0, Ordering::Release);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn current_is_distinct_from_requested_and_delayed_windows_cannot_overwrite_it() {
        let line = Timeline::default();
        assert!(line.request(0, "sv").is_err());
        line.initialize(Some("sv".into()));
        line.request(0, "en").unwrap();
        assert_eq!(line.snapshot().current, "sv");
        let revision = line.pending().unwrap();
        assert!(line.request(revision, "fi").is_err());
        line.applied(revision, 16000);
        line.applied(revision, 32000);
        assert_eq!(line.pending(), None);
        assert_eq!(line.snapshot().since, 16000);
        assert_eq!(line.history().len(), 2);
        assert!(line.request(0, "fi").is_err());
        line.request(line.snapshot().revision, "").unwrap();
        assert_eq!(line.snapshot().requested.as_deref(), Some(""));
        let _held = line.0.state.lock().unwrap();
        assert_eq!(line.pending(), Some(3));
    }
}
