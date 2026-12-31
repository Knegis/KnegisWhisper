//! The sound outputs a meeting records the other participants from.
//!
//! One loopback capture hears one output. When the computer's default output
//! changes, Windows leaves the capture where it was, and an idle output
//! delivers nothing, so nothing in the capture says that the sound has gone
//! elsewhere. The new default is captured as well as the earlier ones, not
//! instead of them: most apps follow the default, but a call can stay on an
//! output that was chosen in the call app.
//!
//! Windows can have another default output for calls, and many call apps play
//! there. It is captured in the same way (KNEG-752).

use kw_audio_core::{wav, CapturePermit, LevelMeter, OutputRole};

use super::recorder::{Devices, Source};

/// How many drains in a row the default output may go without a capture before
/// system audio counts as lost. A change can take a moment to settle.
const PATIENCE: u32 = 3;

/// After that, it is tried again once in this many drains.
const RETRY: u32 = 5;

/// Whether an output that has gone without a capture for so many drains is
/// opened now.
fn is_a_try(drains: u32) -> bool {
    drains <= PATIENCE || drains.is_multiple_of(RETRY)
}

/// Every output captured so far, handed on as one track.
#[derive(Debug)]
pub(super) struct Outputs<S> {
    open: Vec<Output<S>>,
    /// One for all of them, so the level on screen goes on after a change.
    meter: LevelMeter,
    /// Another output has been added. Until then the first one is handed on as
    /// it came, and the mixer alone keeps it in step with the microphone.
    changed: bool,
    /// Drains in a row without a capture of the default output.
    missing: u32,
    /// The same for the default output for calls. Never reported as lost: the
    /// call can be on the ordinary one, and be recorded.
    missing_for_calls: u32,
}

#[derive(Debug)]
struct Output<S> {
    capture: S,
    /// Played, and not handed on yet.
    held: Vec<f32>,
    /// Whether its last drain brought anything.
    playing: bool,
    /// Looks at it since its capture ended.
    ended: u32,
}

impl<S: Source> Outputs<S> {
    /// `capture` is on the default output, and shows its level on `meter`.
    pub(super) fn new(capture: S, meter: LevelMeter) -> Self {
        Self {
            open: vec![Output::new(capture)],
            meter,
            changed: false,
            missing: 0,
            missing_for_calls: 0,
        }
    }

    /// Capture the default outputs as well, unless these are among them, and
    /// open again what has ended. Asked after every drain, which is cheap.
    pub(super) fn follow<D: Devices<System = S>>(
        &mut self,
        devices: &mut D,
        permit: &CapturePermit,
    ) {
        // The recording is being closed. Nothing more is opened for it.
        if !permit.accepting() {
            return;
        }
        // Before anything is opened, because whether that has really started
        // shows only at the next look.
        self.missing = self.without(OutputRole::Ordinary, self.missing);
        self.missing_for_calls = self.without(OutputRole::Calls, self.missing_for_calls);
        self.add_late(devices);
        self.open_default(devices, permit, OutputRole::Ordinary, self.missing);
        self.open_default(devices, permit, OutputRole::Calls, self.missing_for_calls);
        self.open_ended_again(devices, permit);
    }

    /// How many drains it has been without a capture of this default output.
    fn without(&self, role: OutputRole, before: u32) -> u32 {
        if self.captures_default(role) {
            0
        } else {
            before.saturating_add(1)
        }
    }

    /// Record an output whose driver was slow, now that it has opened. Even if
    /// the default has moved on meanwhile: the call can have stayed on this one.
    fn add_late<D: Devices<System = S>>(&mut self, devices: &mut D) {
        for capture in devices.late() {
            if let Err(error) = self.add(capture) {
                tracing::warn!(%error, "could not record an output that opened late");
            }
        }
    }

