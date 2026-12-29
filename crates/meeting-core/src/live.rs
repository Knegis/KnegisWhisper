//! The captions on their way from a provider client to the meeting window.
//!
//! Provider responses are outside the application's trust boundary, so what
//! waits here is limited, in events and in bytes. Only what *waits* counts: the
//! charge is given back when an event is taken, so captions go on for as long
//! as the meeting does, and only what is sent faster than it is taken is cut
//! short.
//!
//! The transcript kept for the saved note does not pass through here. It has
//! ceilings of its own.

use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::sync::mpsc::error::{SendError, TryRecvError, TrySendError};

use crate::transcript_budget::TranscriptBudget;
use crate::TranscriptEvent;

/// The provider client's end. A clone shares the queue and its limit.
#[derive(Debug, Clone)]
pub struct Sender {
    queue: mpsc::UnboundedSender<TranscriptEvent>,
    waiting: Arc<TranscriptBudget>,
}

/// The end the captions are taken from.
#[derive(Debug)]
pub struct Receiver {
    queue: mpsc::UnboundedReceiver<TranscriptEvent>,
    waiting: Arc<TranscriptBudget>,
}

/// A new queue, with nothing waiting in it.
#[must_use]
pub fn channel() -> (Sender, Receiver) {
    let (tx, queue) = mpsc::unbounded_channel();
    let waiting = Arc::new(TranscriptBudget::default());
    (
        Sender {
            queue: tx,
            waiting: Arc::clone(&waiting),
        },
        Receiver { queue, waiting },
    )
}

impl Sender {
    /// Queue one event, without waiting for room.
    ///
    /// # Errors
    ///
    /// Gives the event back: `Full` when there is no room for it, `Closed` when
    /// nobody is listening. Neither is a reason to stop reading, because the
    /// transcript is kept elsewhere too.
    pub fn send(&self, event: TranscriptEvent) -> Result<(), TrySendError<TranscriptEvent>> {
        if !self.waiting.admit(&event) {
            return Err(TrySendError::Full(event));
        }
        self.queue.send(event).map_err(|SendError(event)| {
            self.waiting.release(&event);
            TrySendError::Closed(event)
        })
    }
}

impl Receiver {
    /// The next event, or `None` once every sender is gone and nothing waits.
    ///
    /// Dropping the future loses nothing, so it can sit in a `select!`.
    pub async fn recv(&mut self) -> Option<TranscriptEvent> {
        let event = self.queue.recv().await?;
        self.waiting.release(&event);
        Some(event)
    }

    /// The next event, if one waits already.
    ///
    /// # Errors
    ///
    /// The same two as tokio's own channel: nothing waits now, or nothing ever
    /// will.
    pub fn try_recv(&mut self) -> Result<TranscriptEvent, TryRecvError> {
        let event = self.queue.try_recv()?;
        self.waiting.release(&event);
        Ok(event)
    }

    /// Let nothing more in. What waits can still be taken.
    pub fn close(&mut self) {
        self.queue.close();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::transcript_budget::{MAX_TRANSCRIPT_BYTES, MAX_TRANSCRIPT_EVENTS};
    use crate::AudioSource;

    fn caption(text: &str) -> TranscriptEvent {
        TranscriptEvent {
            text: text.to_owned(),
            is_final: false,
            timestamp: 0.0,
            speaker: None,
            source: AudioSource::Mic,
        }
    }

    fn is_full(sent: Result<(), TrySendError<TranscriptEvent>>) -> bool {
        matches!(sent, Err(TrySendError::Full(_)))
    }

    #[tokio::test]
    async fn captions_that_are_taken_never_run_out() {
        let (sender, mut receiver) = channel();
        for n in 0..3 * MAX_TRANSCRIPT_EVENTS {
            assert!(sender.send(caption("word")).is_ok(), "caption {n}");
            assert_eq!(receiver.recv().await.unwrap().text, "word");
        }
    }

    #[test]
    fn what_waits_is_bounded_and_taking_one_makes_room_for_one() {
        let (sender, mut receiver) = channel();
        for _ in 0..MAX_TRANSCRIPT_EVENTS {
            sender.send(caption("word")).unwrap();
        }
        assert!(is_full(sender.send(caption("word"))));

        receiver.try_recv().unwrap();
        sender.send(caption("word")).unwrap();
        assert!(is_full(sender.send(caption("word"))));
    }

    #[test]
    fn waiting_text_is_bounded_too_and_all_of_it_is_given_back() {
        let speaker = "Speaker 1";
        let text = "x".repeat(MAX_TRANSCRIPT_BYTES - speaker.len());
        let whole = TranscriptEvent {
            speaker: Some(speaker.to_owned()),
            ..caption(&text)
        };
        let (sender, mut receiver) = channel();
        sender.send(whole.clone()).unwrap();
        assert!(is_full(sender.send(caption("x"))));

        receiver.try_recv().unwrap();
        sender.send(whole).unwrap();
    }

    #[test]
    fn nobody_listening_is_not_a_full_queue() {
        let (sender, receiver) = channel();
        drop(receiver);
        for _ in 0..=MAX_TRANSCRIPT_EVENTS {
            let sent = sender.send(caption("word"));
            assert!(matches!(sent, Err(TrySendError::Closed(_))));
        }
    }
}
