//! Whether a capture device has stopped delivering for good (KNEG-708).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Set by a stream's error callback, read by whoever takes its audio.
///
/// The callback has nowhere to return an error to, and what was captured
/// before it is still worth keeping, so the capture goes on and answers this
/// when it is asked.
#[derive(Debug, Clone, Default)]
pub(crate) struct DeviceLost(Arc<AtomicBool>);

impl DeviceLost {
    pub(crate) fn report(&self, source: &'static str, error: &cpal::StreamError) {
        tracing::error!(source, %error, "audio stream error");
        if ends_stream(error) {
            self.set();
        }
    }

    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Whether nothing more will come after `error`.
///
/// On Windows cpal's capture thread returns at its first error, whatever it
/// was. ALSA and `CoreAudio` go on after some, so there only a missing device
/// counts.
const fn ends_stream(error: &cpal::StreamError) -> bool {
    cfg!(target_os = "windows") || matches!(error, cpal::StreamError::DeviceNotAvailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_device_is_lost_for_every_holder() {
        let lost = DeviceLost::default();
        let callback = lost.clone();
        assert!(!lost.get());
        callback.report("microphone", &cpal::StreamError::DeviceNotAvailable);
        assert!(lost.get());
    }

    #[test]
    fn another_error_ends_the_stream_only_where_the_thread_returns() {
        let lost = DeviceLost::default();
        let error = cpal::StreamError::BackendSpecific {
            err: cpal::BackendSpecificError {
                description: "underrun".to_owned(),
            },
        };
        lost.report("microphone", &error);
        assert_eq!(lost.get(), cfg!(target_os = "windows"));
    }
}