    fn open_default<D: Devices<System = S>>(
        &mut self,
        devices: &mut D,
        permit: &CapturePermit,
        role: OutputRole,
        missing: u32,
    ) {
        // Stop can have come while another output was opened.
        if self.captures_default(role) || !is_a_try(missing) || !permit.accepting() {
            return;
        }
        let opened = devices.system(role, permit.clone(), self.meter.clone());
        if let Err(error) = opened.and_then(|capture| self.add(capture)) {
            tracing::warn!(%error, ?role, "could not capture a default output");
        }
    }

    /// A call can have stayed on an output that is no longer the default. So
    /// that one is opened again too when its capture has ended, after a reset
    /// for instance, or once it is connected again.
    fn open_ended_again<D: Devices<System = S>>(
        &mut self,
        devices: &mut D,
        permit: &CapturePermit,
    ) {
        let (ended, open) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(Output::finished);
        self.open = open;
        for mut output in ended {
            output.ended = output.ended.saturating_add(1);
            let settled = output.capture.on_default_output(OutputRole::Ordinary)
                || output.capture.on_default_output(OutputRole::Calls)
                || self.captures(&output.capture);
            // Stop can have come while another output was opened.
            if !settled && permit.accepting() && is_a_try(output.ended) {
                let opened =
                    devices.system_again(&output.capture, permit.clone(), self.meter.clone());
                if let Err(error) = opened.and_then(|capture| self.add(capture)) {
                    // Ordinary: headphones that were put away stay away.
                    tracing::debug!(%error, "could not capture an earlier output again");
                }
            }
            if !self.captures(&output.capture) {
                self.open.push(output);
            }
        }
    }

    /// Start `capture`, unless its output is captured already: a driver that
    /// was slow can answer when the default has moved back.
    fn add(&mut self, capture: S) -> Result<(), String> {
        if !self.captures(&capture) {
            capture.play()?;
            self.open.push(Output::new(capture));
            self.changed = true;
        }
        Ok(())
    }

    /// The last look found no capture of the default output.
    pub(super) fn missing(&self) -> bool {
        self.missing > 0
    }

    /// The default output is not captured, and that is no passing moment.
    pub(super) fn lost(&self) -> bool {
        self.missing >= PATIENCE
    }

    /// What was played since the last drain, as one mono block at 16 kHz.
    ///
    /// `due` is how long a block has to be to end where the microphone does
    /// ([`kw_audio_core::MixFeed::due`]). `last` hands on all that is held.
    pub(super) fn drain(&mut self, due: Option<usize>, last: bool) -> Vec<f32> {
        if !self.changed {
            return self
                .open
                .first_mut()
                .map_or_else(Vec::new, Output::next_block);
        }
        let blocks: Vec<_> = self
            .open
            .iter_mut()
            .map(|output| (!output.playing, output.next_block()))
            .collect();
        // After a silent drain the mixer places the whole block, so the outputs
        // only have to end together. Silence in front of it would go to
        // transcribers that are paid by the second (KNEG-591).
        let longest_new = blocks.iter().map(|(_, block)| block.len()).max();
        let due = due.or(longest_new).unwrap_or(0);
        for (output, (starts, block)) in self.open.iter_mut().zip(blocks) {
            output.hold(starts, block, due);
        }
        let held = self.open.iter().map(|output| output.held.len());
        let longest = held.clone().max().unwrap_or(0);
        let several = held.filter(|held| *held > 0).count() > 1;
        // One alone goes on whole, and the mixer holds what it is ahead by.
        // Several are cut where the microphone ends, and each holds its rest.
        let length = if several && !last && due > 0 {
            due
        } else {
            longest
        };
        let mut block = vec![0.0; length];
        for output in &mut self.open {
            let ready = output.held.len().min(length);
            for (sum, sample) in block.iter_mut().zip(output.held.drain(..ready)) {
                *sum += sample;
            }
        }
        block
    }

    fn captures_default(&self, role: OutputRole) -> bool {
        self.open
            .iter()
            .any(|output| !output.capture.lost() && output.capture.on_default_output(role))
    }

