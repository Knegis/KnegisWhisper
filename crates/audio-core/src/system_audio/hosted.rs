//! A stream that is opened and kept by a thread of its own.
//!
//! A driver can take seconds to open or close an output, and might never
//! answer. The thread that records a meeting also writes the file and answers
//! Stop, so it waits here for a limited time only, and reads the rest from
//! shared memory. The stream stays on the thread that opened it: `cpal::Stream`
//! is not `Send`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::OutputRole;
use crate::capture::CaptureError;
use crate::lost::DeviceLost;

/// How often a thread looks whether its output is still the default.
const LOOK: Duration = Duration::from_millis(250);

/// How long closing a stream waits for its driver. Stop waits for it.
const CLOSING: Duration = Duration::from_secs(1);

/// What the thread keeps. In the application, a loopback stream.
pub(super) trait Kept {
    fn play(&self) -> Result<(), CaptureError>;
    /// Whether this output is the default for `role` now.
    fn is_default(&self, role: OutputRole) -> bool;
}

/// What the stream and its thread write, and the recorder reads.
#[derive(Debug, Clone, Default)]
pub(super) struct Shared {
    pub(super) samples: Arc<Mutex<Vec<f32>>>,
    pub(super) lost: DeviceLost,
    is_default: Arc<AtomicBool>,
    is_default_for_calls: Arc<AtomicBool>,
    /// The output it is on, once the sound system has said which one that is.
    output: Arc<OnceLock<String>>,
    /// Outputs whose drivers haven't answered an earlier request.
    unanswered: Vec<String>,
}

impl Shared {
    pub(super) fn is_default(&self, role: OutputRole) -> bool {
        self.default_for(role).load(Ordering::Acquire)
    }

    fn default_for(&self, role: OutputRole) -> &AtomicBool {
        match role {
            OutputRole::Ordinary => &self.is_default,
            OutputRole::Calls => &self.is_default_for_calls,
        }
    }

    /// Say which output is opened next, before its driver is asked anything.
    pub(super) fn ask_for(&self, output: &str) -> Result<(), CaptureError> {
        if self.unanswered.iter().any(|earlier| earlier == output) {
            return Err(CaptureError::NoAnswer);
        }
        let _ = self.output.set(output.to_owned());
        Ok(())
    }

    fn look_at(&self, kept: &impl Kept) {
        for role in [OutputRole::Ordinary, OutputRole::Calls] {
            let is_default = kept.is_default(role);
            self.default_for(role).store(is_default, Ordering::Release);
        }
    }
}

