//! Bounds on realtime provider frames, and on the transcript that waits to be
//! shown live.
//!
//! What a meeting *retains* for its saved note is bounded separately, with the
//! same ceilings, in [`crate::utterances`]: a revision there replaces its
//! utterance's text, while the live stream forwards every revision, so the two
//! cannot share one count.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::{AudioSource, TranscriptEvent};

pub(crate) fn websocket_config() -> WebSocketConfig {
    WebSocketConfig {
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        max_message_size: Some(MAX_MESSAGE_BYTES),
        ..Default::default()
    }
}

// Provider responses are outside the application's trust boundary. Keep both
// individual allocations and session-long retention predictably bounded.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// The most transcript text, speaker labels included, that waits to be shown
/// live, and the most one session retains.
pub(crate) const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024 * 1024;
/// The most transcript events that wait to be shown live, and the most
/// utterances one session retains.
pub(crate) const MAX_TRANSCRIPT_EVENTS: usize = 10_000;

/// What a [`TranscriptBudget::reserve`] call decided.
///
/// A two-variant answer rather than a `bool`, because the caller has to do
/// something different for the *first* refusal of a run than for the rest of
/// it: one log line per stretch of refused transcript, not one per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reserved {
    /// There was room. Forward the event.
    Room,
    /// There was not. Do not forward it, and carry on reading.
    NoRoom {
        /// Whether this refusal began a new stretch for this capture.
        opens_a_stretch: bool,
    },
}

/// How much transcript may wait to be shown live.
///
/// The ceilings are deliberate: provider responses are outside the trust
/// boundary, and every forwarded event is cloned into an unbounded channel, so
/// what waits there has to be bounded by something other than the provider's
/// good behaviour. An event is charged when it is sent, and the charge is given
/// back when it is taken. A total for the whole session would end the captions
/// of any meeting that is long enough. Shared by both captures, because the
/// bound is on the session and not on a socket.
///
/// A refusal here is not a gap in the saved transcript, which
/// [`crate::utterances`] keeps under its own ceilings. It is counted there for
/// the debug line.
#[derive(Debug, Default)]
pub(crate) struct TranscriptBudget {
    bytes: AtomicUsize,
    events: AtomicUsize,
    /// Whether each capture was refused since everything was last taken, so the
    /// warning is logged once per stretch.
    ///
    /// One flag per capture rather than one for the session, so the log names
    /// both when both are refused.
    mic_dropping: AtomicBool,
    system_dropping: AtomicBool,
}

/// What one event is charged, in bytes.
fn charge(event: &TranscriptEvent) -> usize {
    event
        .text
        .len()
        .saturating_add(event.speaker.as_ref().map_or(0, String::len))
}

impl TranscriptBudget {
    /// Charge `event`, if there is room for it.
    pub(crate) fn admit(&self, event: &TranscriptEvent) -> bool {
        match self.reserve(event.source, charge(event)) {
            Reserved::Room => true,
            Reserved::NoRoom { opens_a_stretch } => {
                if opens_a_stretch {
                    tracing::warn!(source = ?event.source, "the live meeting transcript limit was reached");
                }
                false
            }
        }
    }

    /// Give back what `event` was charged, now that it was taken.
    pub(crate) fn release(&self, event: &TranscriptEvent) {
        self.bytes.fetch_sub(charge(event), Ordering::Relaxed);
        if self.events.fetch_sub(1, Ordering::Relaxed) == 1 {
            // Nothing waits any more, so the next refusal is a new stretch.
            // Not already at the next admission: a stream that stays full
            // admits one event for each one taken, and would log every time.
            self.mic_dropping.store(false, Ordering::Relaxed);
            self.system_dropping.store(false, Ordering::Relaxed);
        }
    }

    /// Which capture's dropping flag this is.
    const fn dropping(&self, source: AudioSource) -> &AtomicBool {
        match source {
            AudioSource::Mic => &self.mic_dropping,
            AudioSource::System => &self.system_dropping,
        }
    }

