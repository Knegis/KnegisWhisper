//! A stream that is opened and kept by a thread of its own.
//!
//! A driver can take seconds to open an output, and might never answer. The
//! thread that records a meeting also writes the file and answers Stop, so it
//! waits here for a limited time only, and reads the rest from shared memory.
//! The stream stays on the thread that opened it: `cpal::Stream` is not `Send`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::capture::CaptureError;
use crate::lost::DeviceLost;

/// How often a thread looks whether its output is still the default.
const LOOK: Duration = Duration::from_millis(250);

/// What the thread keeps. In the application, a loopback stream.
pub(super) trait Kept {
    fn play(&self) -> Result<(), CaptureError>;
    /// Whether the computer plays on this output now.
    fn is_default(&self) -> bool;
}

/// What the stream and its thread write, and the recorder reads.
#[derive(Debug, Clone, Default)]
pub(super) struct Shared {
    pub(super) samples: Arc<Mutex<Vec<f32>>>,
    pub(super) lost: DeviceLost,
    is_default: Arc<AtomicBool>,
}

impl Shared {
    pub(super) fn is_default(&self) -> bool {
        self.is_default.load(Ordering::Acquire)
    }

    fn look_at(&self, kept: &impl Kept) {
        self.is_default.store(kept.is_default(), Ordering::Release);
    }
}

