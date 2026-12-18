//! A profile-wide choice shared by HTTP, live WebSockets and background jobs.
//! Clients hold a read permit from route resolution to the last possible send.
//! Changing destinations is non-blocking and exclusive. A successful response
//! can never claim "local only" with an older cloud operation still running.

use crate::PolicyError;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::{OwnedRwLockReadGuard, RwLock, RwLockWriteGuard};

#[derive(Debug, Clone, Default)]
pub struct ProcessingPolicy {
    local_only: Arc<AtomicBool>,
    requests: Arc<RwLock<()>>,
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