    fn captures(&self, wanted: &S) -> bool {
        self.open
            .iter()
            .any(|output| !output.capture.lost() && output.capture.same_output(wanted))
    }
}

impl<S: Source> Output<S> {
    fn new(capture: S) -> Self {
        Self {
            capture,
            held: Vec::new(),
            playing: false,
            ended: 0,
        }
    }

    fn next_block(&mut self) -> Vec<f32> {
        let track = self.capture.drain();
        let block = wav::resample_to_target(
            &wav::to_mono(&track.samples, track.channels),
            track.sample_rate,
        );
        self.playing = !block.is_empty();
        block
    }

    /// Hold `block` until the microphone gets there.
    ///
    /// Sound that goes on follows what is held. Sound that `starts`, after a
    /// drain without any, ends with this drain: `due` samples from now.
    fn hold(&mut self, starts: bool, block: Vec<f32>, due: usize) {
        if starts && !block.is_empty() {
            let start = due.saturating_sub(block.len()).max(self.held.len());
            self.held.resize(start, 0.0);
        }
        self.held.extend(block);
    }

    /// Its device has gone, and all it recorded is handed on.
    fn finished(&self) -> bool {
        self.capture.lost() && !self.playing && self.held.is_empty()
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
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::Duration;

    use kw_audio_core::{LevelReader, LiveClock, MixFeed, Track};

    use super::*;

    /// What the microphone delivers in one drain.
    const SECOND: usize = 16_000;

    /// A computer with several outputs.
    #[derive(Clone, Default)]
    struct Computer(Arc<Mutex<State>>);

    #[derive(Default)]
    struct State {
        default: &'static str,
        /// The default for calls, when that is another one.
        for_calls: Option<&'static str>,
        /// What was played since the last drain: where, how loud, how long.
        played: Vec<(&'static str, f32, usize)>,
        /// No output can be opened.
        broken: bool,
        /// This output has opened since it was given up.
        late: Option<&'static str>,
        /// Not connected, or its driver hasn't answered.
        away: &'static str,
        tries: usize,
        /// The captures whose device has gone, by their number.
        gone: Vec<usize>,
        /// Stop comes while the next output is opened.
        stop: Option<CapturePermit>,
    }

    impl Computer {
        fn state(&self) -> MutexGuard<'_, State> {
            self.0.lock().unwrap()
        }

        fn default_for(&self, role: OutputRole) -> &'static str {
            let state = self.state();
            match role {
                OutputRole::Ordinary => state.default,
                OutputRole::Calls => state.for_calls.unwrap_or(state.default),
            }
        }

        fn open(&self, output: &'static str, meter: LevelMeter) -> Result<Loopback, String> {
            let mut state = self.state();
            state.tries += 1;
            if let Some(permit) = state.stop.take() {
                permit.close();
            }
            if state.broken || state.away == output {
                return Err("in use by another program".to_owned());
            }
            Ok(Loopback {
                computer: self.clone(),
                output,
                number: state.tries,
                meter,
            })
        }
    }

    struct Loopback {
        computer: Computer,
        output: &'static str,
        /// Which try opened it, from 1.
        number: usize,
        meter: LevelMeter,
    }

    impl Source for Loopback {
        fn play(&self) -> Result<(), String> {
            Ok(())
        }

        fn drain(&self) -> Track {
            let mut samples = Vec::new();
            for &(output, level, length) in &self.computer.state().played {
                if output == self.output {
                    samples.resize(samples.len() + length, level);
                }
            }
            Track::mono(samples)
        }

        fn lost(&self) -> bool {
            self.computer.state().gone.contains(&self.number)
        }

        fn level(&self) -> LevelReader {
            self.meter.reader()
        }

        fn device_name(&self) -> Option<&str> {
            None
        }

        fn on_default_output(&self, role: OutputRole) -> bool {
            self.computer.default_for(role) == self.output
        }

