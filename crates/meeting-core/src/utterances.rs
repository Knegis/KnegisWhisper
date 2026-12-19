//! One best text per utterance, assembled where the provider's identity still
//! exists.
//!
//! # Why here
//!
//! The three cloud readers used to keep every transcript frame they forwarded,
//! partials included, and `finish` handed the lot to the saved note. When the
//! whole-recording pass failed, `running_segments` in the desktop app saved
//! each of those frames as its own row: a sentence arrived once per partial
//! and once more as its final (review finding X-3). Nothing downstream can undo
//! that. By the time a frame is a [`TranscriptEvent`] the provider's own
//! utterance identity is gone, and interleaved deltas, or the same words
//! genuinely said twice, cannot be told apart from a revision.
//!
//! So each reader hands its frames to one [`Utterances`] store per session,
//! keyed by the provider's own identity for the utterance, and `finish` returns
//! one entry per utterance: the final where there was one, otherwise the last
//! text heard.
//!
//! # Identity
//!
//! A key is the provider's own string, compared for equality and never
//! interpreted. It is scoped by capture and by socket generation, because an
//! OpenAI rotation opens new sockets that may reuse item IDs. A key longer than
//! [`MAX_KEY_BYTES`] counts as none. Receipt time, speaker and text are never
//! used as identity.
//!
//! A frame with no identity (an *anonymous* frame) is forwarded live exactly
//! as before. It is not retained on a capture that carries identities: without
//! one, a replayed final and a second utterance with the same words cannot be
//! told apart, and nor can a late final and a new turn (review finding X-R12).
//! Each stretch of anonymous frames that carried text is counted as an
//! unresolved loss instead.
//!
//! **A capture with no identities at all** keeps today's behaviour rather than
//! losing everything (review finding X-R19): its anonymous finals are retained
//! in order, with the text heard since the last of them as one unfinished
//! entry, and the saved note says it is the running transcript. Without this, a
//! provider whose frames this client cannot identify would end a meeting with
//! no typed notes and a failed whole pass as `NothingTranscribed`, the sentence
//! a quiet room gets. A stricter outcome, failing the meeting explicitly, would
//! change finalisation in `meeting.rs`, which belongs to the recording-chain
//! work rather than to the readers.
//!
//! # What is retained, and what it costs
//!
//! The live stream keeps its own cumulative limit ([`TranscriptBudget`]). The
//! retained store has its own pair of ceilings, the same numbers: a slot costs
//! one event plus its text, speaker and key bytes, and a revision refunds the
//! old charge and reserves the new one. A revision the store refuses leaves the
//! slot and the counters exactly as they were.
//!
//! # Gaps
//!
//! `MeetingTranscript::gaps` counts unresolved losses in the saved transcript,
//! decided at [`Utterances::finish`]. A refusal is not a loss in itself: a
//! preview refused for size and then superseded by a final that fits loses
//! nothing. The losses are, per capture stretch:
//!
//! - a key whose latest refused revision nothing retained superseded (for an
//!   appending provider, only a final supersedes it);
//! - a refused new key that never got a slot afterwards. Up to
//!   [`REFUSED_KEYS_REMEMBERED`] such keys are remembered per capture, so a
//!   later final that fits resolves its own refusal. Past that bound, a stretch
//!   in which a new key was refused and could not be remembered counts as one
//!   loss whether or not that utterance's final fitted later, so the count can
//!   overstate. It is a *possible* loss, which is why the user-visible sentence
//!   says the audio "may be" missing;
//! - on a capture that carries identities, a stretch of anonymous frames that
//!   carried text.
//!
//! Live-only refusals are not gaps, because the saved text is not missing.
//! They are counted in the debug line instead.
//!
//! # Debug lines
//!
//! At `finish`, content-free `tracing::debug!` lines, enabled with
//! `KNEGISWHISPER_LOG=kw_meeting_core=debug`: one per keyed utterance (its
//! capture, revision count, terminal state and the 1-based row it became in the
//! saved order, review finding X-R22), and one per capture (anonymous frames and
//! how many carried text, empty frames, live refusals, retained refusals and
//! unresolved losses). No text, speaker or key is ever logged.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc;

use crate::transcript_budget::{TranscriptBudget, MAX_TRANSCRIPT_BYTES, MAX_TRANSCRIPT_EVENTS};
use crate::{AudioSource, TranscriptEvent};

