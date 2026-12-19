//! What the runtime harness replaces, and nothing else may.
//!
//! The application leaves every one of these `None` and gets exactly the code
//! that ran before they existed: the recording directory read at each use, the
//! real captures, [`super::MeetingRuntime::provider`] and the local engine.
//! The harness (`runtime_harness.rs`) supplies its own, so the runtime's
//! lifecycle, pump, save policy, SQL, file paths and recovery scanner run as
//! they do for a person, with the hardware, the providers and the minutes-long
//! whole-recording pass under a test's control.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kw_meeting_core::{Client, TranscriptEvent};
use tokio::sync::mpsc;

use super::notes::WholePass;
use super::recorder::PendingRecorder;
use super::ProviderBuild;

/// Starts the recorder thread: `spawn_recorder`'s signature.
pub(super) trait OpenRecorder: Send + Sync {
    fn open(
        &self,
        path: PathBuf,
        system: bool,
        microphone: Option<String>,
        permit: kw_audio_core::CapturePermit,
        resumable: bool,
    ) -> Result<PendingRecorder, String>;
}

/// Builds the live provider, at the boundary `MeetingRuntime::provider` has:
/// fallible, given the events channel, and returning the leases with it.
#[async_trait::async_trait]
pub(super) trait BuildProvider: Send + Sync {
    async fn build(
        &self,
        client: Client,
        events: mpsc::UnboundedSender<TranscriptEvent>,
    ) -> Result<ProviderBuild, String>;
}

/// Transcribes a finished recording in one pass: `transcribe_whole`'s answer.
#[async_trait::async_trait]
pub(super) trait TranscribeWhole: Send + Sync {
    async fn transcribe(
        &self,
        path: &Path,
        chosen_model: Option<&str>,
        changes: &[kw_meeting_core::language::Change],
    ) -> Result<Option<WholePass>, String>;
}

/// The replacements, all `None` in the application.
#[derive(Default)]
pub(super) struct Seams {
    pub(super) incidents: crate::diagnostics::Incidents,
    /// Where recordings are written and looked for. `None` reads
    /// `crate::recordings::recording_dir()` at each use, as before.
    pub(super) recording_root: Option<PathBuf>,
    pub(super) recorder: Option<Arc<dyn OpenRecorder>>,
    pub(super) provider: Option<Arc<dyn BuildProvider>>,
    pub(super) whole_pass: Option<Arc<dyn TranscribeWhole>>,
}

impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seams")
            .field("recording_root", &self.recording_root)
            .field("recorder", &self.recorder.is_some())
            .field("provider", &self.provider.is_some())
            .field("whole_pass", &self.whole_pass.is_some())
            .finish()
    }
}