        fn same_output(&self, other: &Self) -> bool {
            self.output == other.output
        }
    }

    impl Devices for Computer {
        type Microphone = Loopback;
        type System = Loopback;

        fn microphone(
            &mut self,
            _name: Option<&str>,
            _permit: CapturePermit,
        ) -> Result<Loopback, String> {
            Err("this computer has no microphone".to_owned())
        }

        fn system(
            &mut self,
            role: OutputRole,
            _permit: CapturePermit,
            meter: LevelMeter,
        ) -> Result<Loopback, String> {
            self.open(self.default_for(role), meter)
        }

        fn system_again(
            &mut self,
            ended: &Loopback,
            _permit: CapturePermit,
            meter: LevelMeter,
        ) -> Result<Loopback, String> {
            self.open(ended.output, meter)
        }

        fn late(&mut self) -> Vec<Loopback> {
            let mut state = self.state();
            let Some(output) = state.late.take() else {
                return Vec::new();
            };
            // Counted as a try of its own, so that no other has its number.
            state.tries += 1;
            vec![Loopback {
                computer: self.clone(),
                output,
                number: state.tries,
                meter: LevelMeter::new(),
            }]
        }
    }

    /// The recorder as far as its outputs go, with a microphone that delivers
    /// a second of silence per drain.
    struct Meeting {
        computer: Computer,
        outputs: Outputs<Loopback>,
        permit: CapturePermit,
        mixer: MixFeed,
        recording: Vec<f32>,
        clock: LiveClock,
        /// System audio where the live transcript places it.
        live: Vec<f32>,
    }

    impl Meeting {
        fn on(output: &'static str) -> Self {
            let mut computer = Computer::default();
            computer.state().default = output;
            let permit = CapturePermit::default();
            assert!(permit.grant(Duration::from_secs(600)));
            let meter = LevelMeter::new();
            let capture = computer
                .system(OutputRole::Ordinary, permit.clone(), meter.clone())
                .unwrap();
            Self {
                computer,
                outputs: Outputs::new(capture, meter),
                permit,
                mixer: MixFeed::new(),
                recording: Vec::new(),
                clock: LiveClock::default(),
                live: Vec::new(),
            }
        }

        /// One drain, and the look at the outputs after it.
        fn drain(&mut self, played: &[(&'static str, f32, usize)]) {
            self.computer.state().played = played.to_vec();
            let microphone = vec![0.0; SECOND];
            let due = self.mixer.due(microphone.len());
            let block = self.outputs.drain(due, false);
            let (_, moved) = self.clock.tick(microphone.len(), block.len());
            if let Some(start) = moved {
                self.live.resize(usize::try_from(start).unwrap(), 0.0);
            }
            self.live.extend(&block);
            let mixed = self.mixer.push_tick(&microphone, &block);
            self.recording.extend(mixed);
            self.outputs.follow(&mut self.computer, &self.permit);
        }
    }

    /// How long each level lasts.
    fn runs(samples: &[f32]) -> Vec<(f32, usize)> {
        samples
            .chunk_by(|a, b| a == b)
            .map(|run| (run[0], run.len()))
            .collect()
    }

    #[test]
    fn a_new_default_output_is_heard_from_the_moment_it_took_over() {
        let mut meeting = Meeting::on("speakers");
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        // Headphones are connected a quarter into this second.
        meeting.computer.state().default = "headphones";
        meeting.drain(&[("speakers", 0.1, SECOND / 4)]);
        // Somebody talks from the middle of the next one.
        meeting.drain(&[("headphones", 0.2, SECOND / 2)]);
        meeting.drain(&[("headphones", 0.2, SECOND)]);
        meeting.drain(&[]);
        // The headphones are put away, and the last quarter is on the speakers.
        meeting.computer.state().default = "speakers";
        meeting.drain(&[("speakers", 0.1, SECOND / 4)]);
        meeting.drain(&[("speakers", 0.1, SECOND)]);

        assert_eq!(
            runs(&meeting.recording),
            [
                (0.1, 20_000),
                (0.0, 20_000),
                (0.2, 24_000),
                (0.0, 28_000),
                (0.1, 20_000),
            ]
        );
        assert_eq!(runs(&meeting.live), runs(&meeting.recording));
        assert_eq!(meeting.computer.state().tries, 2, "each output once");
    }

    #[test]
    fn two_outputs_at_once_are_added_and_the_last_drain_leaves_nothing_behind() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().default = "headphones";
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        // Each is a little ahead of the microphone.
        meeting.drain(&[
            ("speakers", 0.1, SECOND + 100),
            ("headphones", 0.2, SECOND + 200),
        ]);
        assert_eq!(
            runs(&meeting.recording),
            [(0.1, SECOND), (0.1 + 0.2, SECOND)]
        );

        meeting.computer.state().played.clear();
        let last = meeting.outputs.drain(Some(50), true);
        assert_eq!(runs(&last), [(0.1 + 0.2, 100), (0.2, 100)]);
    }

