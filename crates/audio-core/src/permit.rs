//! A recording owns one permit shared by both device callbacks. The watchdog
//! can stop admission even when the recorder thread is busy inside a driver.
//! Expiry is irreversible. Neither a late Ready nor a late heartbeat can
//! restart a recording after a gap.
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const PREPARING: u64 = 0;
const CLOSED: u64 = 1;

#[derive(Clone, Debug)]
pub struct CapturePermit(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    origin: Instant,
    expires: AtomicU64,
}

impl Default for CapturePermit {
    fn default() -> Self {
        Self(Arc::new(Inner {
            origin: Instant::now(),
            expires: AtomicU64::new(PREPARING),
        }))
    }
}

impl CapturePermit {
    fn now(&self) -> u64 {
        Self::nanos(self.0.origin.elapsed()).saturating_add(2)
    }

    fn nanos(value: Duration) -> u64 {
        u64::try_from(value.as_nanos()).unwrap_or(u64::MAX)
    }

    /// The caller validates the session, indicator and access before this
    /// one-use transition. Pass a finite duration for meeting capture.
    #[must_use]
    pub fn grant(&self, lifetime: Duration) -> bool {
        !lifetime.is_zero()
            && self
                .0
                .expires
                .compare_exchange(
                    PREPARING,
                    self.now().saturating_add(Self::nanos(lifetime)),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
    }

    #[must_use]
    pub fn accepting(&self) -> bool {
        let expiry = self.0.expires.load(Ordering::Acquire);
        expiry > CLOSED && self.now() < expiry
    }

    /// A late heartbeat cannot revive an expired lease. Check expiry inside
    /// the CAS loop so a racing Stop always wins.
    #[must_use]
    #[allow(deprecated)] // fetch_update is the available spelling on our Rust 1.90 minimum.
    pub fn renew(&self, lifetime: Duration) -> bool {
        !lifetime.is_zero()
            && self
                .0
                .expires
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |expiry| {
                    let now = self.now();
                    (expiry > now).then(|| now.saturating_add(Self::nanos(lifetime)))
                })
                .is_ok()
    }

    pub fn close(&self) {
        self.0.expires.store(CLOSED, Ordering::Release);
    }

    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.0.expires.load(Ordering::Acquire) == CLOSED
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PERIOD: Duration = Duration::from_secs(2);

    #[test]
    fn only_a_current_grant_accepts_samples() {
        let mic = CapturePermit::default();
        let system = mic.clone();
        assert!(!mic.accepting() && !system.renew(PERIOD));
        assert!(mic.grant(PERIOD));
        assert!(!system.grant(PERIOD));
        assert!(system.accepting() && system.renew(PERIOD));
        mic.close();
        assert!(system.cancelled());
        assert!(!system.accepting() && !system.grant(PERIOD) && !system.renew(PERIOD));
    }

    #[test]
    fn a_missed_heartbeat_or_early_stop_is_final() {
        let permit = CapturePermit::default();
        assert!(permit.grant(PERIOD));
        permit.0.expires.store(2, Ordering::Release);
        assert!(!permit.accepting() && !permit.renew(PERIOD) && !permit.grant(PERIOD));
        let stopped = CapturePermit::default();
        stopped.close();
        assert!(!stopped.grant(PERIOD));
    }
}