/// The longest provider identity treated as one. A longer key counts as none.
pub(crate) const MAX_KEY_BYTES: usize = 256;

/// How many refused new keys each capture remembers, so a later final that
/// fits can resolve its own refusal. See the module documentation on what the
/// gap count means once this is used up.
pub(crate) const REFUSED_KEYS_REMEMBERED: usize = 64;

/// How many distinct lost stretches each capture remembers by number before it
/// only counts them. Beyond this a stretch may be counted twice, which can only
/// overstate a count that already says "may be".
const LOST_STRETCHES_REMEMBERED: usize = 4_096;

/// What a frame does to its utterance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Revision {
    /// Text to append: OpenAI's deltas, whitespace included.
    AppendDelta,
    /// The utterance's text so far, replacing the previous preview: AssemblyAI
    /// and Deepgram.
    ReplacePreview,
    /// The provider's settled text for the utterance.
    SetFinal,
}

impl Revision {
    /// For a provider whose partials are deltas to append.
    pub(crate) const fn delta_or_final(is_final: bool) -> Self {
        if is_final {
            Self::SetFinal
        } else {
            Self::AppendDelta
        }
    }

    /// For a provider whose partials replace the previous one.
    pub(crate) const fn preview_or_final(is_final: bool) -> Self {
        if is_final {
            Self::SetFinal
        } else {
            Self::ReplacePreview
        }
    }

    const fn is_final(self) -> bool {
        matches!(self, Self::SetFinal)
    }
}

/// One transcript frame, as a reader parsed it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Frame {
    pub(crate) text: String,
    pub(crate) speaker: Option<String>,
    /// The provider's identity for the utterance, if the frame carried one.
    pub(crate) key: Option<String>,
    pub(crate) revision: Revision,
}

/// One socket's reader: where its frames go, live and retained.
#[derive(Debug)]
pub(crate) struct Reader {
    pub(crate) source: AudioSource,
    /// This socket's generation in the session, from [`Utterances::generation`].
    pub(crate) generation: u32,
    /// The live stream's own cumulative limit.
    pub(crate) budget: Arc<TranscriptBudget>,
    pub(crate) store: Arc<Utterances>,
    pub(crate) live: Option<mpsc::UnboundedSender<TranscriptEvent>>,
}

impl Reader {
    /// Forward one frame live, exactly as the readers always have, then keep
    /// its best text.
    ///
    /// The live stream is unchanged: the same payload, order and whitespace
    /// filter, and the same admission before forwarding. The retained store is
    /// separate, so it may keep a final that fits after the live limit is
    /// reached.
    pub(crate) fn receive(&self, frame: Frame, at: f64) {
        if !frame.text.trim().is_empty() {
            let event = TranscriptEvent {
                text: frame.text.clone(),
                is_final: frame.revision.is_final(),
                timestamp: at,
                speaker: frame.speaker.clone(),
                source: self.source,
            };
            if self.budget.admit(&event) {
                if let Some(sink) = &self.live {
                    // A closed receiver is not a reason to stop reading: the
                    // transcript is still being kept.
                    let _ = sink.send(event);
                }
            } else {
                self.store.live_refused(self.source);
            }
        }
        self.store.apply(self.source, self.generation, frame, at);
    }
}

/// Everything one session's readers have retained, shared by both captures.
///
/// One lock for the slots and the counters, so a slot and its charge always
/// change together whichever reader gets there first.
#[derive(Debug, Default)]
pub(crate) struct Utterances {
    store: Mutex<Store>,
}

/// What [`Utterances::finish`] hands back.
#[derive(Debug, Default)]
pub(crate) struct Finished {
    /// One event per utterance, in order of first arrival across both captures.
    pub(crate) events: Vec<TranscriptEvent>,
    /// Unresolved losses in those events. See the module documentation.
    pub(crate) gaps: u32,
}

impl Utterances {
    fn lock(&self) -> MutexGuard<'_, Store> {
        // A reader that panicked mid-update leaves nothing half-charged worth
        // refusing the rest of the meeting over.
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new socket generation, for a socket about to open.
    pub(crate) fn generation(&self) -> u32 {
        let mut store = self.lock();
        store.generations = store.generations.saturating_add(1);
        store.generations
    }