/// An open stream. Dropping this closes it, and waits until it is closed, for
/// [`CLOSING`] at most. Its thread goes on closing it after that.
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
        let Some(thread) = self.thread.take() else {
            return;
        };
        let end = Instant::now() + CLOSING;
        while !thread.is_finished() {
            if Instant::now() >= end {
                tracing::warn!("a sound output's driver is slow to close it");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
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
        unanswered: Vec<String>,
        open: impl FnOnce(&Shared) -> Result<(K, T), CaptureError> + Send + 'static,
    ) -> Result<Self, CaptureError> {
        let shared = Shared {
            unanswered,
            ..Shared::default()
        };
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

/// Opens streams, and keeps those whose drivers haven't answered yet.
#[derive(Debug)]
pub(super) struct Opener<T> {
    unanswered: Vec<Opening<T>>,
}

impl<T> Default for Opener<T> {
    fn default() -> Self {
        Self {
            unanswered: Vec::new(),
        }
    }
}

impl<T: Send + 'static> Opener<T> {
    /// Run `open` on a thread of its own and wait for it, for `limit` at most.
    /// `open` calls [`Shared::ask_for`] before it asks a driver anything.
    ///
    /// An output that hasn't answered by then isn't asked again until
    /// [`Self::late`] has taken its answer.
    pub(super) fn open<K: Kept>(
        &mut self,
        limit: Duration,
        open: impl FnOnce(&Shared) -> Result<(K, T), CaptureError> + Send + 'static,
    ) -> Result<(Hosted, T), CaptureError> {
        // One without an output waits for the sound system itself, and so would
        // the next.
        let outputs: Option<Vec<_>> = self
            .unanswered
            .iter()
            .map(|opening| opening.shared.output.get().cloned())
            .collect();
        Opening::begin(outputs.ok_or(CaptureError::NoAnswer)?, open)?
            .wait(limit)
            .unwrap_or_else(|opening| {
                self.unanswered.push(opening);
                Err(CaptureError::NoAnswer)
            })
    }

    /// What has opened since it was given up.
    pub(super) fn late(&mut self) -> Vec<(Hosted, T)> {
        let mut late = Vec::new();
        for opening in std::mem::take(&mut self.unanswered) {
            match opening.wait(Duration::ZERO) {
                // Nobody waits for a refusal any more.
                Ok(answer) => late.extend(answer),
                Err(opening) => self.unanswered.push(opening),
            }
        }
        late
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

    /// Something the driver does only once the other end is gone.
    type Hangs = Arc<Mutex<Option<mpsc::Receiver<()>>>>;

    fn hangs() -> (mpsc::Sender<()>, Hangs) {
        let (let_go, held) = mpsc::channel();
        (let_go, Arc::new(Mutex::new(Some(held))))
    }

    fn wait_for(hangs: &Hangs) {
        if let Some(held) = hangs.lock().unwrap().take() {
            let _ = held.recv_timeout(LONG);
        }
    }

    /// What a test sees and steers of its stream.
    #[derive(Debug, Clone, Default)]
    struct Fake {
        playing: Arc<AtomicBool>,
        closed: Arc<AtomicBool>,
        is_default: Arc<AtomicBool>,
        is_default_for_calls: Arc<AtomicBool>,
        refuses: bool,
        opening: Hangs,
        closing: Hangs,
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

        fn is_default(&self, role: OutputRole) -> bool {
            match role {
                OutputRole::Ordinary => self.0.is_default.load(Ordering::Acquire),
                OutputRole::Calls => self.0.is_default_for_calls.load(Ordering::Acquire),
            }
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(50));
            wait_for(&self.0.closing);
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
            move |shared| {
                shared.ask_for(name)?;
                wait_for(&fake.opening);
                Ok((Stream(fake), name))
            }
        }
    }

    fn eventually(what: &str, is_so: impl Fn() -> bool) {
        let end = Instant::now() + LONG;
        while !is_so() {
            assert!(Instant::now() < end, "never came: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn unanswered<T: std::fmt::Debug>(opened: Result<T, CaptureError>) -> bool {
        matches!(opened, Err(CaptureError::NoAnswer))
    }

    /// Ask a driver that hangs, until it is known which output that is for.
    fn ask_in_vain(opener: &mut Opener<&'static str>, hanging: &Fake, name: &'static str) {
        assert!(unanswered(opener.open(Duration::ZERO, hanging.open(name))));
        eventually("the output's name", || {
            let mut waiting = opener.unanswered.iter();
            waiting.all(|opening| opening.shared.output.get().is_some())
        });
    }

    /// What comes late, once every driver has answered.
    fn all_late(opener: &mut Opener<&'static str>) -> Vec<(Hosted, &'static str)> {
        let end = Instant::now() + LONG;
        let mut late = Vec::new();
        while !opener.unanswered.is_empty() {
            assert!(Instant::now() < end, "not all have answered: {late:?}");
            std::thread::sleep(Duration::from_millis(5));
            late.extend(opener.late());
        }
        late
    }

    /// KNEG-733: the recorder stood still until the driver answered, and
    /// nothing was saved meanwhile, not even the microphone.
    #[test]
    fn a_driver_that_hangs_is_asked_once_and_keeps_out_no_other_output() {
        let mut opener = Opener::default();
        let (_answer, opening) = hangs();
        let hanging = Fake {
            opening,
            ..Fake::default()
        };
        ask_in_vain(&mut opener, &hanging, "speakers");

        let other = Fake::default();
        assert!(unanswered(opener.open(LONG, other.open("speakers"))));
        assert!(!other.closed.load(Ordering::Acquire), "never opened");
        let (_hosted, name) = opener.open(LONG, other.open("headphones")).unwrap();
        assert_eq!(name, "headphones");
    }

    #[test]
    fn a_stalled_name_lookup_blocks_only_its_own_output() {
        for requested in [None, Some("speakers")] {
            let mut opener = Opener::default();
            let (entered, naming) = mpsc::channel();
            let (answer, wait) = hangs();
            let slow = move |shared: &Shared| {
                let (stream, _, _) = super::super::select_output(
                    requested,
                    shared,
                    || Some((Stream(Fake::default()), "speakers".to_owned())),
                    |_| Some(Stream(Fake::default())),
                    |_, _| {
                        entered.send(()).unwrap();
                        wait_for(&wait);
                        "slow name".to_owned()
                    },
                )?;
                Ok((stream, "speakers"))
            };
            assert!(unanswered(opener.open(Duration::ZERO, slow)));
            naming.recv_timeout(LONG).unwrap();
            let other = Fake::default();
            assert!(unanswered(opener.open(LONG, other.open("speakers"))));
            let (_hosted, name) = opener.open(LONG, other.open("headphones")).unwrap();
            assert_eq!(name, "headphones");
            drop(answer);
            assert_eq!(all_late(&mut opener).len(), 1);
        }
    }

    #[test]
    fn every_output_that_opens_late_is_handed_on() {
        let mut opener = Opener::default();
        let slow = ["speakers", "screen"].map(|name| {
            let (answer, opening) = hangs();
            let fake = Fake {
                opening,
                ..Fake::default()
            };
            ask_in_vain(&mut opener, &fake, name);
            (answer, fake)
        });
        assert!(opener.late().is_empty());
        let slow = slow.map(|(_answer, fake)| fake);

        let late = all_late(&mut opener);
        let mut names: Vec<_> = late.iter().map(|(_, name)| *name).collect();
        names.sort_unstable();
        assert_eq!(names, ["screen", "speakers"]);
        assert!(!slow.iter().any(|fake| fake.closed.load(Ordering::Acquire)));
    }

    /// Then it can't even say which output is meant, and asking again would
    /// only leave one more thread behind.
    #[test]
    fn a_sound_system_that_hangs_is_not_asked_again() {
        let mut opener = Opener::default();
        let (answer, driver) = mpsc::channel::<()>();
        let silent = move |_: &Shared| -> Result<(Stream, &'static str), _> {
            let _ = driver.recv();
            Err(CaptureError::NoOutputDevice)
        };
        assert!(unanswered(opener.open(Duration::from_millis(20), silent)));
        let other = Fake::default();
        assert!(unanswered(opener.open(LONG, other.open("speakers"))));

        drop(answer);
        assert!(all_late(&mut opener).is_empty(), "it was refused");
        let (_hosted, name) = opener.open(LONG, other.open("speakers")).unwrap();
        assert_eq!(name, "speakers");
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

    /// The sound system can hang later in the meeting too. The recorder closes
    /// its outputs before it saves the end of the recording and answers Stop.
    #[test]
    fn a_driver_that_does_not_close_its_stream_is_left_to_its_thread() {
        let (let_go, closing) = hangs();
        let fake = Fake {
            closing,
            ..Fake::default()
        };
        let (hosted, _) = Opener::default().open(LONG, fake.open("speakers")).unwrap();
        hosted.play().unwrap();
        drop(hosted);
        assert!(!fake.closed.load(Ordering::Acquire), "waited until the end");
        drop(let_go);
        eventually("the end", || fake.closed.load(Ordering::Acquire));
    }

    #[test]
    fn an_opening_that_is_given_up_closes_its_stream_when_the_driver_answers() {
        let (answer, opening) = hangs();
        let fake = Fake {
            opening,
            ..Fake::default()
        };
        let mut opener = Opener::default();
        assert!(unanswered(
            opener.open(Duration::ZERO, fake.open("speakers"))
        ));
        drop(opener);
        assert!(!fake.closed.load(Ordering::Acquire));
        drop(answer);
        eventually("the end", || fake.closed.load(Ordering::Acquire));
        assert!(!fake.playing.load(Ordering::Acquire));
    }

    #[test]
    fn its_own_thread_looks_whether_an_output_is_still_the_default() {
        let fake = Fake::default();
        fake.is_default.store(true, Ordering::Release);
        let (hosted, _) = Opener::default().open(LONG, fake.open("speakers")).unwrap();
        let shared = &hosted.shared;
        assert!(shared.is_default(OutputRole::Ordinary), "known at once");
        assert!(!shared.is_default(OutputRole::Calls));
        fake.is_default.store(false, Ordering::Release);
        fake.is_default_for_calls.store(true, Ordering::Release);
        eventually("the change", || {
            !shared.is_default(OutputRole::Ordinary) && shared.is_default(OutputRole::Calls)
        });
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