    /// KNEG-752: the call plays on the headset, because Windows gives calls to
    /// it, while everything else plays on the speakers.
    #[test]
    fn a_call_on_the_output_for_calls_is_recorded() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().for_calls = Some("headset");
        meeting.drain(&[]);
        meeting.drain(&[("headset", 0.2, SECOND)]);
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        assert_eq!(
            runs(&meeting.recording),
            [(0.0, SECOND), (0.2, SECOND), (0.1, SECOND)]
        );
        // Another headset takes over, and one output gets both.
        meeting.computer.state().for_calls = Some("earbuds");
        meeting.drain(&[]);
        meeting.drain(&[("earbuds", 0.3, SECOND)]);
        meeting.computer.state().for_calls = None;
        meeting.drain(&[]);
        assert_eq!(runs(&meeting.recording)[4], (0.3, SECOND));
        assert_eq!(meeting.computer.state().tries, 3, "each output once");
    }

    /// The call can be on the speakers, and then nothing is missing.
    #[test]
    fn an_output_for_calls_that_cannot_be_opened_is_tried_again_and_no_loss() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().for_calls = Some("headset");
        meeting.computer.state().away = "headset";
        let mut tried = Vec::new();
        for drain in 1..=12 {
            let before = meeting.computer.state().tries;
            meeting.drain(&[]);
            if meeting.computer.state().tries > before {
                tried.push(drain);
            }
            assert!(!meeting.outputs.missing(), "after drain {drain}");
        }
        assert_eq!(tried, [1, 2, 3, 5, 10]);
        meeting.computer.state().away = "";
        for _ in 0..3 {
            meeting.drain(&[]);
        }
        meeting.recording.clear();
        meeting.drain(&[("headset", 0.2, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.2, SECOND)]);
    }

    #[test]
    fn an_output_for_calls_whose_capture_ended_is_opened_again() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().for_calls = Some("headset");
        meeting.drain(&[]);
        meeting.computer.state().gone.push(2);
        meeting.drain(&[]);
        meeting.drain(&[("headset", 0.2, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.0, 2 * SECOND), (0.2, SECOND)]);
        assert_eq!(meeting.computer.state().tries, 3);
        assert_eq!(meeting.outputs.open.len(), 2);
    }

    /// Silence would be sent to a transcriber that is paid by the second.
    #[test]
    fn idle_outputs_hand_on_nothing() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().default = "headphones";
        meeting.drain(&[]);
        assert_eq!(meeting.outputs.open.len(), 2);
        assert!(meeting.outputs.drain(Some(SECOND), false).is_empty());
        // Nor is silence put in front of what starts later: the mixer places it.
        meeting.computer.state().played = vec![("headphones", 0.2, 100)];
        let due = meeting.mixer.due(SECOND);
        assert_eq!(meeting.outputs.drain(due, false).len(), 100);
    }

    #[test]
    fn an_output_that_cannot_be_opened_is_lost_and_tried_until_it_can() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().default = "headphones";
        meeting.computer.state().broken = true;
        let mut tried = Vec::new();
        for drain in 1..=20 {
            let before = meeting.computer.state().tries;
            meeting.drain(&[]);
            if meeting.computer.state().tries > before {
                tried.push(drain);
            }
            assert_eq!(meeting.outputs.lost(), drain >= 3, "after drain {drain}");
        }
        assert_eq!(tried, [1, 2, 3, 5, 10, 15, 20]);

        meeting.computer.state().broken = false;
        for _ in 0..5 {
            meeting.drain(&[]);
        }
        assert_eq!(meeting.outputs.open.len(), 2);
        meeting.drain(&[]);
        assert!(!meeting.outputs.lost());
    }

    /// A changed sample rate, for instance, ends the capture of an output that
    /// is still the default.
    #[test]
    fn an_output_whose_capture_ended_is_opened_again_and_its_meter_goes_on() {
        let mut meeting = Meeting::on("speakers");
        let level = meeting.outputs.open[0].capture.level();
        meeting.computer.state().gone.push(1);
        meeting.drain(&[]);
        assert_eq!(meeting.outputs.open.len(), 1, "the ended one is let go");
        assert_eq!(meeting.outputs.open[0].capture.number, 2);

        meeting.outputs.open[0].capture.meter.record(0.5);
        assert!(level.take().is_some_and(|level| level > 0.0));
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.0, SECOND), (0.1, SECOND)]);
        assert!(!meeting.outputs.lost());
    }

    /// A headset that is taken out and put back is the same output to Windows,
    /// and its earlier capture is dead.
    #[test]
    fn an_output_that_went_away_and_came_back_is_opened_again() {
        let mut meeting = Meeting::on("headphones");
        meeting.computer.state().gone.push(1);
        meeting.computer.state().default = "speakers";
        meeting.drain(&[]);
        meeting.computer.state().default = "headphones";
        meeting.drain(&[]);
        meeting.drain(&[("headphones", 0.2, SECOND)]);
        assert_eq!(meeting.computer.state().tries, 3);
        assert_eq!(runs(&meeting.recording), [(0.0, 2 * SECOND), (0.2, SECOND)]);
    }

    /// What it still delivers is kept, and doesn't hold up the new capture.
    /// Nor is the output opened once more when that has been handed on: two
    /// captures of one output would make the others twice as loud.
    #[test]
    fn an_output_whose_capture_ends_while_it_plays_is_opened_again_at_once() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().gone.push(1);
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        assert_eq!(meeting.computer.state().tries, 2);
        assert_eq!(runs(&meeting.recording), [(0.1, SECOND)]);
        for _ in 0..6 {
            meeting.drain(&[]);
        }
        assert_eq!(meeting.outputs.open.len(), 1);
        assert_eq!(meeting.computer.state().tries, 2);
    }

    /// The call stays on the headset that was chosen in the call app while the
    /// computer plays on the screen, and the headset is reset.
    #[test]
    fn an_earlier_output_whose_capture_ended_is_opened_again() {
        let mut meeting = Meeting::on("headset");
        meeting.computer.state().default = "screen";
        meeting.drain(&[("headset", 0.1, SECOND)]);
        assert_eq!(meeting.computer.state().tries, 2, "the screen as well");
        meeting.computer.state().gone.push(1);
        meeting.drain(&[]);
        meeting.drain(&[("headset", 0.1, SECOND)]);
        assert_eq!(
            runs(&meeting.recording),
            [(0.1, SECOND), (0.0, SECOND), (0.1, SECOND)]
        );
        assert_eq!(meeting.computer.state().tries, 3);
        assert_eq!(meeting.outputs.open.len(), 2);
    }

    /// An output that is put away for good is no loss to report, because the
    /// computer plays on another one that is recorded.
    #[test]
    fn an_earlier_output_that_is_away_is_opened_once_it_is_back() {
        let mut meeting = Meeting::on("headset");
        meeting.computer.state().default = "screen";
        meeting.drain(&[]);
        meeting.computer.state().gone.push(1);
        meeting.computer.state().away = "headset";
        let mut tried = Vec::new();
        for drain in 1..=12 {
            let before = meeting.computer.state().tries;
            meeting.drain(&[]);
            if meeting.computer.state().tries > before {
                tried.push(drain);
            }
            assert!(!meeting.outputs.missing(), "after drain {drain}");
        }
        assert_eq!(tried, [1, 2, 3, 5, 10]);

        meeting.computer.state().away = "";
        for _ in 0..3 {
            meeting.drain(&[]);
        }
        meeting.recording.clear();
        meeting.drain(&[("headset", 0.1, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.1, SECOND)]);
        assert_eq!(meeting.outputs.open.len(), 2);
    }

    /// A driver that was slow can answer when the default has moved back.
    #[test]
    fn no_output_is_captured_twice_when_a_driver_answers_late() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().late = Some("speakers");
        meeting.drain(&[]);
        assert_eq!(meeting.outputs.open.len(), 1);
        meeting.drain(&[("speakers", 0.1, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.0, SECOND), (0.1, SECOND)]);
    }

    /// The computer plays on another output by then, but the call can have
    /// stayed on that one.
    #[test]
    fn an_output_that_opens_late_is_recorded_after_the_default_has_moved_on() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().default = "headset";
        meeting.computer.state().away = "headset";
        meeting.drain(&[]);
        meeting.computer.state().default = "screen";
        meeting.drain(&[]);
        assert_eq!(meeting.outputs.open.len(), 2, "the screen");
        meeting.computer.state().late = Some("headset");
        meeting.computer.state().away = "";
        meeting.drain(&[]);
        meeting.drain(&[("headset", 0.1, SECOND)]);
        assert_eq!(runs(&meeting.recording), [(0.0, 3 * SECOND), (0.1, SECOND)]);
    }

    /// Whether an output has really started shows only at the next look. One
    /// that ends at once would otherwise never be said to be lost.
    #[test]
    fn an_output_that_opens_late_is_missing_until_the_next_look() {
        let mut meeting = Meeting::on("speakers");
        meeting.computer.state().default = "headset";
        meeting.computer.state().away = "headset";
        meeting.drain(&[]);
        for drain in [2, 4, 6] {
            meeting.computer.state().late = Some("headset");
            meeting.drain(&[]);
            assert_eq!(meeting.outputs.lost(), drain >= 3, "after drain {drain}");
            let capture = meeting.computer.state().tries;
            meeting.computer.state().gone.push(capture);
            meeting.drain(&[]);
            assert!(meeting.outputs.lost(), "after drain {}", drain + 1);
        }

        meeting.computer.state().late = Some("headset");
        meeting.drain(&[]);
        assert!(meeting.outputs.lost());
        meeting.drain(&[]);
        assert!(!meeting.outputs.missing());
    }

    #[test]
    fn nothing_is_opened_once_the_recording_is_closed() {
        let mut meeting = Meeting::on("speakers");
        meeting.permit.close();
        meeting.computer.state().default = "headphones";
        meeting.drain(&[]);
        assert_eq!(meeting.computer.state().tries, 1);
    }

    /// Opening an output can take a while, and Stop waits for it.
    #[test]
    fn a_stop_while_an_output_is_opened_leaves_the_earlier_one_closed() {
        let mut meeting = Meeting::on("headset");
        meeting.computer.state().gone.push(1);
        meeting.computer.state().default = "screen";
        meeting.computer.state().stop = Some(meeting.permit.clone());
        meeting.computer.state().for_calls = Some("earbuds");
        meeting.drain(&[]);
        assert_eq!(meeting.computer.state().tries, 2, "the screen alone");
    }
}
