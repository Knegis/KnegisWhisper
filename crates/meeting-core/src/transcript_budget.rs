//! Bounds on realtime provider frames, and on the transcript a meeting streams
//! live.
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
/// The most transcript text, speaker labels included, one session streams live
/// or retains.
pub(crate) const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024 * 1024;
/// The most transcript events one session streams live, or utterances it
/// retains.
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

/// How much transcript one session may stream live.
///
/// The ceilings are deliberate: provider responses are outside the trust
/// boundary, and every forwarded event is cloned into an unbounded channel, so
/// a session's live stream has to be bounded by something other than the
/// provider's good behaviour. The charge is cumulative: a revision costs as
/// much as a new utterance, because it is forwarded as one. Shared by both
/// captures through an `Arc`, because the bound is on the session and not on a
/// socket.
///
/// A refusal here is not a gap in the saved transcript, which
/// [`crate::utterances`] keeps under its own ceilings. It is counted there for
/// the debug line.
#[derive(Debug, Default)]
pub(crate) struct TranscriptBudget {
    bytes: AtomicUsize,
    events: AtomicUsize,
    /// Whether the last thing each capture offered was refused, so the warning
    /// is logged once per stretch.
    ///
    /// One flag per capture rather than one for the session: the microphone
    /// can be refused while the system audio is still being admitted, and a
    /// single shared flag would end the microphone's stretch on the strength of
    /// somebody else's frame.
    mic_dropping: AtomicBool,
    system_dropping: AtomicBool,
}

impl TranscriptBudget {
    pub(crate) fn admit(&self, event: &TranscriptEvent) -> bool {
        let bytes = event
            .text
            .len()
            .saturating_add(event.speaker.as_ref().map_or(0, String::len));
        match self.reserve(event.source, bytes) {
            Reserved::Room => true,
            Reserved::NoRoom { opens_a_stretch } => {
                if opens_a_stretch {
                    tracing::warn!(source = ?event.source, "the live meeting transcript limit was reached");
                }
                false
            }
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
    /// Note that a refusal is not final. The byte ceiling is a total, so a
    /// short event can still fit after a long one was turned away -- which is
    /// why refusals are logged per run rather than once.
    /// (The event ceiling *is* final once reached, since every event costs
    /// one.)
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

        // Admitting closes this capture's stretch, so the next refusal counts
        // as a new one.
        self.dropping(source).store(false, Ordering::Relaxed);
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
        // The other half of what this file used to scan the three readers for
        // -- admission before live forwarding, a fresh budget per session --
        // is now behaviour in `crate::utterances`, tested there.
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
        // One warning per stretch: a long meeting past the ceiling would
        // otherwise log once per frame.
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

    #[test]
    fn admitting_again_ends_the_stretch_so_the_next_refusal_is_a_new_one() {
        // A refusal is not final: the byte ceiling is a total, so a short event
        // can fit after a long one was turned away.
        let budget = TranscriptBudget::default();
        assert!(admitted(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES - 4)
        ));

        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom {
                opens_a_stretch: true
            }
        );
        assert!(
            admitted(budget.reserve(AudioSource::Mic, 4)),
            "a short event still fits"
        );
        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom {
                opens_a_stretch: true
            },
            "the stretch closed when something got through, so this opens a new one"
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
