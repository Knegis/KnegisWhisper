//! Bounds on realtime provider frames and on transcript retained across a meeting.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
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
const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024 * 1024;
const MAX_TRANSCRIPT_EVENTS: usize = 10_000;

/// What a [`TranscriptBudget::reserve`] call decided.
///
/// A two-variant answer rather than a `bool`, because the caller has to do
/// something different for the *first* refusal of a run than for the rest of
/// it: one log line per stretch of dropped transcript, not one per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reserved {
    /// There was room. Keep the text.
    Room,
    /// There was not. Drop the text and carry on reading.
    NoRoom {
        /// Whether this refusal began a new stretch for this capture.
        opens_a_gap: bool,
    },
}

/// How much transcript one session may retain, and what it cost to stop.
///
/// The ceilings are deliberate: provider responses are outside the trust
/// boundary, so session-long retention has to be bounded by something other
/// than the provider's good behaviour. Shared by both captures through an
/// `Arc`, because the bound is on the session and not on a socket.
///
/// The final transcript reports a gap for each stretch of dropped events.
#[derive(Default)]
pub(crate) struct TranscriptBudget {
    bytes: AtomicUsize,
    events: AtomicUsize,
    /// Whether the last thing each capture offered was refused.
    ///
    /// One flag per capture rather than one for the session. A gap is a
    /// *stretch* of untranscribed audio and it belongs to the capture it
    /// happened in: the microphone can be dropping while the system audio is
    /// still being admitted, and a single shared flag would end the
    /// microphone's stretch on the strength of somebody else's frame.
    mic_dropping: AtomicBool,
    system_dropping: AtomicBool,
    /// How many stretches have begun, across both captures.
    gaps: AtomicU32,
}

impl TranscriptBudget {
    pub(crate) fn admit(&self, event: &TranscriptEvent) -> bool {
        let bytes = event
            .text
            .len()
            .saturating_add(event.speaker.as_ref().map_or(0, String::len));
        match self.reserve(event.source, bytes) {
            Reserved::Room => true,
            Reserved::NoRoom { opens_a_gap } => {
                if opens_a_gap {
                    tracing::warn!(source = ?event.source, "the meeting transcript retention limit was reached");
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
    /// why gaps are counted as runs rather than as a single flag flipped once.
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

    /// Mark `source` as dropping, counting a gap if it was not already.
    fn refuse(&self, source: AudioSource) -> Reserved {
        let opens_a_gap = !self.dropping(source).swap(true, Ordering::Relaxed);
        if opens_a_gap {
            self.gaps.fetch_add(1, Ordering::Relaxed);
        }
        Reserved::NoRoom { opens_a_gap }
    }

    /// How many stretches of audio this session never transcribed.
    pub(crate) fn gaps(&self) -> u32 {
        self.gaps.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cloud_provider_limits_frames_before_decoding_and_events_before_forwarding() {
        let config = websocket_config();
        assert_eq!(config.max_message_size, Some(MAX_MESSAGE_BYTES));
        assert_eq!(config.max_frame_size, Some(MAX_MESSAGE_BYTES));
        for source in [
            include_str!("openai_socket.rs"),
            include_str!("assemblyai_socket.rs"),
            include_str!("deepgram_socket.rs"),
        ] {
            assert!(source.contains("Some(websocket_config())"));
            let admission = source.find("!budget.admit(&event)");
            let forward = source.find("sink.send(event.clone())");
            assert!(matches!((admission, forward), (Some(check), Some(send)) if check < send));
            assert!(source.contains("self.budget.gaps()"));
            // A fresh budget belongs to a fresh collection. OpenAI socket
            // rotation keeps both objects until the meeting actually ends.
            assert!(source.contains("self.events = Arc::default();"));
            assert_eq!(source.matches("self.budget = Arc::new(").count(), 1);
        }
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
        assert_eq!(budget.gaps(), 1);
        assert!(budget.admit(&TranscriptEvent {
            speaker: None,
            ..event
        }));
    }

    /// `Reserved::Room`, ignoring whether a refusal opened a gap.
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

    /* --------------------------------------------- what the ceiling costs */

    #[test]
    fn a_run_of_refusals_is_one_gap_and_not_one_per_frame() {
        // The count reaches `MeetingTranscript::gaps`, which `keep` renders as
        // "N stretch(es) of audio were never transcribed". Counting per frame
        // would report a number nobody could act on -- a long meeting past the
        // ceiling would claim thousands of holes where there is one.
        let budget = TranscriptBudget::default();
        assert!(admitted(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES)
        ));
        assert_eq!(budget.gaps(), 0, "nothing has been refused yet");

        assert_eq!(
            budget.reserve(AudioSource::Mic, 10),
            Reserved::NoRoom { opens_a_gap: true }
        );
        for _ in 0..50 {
            assert_eq!(
                budget.reserve(AudioSource::Mic, 10),
                Reserved::NoRoom { opens_a_gap: false },
                "still the same stretch"
            );
        }
        assert_eq!(budget.gaps(), 1);
    }

    #[test]
    fn admitting_again_ends_the_stretch_so_the_next_refusal_is_a_new_one() {
        // A refusal is not final: the byte ceiling is a total, so a short event
        // can fit after a long one was turned away. Two holes with transcript
        // between them are two holes.
        let budget = TranscriptBudget::default();
        assert!(admitted(
            budget.reserve(AudioSource::Mic, MAX_TRANSCRIPT_BYTES - 4)
        ));

        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom { opens_a_gap: true }
        );
        assert!(
            admitted(budget.reserve(AudioSource::Mic, 4)),
            "a short event still fits"
        );
        assert_eq!(
            budget.reserve(AudioSource::Mic, 100),
            Reserved::NoRoom { opens_a_gap: true },
            "the stretch closed when something got through, so this opens a new one"
        );
        assert_eq!(budget.gaps(), 2);
    }

    #[test]
    fn each_capture_has_its_own_stretch() {
        // One shared flag would end the microphone's stretch on the strength of
        // a system-audio frame, and the two captures are not the same hole.
        let budget = TranscriptBudget::default();
        for _ in 0..MAX_TRANSCRIPT_EVENTS {
            assert!(admitted(budget.reserve(AudioSource::Mic, 1)));
        }

        assert_eq!(
            budget.reserve(AudioSource::Mic, 1),
            Reserved::NoRoom { opens_a_gap: true }
        );
        assert_eq!(
            budget.reserve(AudioSource::System, 1),
            Reserved::NoRoom { opens_a_gap: true },
            "the system capture has its own stretch to open"
        );
        assert_eq!(budget.gaps(), 2);

        assert_eq!(
            budget.reserve(AudioSource::Mic, 1),
            Reserved::NoRoom { opens_a_gap: false },
            "and the microphone is still in the one it opened"
        );
        assert_eq!(budget.gaps(), 2);
    }

    #[test]
    fn a_session_that_never_filled_the_budget_reports_no_gaps() {
        let budget = TranscriptBudget::default();
        assert!(admitted(budget.reserve(AudioSource::Mic, 1_000)));
        assert!(admitted(budget.reserve(AudioSource::System, 1_000)));
        assert_eq!(budget.gaps(), 0);
    }
}