/// An open stream. Dropping this closes it, and waits until it is closed.
#[derive(Debug)]
pub(super) struct Hosted {
    pub(super) shared: Shared,
    /// Says that the stream may start. The thread ends when this is dropped.
    start: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Hosted {
    pub(super) fn play(&self) -> Result<(), CaptureError> {
        self.start
            .as_ref()
            .and_then(|start| start.send(()).ok())
            .ok_or_else(|| CaptureError::Stream("its thread has ended".to_owned()))
    }

    pub(super) fn close(&mut self) {
        self.start = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Hosted {
    fn drop(&mut self) {
        self.close();
    }
}

/// A stream that has been asked for, and what describes it once it is open.
///
/// Dropping this waits for nothing. The thread closes the stream by itself when
/// the driver has answered.
#[derive(Debug)]
struct Opening<T> {
    answer: mpsc::Receiver<Result<T, CaptureError>>,
    shared: Shared,
    start: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl<T: Send + 'static> Opening<T> {
    fn begin<K: Kept>(
        open: impl FnOnce(&Shared) -> Result<(K, T), CaptureError> + Send + 'static,
    ) -> Result<Self, CaptureError> {
        let shared = Shared::default();
        let (start, started) = mpsc::channel();
        let (tell, answer) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("kw-system-audio".to_owned())
            .spawn({
                let shared = shared.clone();
                move || match open(&shared) {
                    Ok((kept, about)) => {
                        shared.look_at(&kept);
                        if tell.send(Ok(about)).is_ok() {
                            keep(&kept, &started, &shared);
                        }
                    }
                    Err(error) => {
                        let _ = tell.send(Err(error));
                    }
                }
            })
            .map_err(|error| CaptureError::Stream(format!("no thread for it: {error}")))?;
        Ok(Self {
            answer,
            shared,
            start,
            thread,
        })
    }

    /// What the driver answered, or this again when it hasn't within `limit`.
    fn wait(self, limit: Duration) -> Result<Result<(Hosted, T), CaptureError>, Self> {
        match self.answer.recv_timeout(limit) {
            Ok(answer) => Ok(answer.map(|about| {
                let hosted = Hosted {
                    shared: self.shared,
                    start: Some(self.start),
                    thread: Some(self.thread),
                };
                (hosted, about)
            })),
            Err(RecvTimeoutError::Timeout) => Err(self),
            Err(RecvTimeoutError::Disconnected) => Ok(Err(CaptureError::Stream(
                "its driver failed while opening it".to_owned(),
            ))),
        }
    }
}

/// Keep `kept` until its [`Hosted`] is gone.
fn keep(kept: &impl Kept, started: &mpsc::Receiver<()>, shared: &Shared) {
    loop {
        match started.recv_timeout(LOOK) {
            Ok(()) => {
                if let Err(error) = kept.play() {
                    tracing::error!(%error, "system audio could not start");
                    shared.lost.set();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        shared.look_at(kept);
    }
}

/// Opens one stream at a time.
#[derive(Debug)]
pub(super) struct Opener<T> {
    /// A driver that hasn't answered yet.
    opening: Option<Opening<T>>,
}

impl<T> Default for Opener<T> {
    fn default() -> Self {
        Self { opening: None }
    }
}

impl<T: Send + 'static> Opener<T> {
    /// Run `open` on a thread of its own and wait for it, for `limit` at most.
    ///
    /// After [`CaptureError::NoAnswer`] the next calls only look whether that
    /// one has answered. Nothing is started beside a driver that hangs.
    pub(super) fn open<K: Kept>(
        &mut self,
        limit: Duration,
        open: impl FnOnce(&Shared) -> Result<(K, T), CaptureError> + Send + 'static,
    ) -> Result<(Hosted, T), CaptureError> {
        let (opening, limit) = match self.opening.take() {
            Some(opening) => (opening, Duration::ZERO),
            None => (Opening::begin(open)?, limit),
        };
        opening.wait(limit).unwrap_or_else(|opening| {
            self.opening = Some(opening);
            Err(CaptureError::NoAnswer)
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use std::time::Instant;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    /// What a test sees and steers of its stream.
    #[derive(Debug, Clone, Default)]
    struct Fake {
        playing: Arc<AtomicBool>,
        closed: Arc<AtomicBool>,
        is_default: Arc<AtomicBool>,
        refuses: bool,
    }

    struct Stream(Fake);

    impl Kept for Stream {
        fn play(&self) -> Result<(), CaptureError> {
            if self.0.refuses {
                return Err(CaptureError::Stream("no".to_owned()));
            }
            self.0.playing.store(true, Ordering::Release);
            Ok(())
        }

        fn is_default(&self) -> bool {
            self.0.is_default.load(Ordering::Acquire)
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(50));
            self.0.closed.store(true, Ordering::Release);
        }
    }

    impl Fake {
        fn open(
            &self,
            name: &'static str,
        ) -> impl FnOnce(&Shared) -> Result<(Stream, &'static str), CaptureError> + Send + 'static
        {
            let fake = self.clone();
            move |_| Ok((Stream(fake), name))
        }
    }

    fn eventually(what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + LONG;
        while !is_so() {
            assert!(Instant::now() < end, "never came: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// KNEG-733: the recorder stood still until the driver answered, and
    /// nothing was saved meanwhile, not even the microphone.
    #[test]
    fn a_driver_that_does_not_answer_is_not_waited_for_and_not_asked_twice() {
        let mut opener = Opener::default();
        let (answer, driver) = mpsc::channel::<()>();
        let opened = Fake::default().open("speakers");
        let slow = move |shared: &Shared| {
            let _ = driver.recv();
            opened(shared)
        };
        let refused = opener.open(Duration::from_millis(20), slow).unwrap_err();
        assert!(matches!(refused, CaptureError::NoAnswer), "{refused}");

        let begun = Instant::now();
        let other = Fake::default();
        let refused = opener.open(LONG, other.open("headphones")).unwrap_err();
        assert!(matches!(refused, CaptureError::NoAnswer), "{refused}");
        assert!(begun.elapsed() < LONG / 2, "only looked");

        answer.send(()).unwrap();
        let end = Instant::now() + LONG;
        let (_hosted, name) = loop {
            match opener.open(LONG, other.open("headphones")) {
                Ok(opened) => break opened,
                Err(error) => assert!(Instant::now() < end, "{error}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(name, "speakers", "the one that was asked for first");

        let (_hosted, name) = opener.open(LONG, other.open("headphones")).unwrap();
        assert_eq!(name, "headphones");
    }

    /// Stop says that the devices are released once the captures are dropped.
    #[test]
    fn a_stream_is_closed_when_its_capture_has_been_dropped() {
        let fake = Fake::default();
        let (hosted, _) = Opener::default().open(LONG, fake.open("speakers")).unwrap();
        assert!(!fake.playing.load(Ordering::Acquire), "not before play");
        hosted.play().unwrap();
        eventually("the start", || fake.playing.load(Ordering::Acquire));
        assert!(!fake.closed.load(Ordering::Acquire));
        drop(hosted);
        assert!(fake.closed.load(Ordering::Acquire));
    }

    #[test]
    fn an_opening_that_is_given_up_closes_its_stream_when_the_driver_answers() {
        let fake = Fake::default();
        let mut opener = Opener::default();
        let (answer, driver) = mpsc::channel::<()>();
        let opened = fake.open("speakers");
        let slow = move |shared: &Shared| {
            let _ = driver.recv();
            opened(shared)
        };
        assert!(opener.open(Duration::ZERO, slow).is_err());
        drop(opener);
        assert!(!fake.closed.load(Ordering::Acquire));
        answer.send(()).unwrap();
        eventually("the end", || fake.closed.load(Ordering::Acquire));
        assert!(!fake.playing.load(Ordering::Acquire));
    }

    #[test]
    fn its_own_thread_looks_whether_an_output_is_still_the_default() {
        let fake = Fake::default();
        fake.is_default.store(true, Ordering::Release);
        let (hosted, _) = Opener::default().open(LONG, fake.open("speakers")).unwrap();
        assert!(hosted.shared.is_default(), "known as soon as it is open");
        fake.is_default.store(false, Ordering::Release);
        eventually("the change", || !hosted.shared.is_default());
    }

    #[test]
    fn a_stream_that_cannot_start_counts_as_ended() {
        let fake = Fake {
            refuses: true,
            ..Fake::default()
        };
        let (hosted, _) = Opener::default().open(LONG, fake.open("speakers")).unwrap();
        hosted.play().unwrap();
        eventually("the loss", || hosted.shared.lost.get());
    }

    #[test]
    fn what_the_driver_said_and_a_driver_that_crashed_are_both_told() {
        let mut opener = Opener::<()>::default();
        let refused = opener.open(LONG, |_| {
            Err::<(Stream, ()), _>(CaptureError::Stream("in use".to_owned()))
        });
        assert!(refused.unwrap_err().to_string().contains("in use"));
        let crashed = opener.open(LONG, |_| -> Result<(Stream, ()), _> { panic!("a driver") });
        assert!(crashed.unwrap_err().to_string().contains("failed"));
    }
}