    /// Keep one frame's best text.
    pub(crate) fn apply(&self, source: AudioSource, generation: u32, frame: Frame, at: f64) {
        self.lock().apply(source, generation, frame, at);
    }

    /// The live stream refused a frame. Counted, not a gap.
    pub(crate) fn live_refused(&self, source: AudioSource) {
        let mut store = self.lock();
        let counts = &mut store.capture_mut(source).counts;
        counts.live_refusals = counts.live_refusals.saturating_add(1);
    }

    /// Take everything retained, once. A second call finds nothing.
    pub(crate) fn finish(&self) -> Finished {
        let store = std::mem::take(&mut *self.lock());
        store.finish()
    }

    /// Forget everything: the session was cancelled.
    pub(crate) fn clear(&self) {
        *self.lock() = Store::default();
    }
}

/// An utterance's identity: the provider's key, scoped by capture and socket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Identity {
    capture: u8,
    generation: u32,
    key: String,
}

const fn capture_index(source: AudioSource) -> u8 {
    match source {
        AudioSource::Mic => 0,
        AudioSource::System => 1,
    }
}

/// One utterance, or one entry of an unidentified capture's running text.
#[derive(Debug)]
struct Slot {
    source: AudioSource,
    /// `None` for an anonymous entry, kept only while its capture has shown no
    /// identities at all.
    key: Option<String>,
    text: String,
    speaker: Option<String>,
    /// The first meaningful frame's time, in seconds from the session's start.
    timestamp: f64,
    finished: bool,
    revisions: u32,
    /// The capture stretch of the latest refused revision that nothing retained
    /// has superseded since.
    refused_in: Option<u32>,
    /// An anonymous entry released once its capture showed identities. Its
    /// charge is refunded and it is never returned.
    released: bool,
}

impl Slot {
    /// What this slot is charged, in bytes.
    fn cost(&self) -> usize {
        cost(
            &self.text,
            self.speaker.as_deref(),
            self.key.as_deref().unwrap_or_default(),
        )
    }
}

fn cost(text: &str, speaker: Option<&str>, key: &str) -> usize {
    text.len()
        .saturating_add(speaker.map_or(0, str::len))
        .saturating_add(key.len())
}

/// A new key the store refused, remembered so a later final can resolve it.
#[derive(Debug)]
struct RefusedKey {
    generation: u32,
    key: String,
    stretch: u32,
}

/// Content-free counts for the debug line.
#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    anonymous: u32,
    anonymous_with_text: u32,
    empty: u32,
    live_refusals: u32,
    retained_refusals: u32,
}

/// Stretch numbers remembered up to a bound, and counted past it.
#[derive(Debug, Default)]
struct Stretches {
    remembered: BTreeSet<u32>,
    untracked: u32,
    last_untracked: Option<u32>,
}

impl Stretches {
    fn mark(&mut self, stretch: u32) {
        if self.remembered.contains(&stretch) || self.last_untracked == Some(stretch) {
            return;
        }
        if self.remembered.len() < LOST_STRETCHES_REMEMBERED {
            self.remembered.insert(stretch);
        } else {
            self.untracked = self.untracked.saturating_add(1);
            self.last_untracked = Some(stretch);
        }
    }
}

/// One capture's bookkeeping.
#[derive(Debug, Default)]
struct Capture {
    /// Whether any keyed utterance from this capture has a slot.
    keyed: bool,
    /// The anonymous entry still being spoken, while the capture is unidentified.
    tail: Option<usize>,
    in_anonymous_run: bool,
    anonymous_runs: u32,
    /// The current refusal stretch, and whether it is still open.
    stretch: u32,
    dropping: bool,
    refused_keys: Vec<RefusedKey>,
    /// Stretches with a refused new key that could not be remembered.
    lost: Stretches,
    /// Stretches with a refused anonymous entry, which count only while the
    /// capture stays unidentified.
    anonymous_lost: Stretches,
    counts: Counts,
}

impl Capture {
    /// The store refused something from this capture: the stretch it belongs to.
    fn refused(&mut self) -> u32 {
        if !self.dropping {
            self.dropping = true;
            self.stretch = self.stretch.saturating_add(1);
        }
        self.counts.retained_refusals = self.counts.retained_refusals.saturating_add(1);
        self.stretch
    }

