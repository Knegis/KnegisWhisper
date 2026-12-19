//! A profile-wide choice shared by HTTP, live WebSockets and background jobs.
//! Clients hold a read permit from route resolution to the last possible send.
//! Only a privacy switch excludes all workflows. A successful response
//! can never claim "local only" with an older cloud operation still running.

use crate::PolicyError;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedRwLockReadGuard, RwLock, RwLockWriteGuard};

#[derive(Debug, Clone, Default)]
pub struct ProcessingPolicy {
    local_only: Arc<AtomicBool>,
    requests: Arc<RwLock<()>>,
    dictation: Arc<Mutex<()>>,
    summaries: Arc<Mutex<()>>,
}

impl ProcessingPolicy {
    #[must_use]
    pub fn local_only(&self) -> bool {
        self.local_only.load(Ordering::Acquire)
    }

    pub fn ensure(&self, on_device: bool) -> Result<(), PolicyError> {
        if !on_device && self.local_only() {
            return Err(PolicyError::LocalOnly);
        }
        Ok(())
    }

    pub fn enter(&self, on_device: bool) -> Result<OwnedRwLockReadGuard<()>, PolicyError> {
        let permit = Arc::clone(&self.requests)
            .try_read_owned()
            .map_err(|_| PolicyError::ProcessingBusy)?;
        self.ensure(on_device)?;
        Ok(permit)
    }

    /// A background job must not become a permanent failure because the
    /// short Local only transaction won the race. Check *after* waiting.
    /// Writers only try_write, so waiting never queues a writer behind a job
    /// that already has a read permit and is about to make its next request.
    pub async fn enter_when_ready(
        &self,
        on_device: bool,
    ) -> Result<OwnedRwLockReadGuard<()>, PolicyError> {
        let permit = Arc::clone(&self.requests).read_owned().await;
        self.ensure(on_device)?;
        Ok(permit)
    }

    fn configure(&self, gate: &Arc<Mutex<()>>) -> Result<DestinationChange, PolicyError> {
        Ok(DestinationChange {
            _request: self.enter(true)?,
            _workflow: Arc::clone(gate)
                .try_lock_owned()
                .map_err(|_| PolicyError::ProcessingBusy)?,
        })
    }

    pub fn dictation_settings(&self) -> Result<DestinationChange, PolicyError> {
        self.configure(&self.dictation)
    }

    pub fn summary_settings(&self) -> Result<DestinationChange, PolicyError> {
        self.configure(&self.summaries)
    }

    pub fn change(&self) -> Result<ProcessingChange<'_>, PolicyError> {
        Ok(ProcessingChange {
            _guard: self
                .requests
                .try_write()
                .map_err(|_| PolicyError::ProcessingBusy)?,
            local_only: &self.local_only,
        })
    }
}

/// Keep route changes and starts of the same workflow in order. Other
/// workflows may continue using their already approved settings.
#[derive(Debug)]
pub struct DestinationChange {
    _request: OwnedRwLockReadGuard<()>,
    _workflow: OwnedMutexGuard<()>,
}

/// Persist new routes first. Dropping on a database error preserves the old rule.
#[derive(Debug)]
pub struct ProcessingChange<'a> {
    _guard: RwLockWriteGuard<'a, ()>,
    local_only: &'a AtomicBool,
}

impl ProcessingChange<'_> {
    pub fn commit(self, local_only: bool) {
        self.local_only.store(local_only, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NetworkPolicy, RequestPurpose};
    type TestResult = Result<(), PolicyError>;

    #[tokio::test]
    async fn a_model_change_does_not_fail_unrelated_work_and_privacy_is_rechecked() -> TestResult {
        let policy = ProcessingPolicy::default();
        let recording = policy.enter(false)?;
        let loading = policy.dictation_settings()?;
        let enqueue = policy.summary_settings()?;
        assert!(policy.dictation_settings().is_err());
        assert!(policy.summary_settings().is_err());
        drop(policy.enter(false)?);
        assert!(policy.change().is_err());
        drop((recording, loading, enqueue));

        let transition = policy.change()?;
        let request = policy.enter_when_ready(false);
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => return Err(PolicyError::ProcessingBusy),
            () = std::future::ready(()) => {}
        }
        transition.commit(true);
        assert!(matches!(request.await, Err(PolicyError::LocalOnly)));
        drop(policy.enter_when_ready(true).await?);
        Ok(())
    }

    #[test]
    fn privacy_changes_and_requests_are_mutually_exclusive_across_clones() -> TestResult {
        let original = ProcessingPolicy::default();
        let other = original.clone();
        let request = original.enter(false)?;
        assert!(matches!(other.change(), Err(PolicyError::ProcessingBusy)));
        drop(request);
        let change = other.change()?;
        assert!(matches!(
            original.enter(false),
            Err(PolicyError::ProcessingBusy)
        ));
        drop(change);
        assert!(!original.local_only());
        other.change()?.commit(true);
        assert!(matches!(original.enter(false), Err(PolicyError::LocalOnly)));
        drop(original.enter(true)?);
        Ok(())
    }

    #[tokio::test]
    async fn local_only_rejects_lan_and_remote_processing_but_allows_model_downloads() -> TestResult
    {
        use RequestPurpose::{
            ExplicitlyConfiguredSelfHostedEndpoint as Hosted, UserConfiguredAiProvider as Text,
            UserConfiguredTranscriptionProvider as Audio, UserTriggeredModelDownload as Download,
        };
        let policy = NetworkPolicy::new()?;
        policy.processing().change()?.commit(true);
        let remote = "https://example.org/api";
        for purpose in [Text, Audio, Hosted] {
            assert!(matches!(
                policy.post(purpose, remote),
                Err(PolicyError::LocalOnly)
            ));
        }
        for host in ["192.168.10.8", "10.0.0.1", "172.16.0.1"] {
            assert!(matches!(
                policy.post(Hosted, &format!("http://{host}/")),
                Err(PolicyError::LocalOnly)
            ));
        }
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            let _builder = policy.post(Hosted, &format!("http://{host}/"))?;
        }
        let _builder = policy.get(Download, remote)?;
        Ok(())
    }
}