    /// Take `bytes` for one transcript event from `source`.
    ///
    /// Note that a refusal is not final. A short event can still fit after a
    /// long one was turned away, and every event taken makes room -- which is
    /// why refusals are logged per run rather than once.
    ///
    /// `fetch_update` is deprecated from Rust 1.99 in favour of `try_update`,
    /// which is unstable on 1.90, the workspace's `rust-version`. The allow
    /// goes once that floor reaches the release that stabilized it (KNEG-393).
    #[allow(deprecated)]
    fn reserve(&self, source: AudioSource, bytes: usize) -> Reserved {
        if self
            .bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= MAX_TRANSCRIPT_BYTES)
            })
            .is_err()
        {
            return self.refuse(source);
        }

        if self
            .events
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(1)
                    .filter(|total| *total <= MAX_TRANSCRIPT_EVENTS)
            })
            .is_err()
        {
            self.bytes.fetch_sub(bytes, Ordering::Relaxed);
            return self.refuse(source);
        }

        Reserved::Room
    }

    /// Mark `source` as refused, saying whether that began a stretch.
    fn refuse(&self, source: AudioSource) -> Reserved {
        let opens_a_stretch = !self.dropping(source).swap(true, Ordering::Relaxed);
        Reserved::NoRoom { opens_a_stretch }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_frame_is_limited_before_it_is_decoded() {
        // The other half, admission before live forwarding, is behaviour in
        // `crate::live`, tested there.
        let config = websocket_config();
        assert_eq!(config.max_message_size, Some(MAX_MESSAGE_BYTES));
        assert_eq!(config.max_frame_size, Some(MAX_MESSAGE_BYTES));
    }

    #[test]
    fn speaker_and_transcript_bytes_share_the_same_ceiling() {
        let budget = TranscriptBudget::default();
        assert_eq!(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES - 3),
            Reserved::Room
        );
        let event = TranscriptEvent {
            text: "abc".to_owned(),
            speaker: Some("D".to_owned()),
            source: AudioSource::System,
            timestamp: 0.0,
            is_final: true,
        };
        assert!(!budget.admit(&event));
        assert!(budget.admit(&TranscriptEvent {
            speaker: None,
            ..event
        }));
    }

    /// `Reserved::Room`, ignoring whether a refusal opened a stretch.
    fn admitted(reserved: Reserved) -> bool {
        reserved == Reserved::Room
    }

    #[test]
    fn transcript_budget_limits_bytes_across_both_sockets() {
        let budget = TranscriptBudget::default();
        assert!(admitted(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES)
        ));
        assert!(!admitted(budget.reserve(AudioSource::System, 1)));
        assert_eq!(budget.bytes.load(Ordering::Relaxed), MAX_TRANSCRIPT_BYTES);
        assert_eq!(budget.events.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn transcript_budget_limits_event_overhead() {
        let budget = TranscriptBudget::default();
        for _ in 0..MAX_TRANSCRIPT_EVENTS {
            assert!(admitted(budget.reserve(AudioSource::Mic, 1)));
        }
        assert!(!admitted(budget.reserve(AudioSource::Mic, 1)));
        assert_eq!(budget.bytes.load(Ordering::Relaxed), MAX_TRANSCRIPT_EVENTS);
        assert_eq!(budget.events.load(Ordering::Relaxed), MAX_TRANSCRIPT_EVENTS);
    }

    /* ------------------------------------------- one warning per stretch */

    #[test]
    fn a_run_of_refusals_is_one_stretch_and_not_one_per_frame() {
        // One warning per stretch: a stream nobody takes from would otherwise
        // log once per frame.
        let budget = TranscriptBudget::default();
        assert!(admitted(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES)
        ));
        assert_eq!(
            budget.reserve(AudioSource::Mic, 10),
            Reserved::NoRoom {
                opens_a_stretch: true
            }
        );
        for _ in 0..50 {
            assert_eq!(
                budget.reserve(AudioSource::Mic, 10),
                Reserved::NoRoom {
                    opens_a_stretch: false
                },
                "still the same stretch"
            );
        }
    }

    /// A caption from the microphone with this many bytes of text.
    fn caption(bytes: usize) -> TranscriptEvent {
        TranscriptEvent {
            text: "x".repeat(bytes),
            speaker: None,
            source: AudioSource::Mic,
            timestamp: 0.0,
            is_final: true,
        }
    }

    #[test]
    fn a_stretch_lasts_until_everything_waiting_was_taken() {
        // A stream that stays full admits one event for each one taken. Were
        // every admission the end of a stretch, each would log a warning.
        let budget = TranscriptBudget::default();
        let long = caption(MAX_TRANSCRIPT_BYTES - 4);
        let short = caption(4);
        assert!(budget.admit(&long));
        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom {
                opens_a_stretch: true
            }
        );

        assert!(budget.admit(&short), "a short event still fits");
        budget.release(&short);
        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom {
                opens_a_stretch: false
            },
            "the long one still waits"
        );

        budget.release(&long);
        assert!(budget.admit(&long));
        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom {
                opens_a_stretch: true
            },
            "everything was taken in between"
        );
    }

    #[test]
    fn each_capture_has_its_own_stretch() {
        let budget = TranscriptBudget::default();
        for _ in 0..MAX_TRANSCRIPT_EVENTS {
            assert!(admitted(budget.reserve(AudioSource::Mic, 1)));
        }

        assert_eq!(
            budget.reserve(AudioSource::Mic, 1),
            Reserved::NoRoom {
                opens_a_stretch: true
            }
        );
        assert_eq!(
            budget.reserve(AudioSource::System, 1),
            Reserved::NoRoom {
                opens_a_stretch: true
            },
            "the system capture has its own stretch to open"
        );
        assert_eq!(
            budget.reserve(AudioSource::Mic, 1),
            Reserved::NoRoom {
                opens_a_stretch: false
            },
            "and the microphone is still in the one it opened"
        );
    }
}