    /// Something from this capture was retained, which ends the stretch.
    fn admitted(&mut self) {
        self.dropping = false;
    }

    fn take_refused(&mut self, generation: u32, key: &str) -> Option<u32> {
        let found = self
            .refused_keys
            .iter()
            .position(|refused| refused.generation == generation && refused.key == key)?;
        Some(self.refused_keys.swap_remove(found).stretch)
    }

    fn remember_refused(&mut self, generation: u32, key: String, stretch: u32) {
        if self.refused_keys.len() < REFUSED_KEYS_REMEMBERED {
            self.refused_keys.push(RefusedKey {
                generation,
                key,
                stretch,
            });
        } else {
            self.lost.mark(stretch);
        }
    }
}

#[derive(Debug, Default)]
struct Store {
    slots: Vec<Slot>,
    index: HashMap<Identity, usize>,
    bytes: usize,
    events: usize,
    mic: Capture,
    system: Capture,
    generations: u32,
}

impl Store {
    const fn capture_mut(&mut self, source: AudioSource) -> &mut Capture {
        match source {
            AudioSource::Mic => &mut self.mic,
            AudioSource::System => &mut self.system,
        }
    }

    const fn capture(&self, source: AudioSource) -> &Capture {
        match source {
            AudioSource::Mic => &self.mic,
            AudioSource::System => &self.system,
        }
    }

    /// Move a slot's charge from `old` bytes to `new`, adding `slots` new slots.
    /// Refuses, changing nothing, past either ceiling.
    fn charge(&mut self, slots: usize, old: usize, new: usize) -> bool {
        let Some(bytes) = self
            .bytes
            .checked_sub(old)
            .and_then(|bytes| bytes.checked_add(new))
        else {
            return false;
        };
        let Some(events) = self.events.checked_add(slots) else {
            return false;
        };
        if bytes > MAX_TRANSCRIPT_BYTES || events > MAX_TRANSCRIPT_EVENTS {
            return false;
        }
        self.bytes = bytes;
        self.events = events;
        true
    }

    fn apply(&mut self, source: AudioSource, generation: u32, frame: Frame, at: f64) {
        match frame.key.clone().filter(|key| key.len() <= MAX_KEY_BYTES) {
            Some(key) => {
                let id = Identity {
                    capture: capture_index(source),
                    generation,
                    key,
                };
                self.keyed(source, id, frame, at);
            }
            None => self.anonymous(source, frame, at),
        }
    }

    fn keyed(&mut self, source: AudioSource, id: Identity, frame: Frame, at: f64) {
        let blank = frame.text.trim().is_empty();
        let capture = self.capture_mut(source);
        // A frame with an identity ends a run of anonymous ones.
        capture.in_anonymous_run = false;
        if blank {
            capture.counts.empty = capture.counts.empty.saturating_add(1);
        }
        match self.index.get(&id).copied() {
            Some(index) => self.revise(source, index, frame, blank),
            // An unseen key with nothing in it: silence consumes nothing.
            None if blank => {}
            None => self.insert(source, id, frame, at),
        }
    }

