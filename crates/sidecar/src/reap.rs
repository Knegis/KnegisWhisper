//! Old PID files are diagnostic bookkeeping. The operating system enforces
//! the lifetime of managed children. A record on disk cannot establish an
//! unrelated process's identity or authorize a signal.

use crate::pid::PidStore;

/// Clear the named application's record without querying the PID, reading
/// command-line arguments, or opening a process handle.
pub fn discard_stale_record(store: &PidStore, sidecar: &str) {
    if store.clear(sidecar).is_err() {
        tracing::warn!(sidecar, "could not clear the previous model server record");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn previous_records_are_discarded_without_interpreting_their_contents() {
        let temp = tempfile::tempdir().unwrap();
        let store = crate::PidStore::new(temp.path());
        std::fs::create_dir(store.dir()).unwrap();
        let file = store.dir().join("whisper.pid");
        std::fs::write(&file, b"legacy or incomplete diagnostic data").unwrap();
        super::discard_stale_record(&store, "whisper");
        assert!(!file.exists());
    }
}