    /// A frame for an utterance that already has a slot.
    fn revise(&mut self, source: AudioSource, index: usize, frame: Frame, blank: bool) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        // A late partial after the final is ignored. A repeated final is not.
        if slot.finished && !frame.revision.is_final() {
            return;
        }
        if blank {
            match frame.revision {
                // The spaces between words, inside an item already speaking.
                Revision::AppendDelta if !frame.text.is_empty() => {
                    self.append(source, index, &frame.text);
                }
                // An empty final settles the utterance with the last text heard.
                Revision::SetFinal => self.settle(index, true),
                // An empty preview leaves the text as it was, so speech, then
                // an empty preview, then a disconnect keeps the speech.
                Revision::AppendDelta | Revision::ReplacePreview => {}
            }
            return;
        }
        match frame.revision {
            Revision::AppendDelta => self.append(source, index, &frame.text),
            Revision::ReplacePreview | Revision::SetFinal => self.replace(source, index, frame),
        }
    }

    /// Mark a slot final, counting the frame that did it as a revision when it
    /// changed nothing else.
    fn settle(&mut self, index: usize, counts_as_revision: bool) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.finished = true;
            if counts_as_revision {
                slot.revisions = slot.revisions.saturating_add(1);
            }
        }
        for capture in [&mut self.mic, &mut self.system] {
            if capture.tail == Some(index) {
                capture.tail = None;
            }
        }
    }

    /// Append to a slot's text, checking the size before allocating.
    fn append(&mut self, source: AudioSource, index: usize, text: &str) {
        let Some(old) = self.slots.get(index).map(Slot::cost) else {
            return;
        };
        let new = old.saturating_add(text.len());
        if self.charge(0, old, new) {
            if let Some(slot) = self.slots.get_mut(index) {
                slot.text.reserve_exact(text.len());
                slot.text.push_str(text);
                slot.revisions = slot.revisions.saturating_add(1);
                // An appended delta does not supersede a refused one: the
                // refused words are still missing from the middle.
            }
            self.capture_mut(source).admitted();
        } else {
            self.refuse_revision(source, index);
        }
    }

    /// Replace a slot's text with a preview or a final.
    fn replace(&mut self, source: AudioSource, index: usize, frame: Frame) {
        let Some(slot) = self.slots.get(index) else {
            return;
        };
        let old = slot.cost();
        let new = cost(
            &frame.text,
            frame.speaker.as_deref(),
            slot.key.as_deref().unwrap_or_default(),
        );
        if self.charge(0, old, new) {
            let finishes = frame.revision.is_final();
            if let Some(slot) = self.slots.get_mut(index) {
                // Assigned rather than truncated, so a shrunk string does not
                // keep the capacity of a long preview.
                slot.text = frame.text;
                slot.speaker = frame.speaker;
                slot.revisions = slot.revisions.saturating_add(1);
                slot.refused_in = None;
            }
            if finishes {
                self.settle(index, false);
            }
            self.capture_mut(source).admitted();
        } else {
            self.refuse_revision(source, index);
        }
    }

    fn refuse_revision(&mut self, source: AudioSource, index: usize) {
        let stretch = self.capture_mut(source).refused();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.refused_in = Some(stretch);
        }
    }

    /// A first frame with text for a key.
    fn insert(&mut self, source: AudioSource, id: Identity, frame: Frame, at: f64) {
        let charge = cost(&frame.text, frame.speaker.as_deref(), &id.key);
        let pending = self
            .capture_mut(source)
            .take_refused(id.generation, &id.key);
        if self.charge(1, 0, charge) {
            // A preview or a final supersedes the refused text. A delta does
            // not: the refused delta's words are missing from the start.
            let refused_in = match frame.revision {
                Revision::AppendDelta => pending,
                Revision::ReplacePreview | Revision::SetFinal => None,
            };
            let index = self.slots.len();
            self.slots.push(Slot {
                source,
                key: Some(id.key.clone()),
                text: frame.text,
                speaker: frame.speaker,
                timestamp: at,
                finished: frame.revision.is_final(),
                revisions: 1,
                refused_in,
                released: false,
            });
            self.index.insert(id, index);
            let capture = self.capture_mut(source);
            capture.admitted();
            if !capture.keyed {
                capture.keyed = true;
                self.release_anonymous(source);
            }
        } else {
            let capture = self.capture_mut(source);
            let stretch = capture.refused();
            capture.remember_refused(id.generation, id.key, stretch);
        }
    }

    /// The capture has shown identities, so its anonymous running text will
    /// never be returned. Refund it.
    fn release_anonymous(&mut self, source: AudioSource) {
        let mut refund_bytes = 0_usize;
        let mut refund_slots = 0_usize;
        for slot in self
            .slots
            .iter_mut()
            .filter(|slot| slot.source == source && slot.key.is_none() && !slot.released)
        {
            refund_bytes = refund_bytes.saturating_add(slot.cost());
            refund_slots = refund_slots.saturating_add(1);
            slot.released = true;
            slot.text = String::new();
            slot.speaker = None;
        }
        self.bytes = self.bytes.saturating_sub(refund_bytes);
        self.events = self.events.saturating_sub(refund_slots);
        self.capture_mut(source).tail = None;
    }

    fn anonymous(&mut self, source: AudioSource, frame: Frame, at: f64) {
        let blank = frame.text.trim().is_empty();
        let capture = self.capture_mut(source);
        capture.counts.anonymous = capture.counts.anonymous.saturating_add(1);
        let tail = capture.tail.filter(|_| !capture.keyed);
        if blank {
            capture.counts.empty = capture.counts.empty.saturating_add(1);
            // The unidentified capture's running entry follows the keyed rules.
            if let Some(tail) = tail {
                match frame.revision {
                    Revision::AppendDelta if !frame.text.is_empty() => {
                        self.append(source, tail, &frame.text);
                    }
                    Revision::SetFinal => self.settle(tail, true),
                    Revision::AppendDelta | Revision::ReplacePreview => {}
                }
            }
            return;
        }
        capture.counts.anonymous_with_text = capture.counts.anonymous_with_text.saturating_add(1);
        if !capture.in_anonymous_run {
            capture.in_anonymous_run = true;
            capture.anonymous_runs = capture.anonymous_runs.saturating_add(1);
        }
        if capture.keyed {
            // Never retained on a capture that carries identities.
            return;
        }
        match tail {
            Some(tail) => match frame.revision {
                Revision::AppendDelta => self.append(source, tail, &frame.text),
                Revision::ReplacePreview | Revision::SetFinal => {
                    self.replace(source, tail, frame);
                }
            },
            None => {
                let charge = cost(&frame.text, frame.speaker.as_deref(), "");
                if self.charge(1, 0, charge) {
                    let index = self.slots.len();
                    let finished = frame.revision.is_final();
                    self.slots.push(Slot {
                        source,
                        key: None,
                        text: frame.text,
                        speaker: frame.speaker,
                        timestamp: at,
                        finished,
                        revisions: 1,
                        refused_in: None,
                        released: false,
                    });
                    let capture = self.capture_mut(source);
                    capture.admitted();
                    if !finished {
                        capture.tail = Some(index);
                    }
                } else {
                    let capture = self.capture_mut(source);
                    let stretch = capture.refused();
                    capture.anonymous_lost.mark(stretch);
                }
            }
        }
    }

    /// Unresolved losses on one capture. See the module documentation.
    fn losses(&self, source: AudioSource) -> u32 {
        let capture = self.capture(source);
        let mut stretches = capture.lost.remembered.clone();
        stretches.extend(capture.refused_keys.iter().map(|refused| refused.stretch));
        stretches.extend(
            self.slots
                .iter()
                .filter(|slot| slot.source == source && !slot.released)
                .filter_map(|slot| slot.refused_in),
        );
        let mut untracked = capture.lost.untracked;
        let mut anonymous = 0;
        if capture.keyed {
            anonymous = capture.anonymous_runs;
        } else {
            stretches.extend(capture.anonymous_lost.remembered.iter().copied());
            untracked = untracked.saturating_add(capture.anonymous_lost.untracked);
        }
        u32::try_from(stretches.len())
            .unwrap_or(u32::MAX)
            .saturating_add(untracked)
            .saturating_add(anonymous)
    }

    fn finish(self) -> Finished {
        let gaps = self
            .losses(AudioSource::Mic)
            .saturating_add(self.losses(AudioSource::System));

        let mut events = Vec::with_capacity(self.slots.len());
        for slot in self.slots {
            if slot.released || slot.text.trim().is_empty() {
                continue;
            }
            let row = events.len().saturating_add(1);
            if slot.key.is_some() {
                tracing::debug!(
                    capture = slot.source.label(),
                    revisions = slot.revisions,
                    terminal = if slot.finished { "final" } else { "unfinished" },
                    row,
                    "a cloud utterance at the end of the meeting"
                );
            }
            events.push(TranscriptEvent {
                text: slot.text,
                is_final: slot.finished,
                timestamp: slot.timestamp,
                speaker: slot.speaker,
                source: slot.source,
            });
        }

        for (source, capture) in [
            (AudioSource::Mic, &self.mic),
            (AudioSource::System, &self.system),
        ] {
            let counts = capture.counts;
            tracing::debug!(
                capture = source.label(),
                identified = capture.keyed,
                anonymous_frames = counts.anonymous,
                anonymous_with_text = counts.anonymous_with_text,
                empty_frames = counts.empty,
                live_refusals = counts.live_refusals,
                retained_refusals = counts.retained_refusals,
                "a cloud capture at the end of the meeting"
            );
        }

        Finished { events, gaps }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;
