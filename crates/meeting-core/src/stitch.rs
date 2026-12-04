//! One copy of the words two overlapping windows share (KNEG-542).
//!
//! The `local` provider sends a five-second window every three seconds, so the
//! last two seconds of one window are the first two of the next, and whisper
//! transcribes them twice. Shown as they came, the live transcript repeated
//! about two seconds of words at every seam.
//!
//! # How a seam is closed
//!
//! The end of the previous window's words is laid over the start of the new
//! window's, and the best overlay wins: most words the same, fewest different.
//! The idea is the one CrisperWhisper's `chunked_lcs` and Hugging Face's chunked
//! pipeline use; none of their code is here. Edge words may match as fragments,
//! and an overlay need only mostly agree because whisper can hear an edge two ways.
//! After the last agreeing position, the new window's words are always new.
//! Agreement means equal plain forms, a prefix either way when both have at
//! least two characters, or the previous word ending with the first new word.
//!
//! When both windows have speech spans, a join needs at least 0.2 s of speech
//! in their shared zone in each window. The smaller coverage bounds the overlay
//! at five words per second plus two words for the detector's uncertain edges.
//! Held words inside that overlay take the new window's version. With either
//! window's speech unknown, there is no length bound, but held words are replaced
//! only when their plain forms confirm each other, as a group or word by word.
//! A run of unconfirmed held words is shown before the new words at those positions.
//! Without group confirmation, held words after the last agreeing position
//! are kept as heard before the new words there. Otherwise the new words start
//! at the first held position or after the last agreement, whichever is earlier.
//! New words still wait when this window's own edge holds them.
//!
//! The last two words wait for the next window unless this is the last window,
//! or known speech ended at least 0.3 s before its edge. Without a join, held
//! words are shown as heard before the new window. Silence and the end flush them.
//! The returned words carry their beginning's time: the previous held words'
//! estimate after a join or flush, otherwise the first speech span or window start.
//!
//! # Why this joins on text and not on word times
//!
//! The issue proposed joining on the word times local whisper returns
//! (KNEG-408). Measured on 2026-12-01 with `ggml-base` and the pinned server
//! (`tests/live_stitch.rs`), on 56 s of synthesised English with three pauses,
//! which one pass over the whole recording hears as 125 words:
//!
//! | live view, as first built | words shown |
//! | --- | --- |
//! | the windows as they came | 210 |
//! | joined on text, bounded by word times | 134 |
//! | joined on text alone | 125 |
//!
//! Word times inside a five-second window were off by up to about a second.
//! Used to bound which words may be overlaid, they cut correct overlays short
//! three times in eighteen windows, each time a repeated phrase. Asking for
//! them also costs `verbose_json`: 1.4 to 1.8 s a window against 0.7 to 0.9 s,
//! over five runs, with a three-second hop to fit in. So the live windows are
//! still asked for text only, and the bounded join was not kept.
//!
//! # Measured as it is now
//!
//! That first join counted well and still lost words: it dropped held words
//! an overlay disagreed with, and skipped new words opposite the disagreeing
//! end of one. The rules above replaced it. The same test, the same day, on
//! the same passage and on the test fixture four times over (22 s with no
//! silence, 64 words in one pass):
//!
//! | live view | passage | fixture |
//! | --- | --- | --- |
//! | one pass over the whole recording | 125 | 64 |
//! | the windows as they came | 210 | 98 |
//! | joined, speech finder attached | 126 | 66 |
//! | joined, no speech finder | 128 | 71 |
//!
//! With the finder, nothing the one pass heard is missing, both "Okay"s either
//! side of a three-second pause among them; the windows heard three words of
//! the passage differently ("3 weeks", "the size", "road map"). The words over
//! are "road map" as two words, and in the fixture "to the", which a window
//! invented at its edge ("jumps over to the next one"). Without the
//! finder the words over are held words the next window heard differently,
//! shown beside what it heard: "of this site. the size", "and Delay.
//! deliver", "local trends. transcription", "brown fog. fox".
//!
//! # What text alone cannot tell
//!
//! Without speech spans, the same word on both sides of a short pause reads
//! as one word heard twice and is shown once. Two similar utterances can also
//! join: "we should agree on the budget now" then "we should agree on the
//! schedule next" shows "we should agree on the budget now schedule next".
//! Unconfirmed held words survive, but the repeated opening cannot be recovered
//! from text alone. Known speech on separate sides of a pause prevents that join.
//! One synthesised voice, one fixture and one model is what was measured; a real
//! room, two people, another language or a larger model was not. Nor was the
//! case the speech spans were added for, two similar utterances in consecutive
//! windows: that rests on the unit tests below.

use kw_transcription_core::speech::Span;

/// Two edge words wait for confirmation because a window may cut them short.
const HELD: usize = 2;

/// One second before the edge estimates where two held words began, because
/// the windows are asked for text and not for word times.
const HELD_SECONDS: f64 = 1.0;

/// Sixty percent agreement tolerates edge differences while requiring a majority.
const AGREEMENT: f64 = 0.6;

/// Speech ending within 0.3 s of the edge may have been cut: the detector's
/// padded starts and ends were measured within about that distance of speech.
const EDGE_SECONDS: f64 = 0.3;

/// Require 0.2 s in both windows' shared zone, so a pause does not join words
/// merely because the detector pads speech by 0.1 s.
const SHARED_MIN_SECONDS: f64 = 0.2;

/// Allow five words per second of shared speech, enough for rapid speech
/// without letting a short shared sound join a whole sentence.
const WORDS_PER_SECOND: f64 = 5.0;

/// Two extra words allow for the detector's uncertain speech boundaries.
const EXTRA_WORDS: usize = 2;

/// Words to show, and where a row beginning with them starts on the meeting clock.
#[derive(Debug)]
pub struct Shown {
    pub words: Vec<String>,
    pub at: f64,
}

/// The seam between one source's consecutive windows.
#[derive(Debug, Default)]
pub struct Seam {
    /// The previous window's words.
    previous: Vec<String>,
    /// How many of them were shown. The rest are held.
    shown: usize,
    /// Where the previous window started and ended, in seconds from the
    /// meeting's start.
    previous_start: f64,
    previous_end: f64,
    /// Speech on the meeting clock, absent when it was not found reliably.
    previous_speech: Option<Vec<Span>>,
}

impl Seam {
    /// The words to show for a window, in order: those it heard that have
    /// not been shown, after any held words it did not confirm.
    ///
    /// `start` and `end` are the window's, in seconds from the meeting's
    /// start, as are `speech` spans. Absent or empty spans mean speech is
    /// unknown. `last` is the final window of the source: nothing is held.
    pub fn advance(
        &mut self,
        words: Vec<String>,
        start: f64,
        end: f64,
        speech: Option<&[Span]>,
        last: bool,
    ) -> Shown {
        if words.is_empty() {
            return self.pause();
        }
        let speech = speech.filter(|spans| !spans.is_empty());
        let begins = speech
            .and_then(|spans| spans.first())
            .map_or(start, |s| s.start);
        let count = self.previous.len();
        let shown = self.shown.min(count);
        let both_known = self.previous_speech.is_some() && speech.is_some();
        // Audio dropped to keep up does not overlap. Known silence also
        // separates utterances even if their words happen to be alike.
        let overlaid = if count > 0 && start < self.previous_end {
            let bound = match (self.previous_speech.as_deref(), speech) {
                (Some(before), Some(after)) => {
                    let shared = covered(before, start, self.previous_end).min(covered(
                        after,
                        start,
                        self.previous_end,
                    ));
                    if shared < SHARED_MIN_SECONDS {
                        Some(0)
                    } else {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let bound = (shared * WORDS_PER_SECOND).ceil() as usize;
                        Some(bound.saturating_add(EXTRA_WORDS))
                    }
                }
                _ => None,
            };
            if bound == Some(0) {
                None
            } else {
                overlay(&self.previous, &words, bound).map(|length| {
                    let old = self.previous.get(count - length..).unwrap_or_default();
                    (length, agreed_length(old, &words))
                })
            }
        } else {
            None
        };
        let at = if shown < count || overlaid.is_some() {
            self.held_from()
        } else {
            begins
        };
        let mut fresh = Vec::new();
        let (from, held_start) = if let Some((length, agreed)) = overlaid {
            let overlay_start = count - length;
            fresh.extend(
                self.previous
                    .get(shown..overlay_start)
                    .unwrap_or_default()
                    .iter()
                    .cloned(),
            );
            let held_start = shown.saturating_sub(overlay_start).min(length);
            (held_start.min(agreed), held_start)
        } else {
            fresh.extend(
                self.previous
                    .get(shown..)
                    .unwrap_or_default()
                    .iter()
                    .cloned(),
            );
            (0, 0)
        };
        let at_edge = speech
            .and_then(|spans| spans.last())
            .is_none_or(|span| span.end > end - EDGE_SECONDS);
        let held = if last || !at_edge { 0 } else { HELD };
        let until = words.len().saturating_sub(held).max(from.min(words.len()));
        if let Some((length, agreed)) = overlaid.filter(|_| !both_known) {
            let old = self
                .previous
                .get(count - length + held_start..)
                .unwrap_or_default();
            if group_confirms(old, &words, held_start) {
                fresh.extend(words.get(from..until).unwrap_or_default().iter().cloned());
            } else {
                let agreed_held = agreed.saturating_sub(held_start);
                show_unconfirmed(
                    &mut fresh,
                    old.get(..agreed_held).unwrap_or_default(),
                    &words,
                    held_start,
                    until,
                );
                fresh.extend(old.get(agreed_held..).unwrap_or_default().iter().cloned());
                fresh.extend(words.get(agreed..until).unwrap_or_default().iter().cloned());
            }
        } else {
            fresh.extend(words.get(from..until).unwrap_or_default().iter().cloned());
        }
        self.previous = words;
        self.shown = until;
        self.previous_start = start;
        self.previous_end = end;
        self.previous_speech = speech.map(<[Span]>::to_vec);
        Shown { words: fresh, at }
    }

    /// The held words when no window will follow to confirm them, at silence
    /// and at the end, with their estimated beginning on the meeting clock.
    pub fn pause(&mut self) -> Shown {
        let at = self.held_from();
        let shown = self.shown.min(self.previous.len());
        let words = self.previous.drain(shown..).collect();
        self.previous.clear();
        self.shown = 0;
        self.previous_speech = None;
        Shown { words, at }
    }

    /// A window none of which was shown starts at its first speech span (or
    /// its start when unknown); otherwise the held words are in its last second.
    fn held_from(&self) -> f64 {
        if self.shown == 0 {
            self.previous_speech
                .as_deref()
                .and_then(|spans| spans.first())
                .map_or(self.previous_start, |span| span.start)
        } else {
            (self.previous_end - HELD_SECONDS).max(self.previous_start)
        }
    }
}

/// Seconds covered in the zone; merge intersecting spans so none count twice.
fn covered(spans: &[Span], start: f64, end: f64) -> f64 {
    let mut spans = spans.to_vec();
    spans.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut through = start;
    let mut seconds = 0.0;
    for span in spans {
        let from = span.start.max(through);
        let to = span.end.min(end);
        seconds += (to - from).max(0.0);
        through = through.max(to);
    }
    seconds
}

/// A split word can confirm held words as a group despite different positions.
fn group_confirms(old: &[String], next: &[String], from: usize) -> bool {
    let before: String = old.iter().map(|word| plain(word)).collect();
    let exact: String = next
        .iter()
        .skip(from)
        .take(old.len())
        .map(|word| plain(word))
        .collect();
    let extra: String = next
        .iter()
        .skip(from)
        .take(old.len() + 1)
        .map(|word| plain(word))
        .collect();
    extra.starts_with(&before) || before.starts_with(&exact)
}

/// Keep each unconfirmed run before its replacement, including when those
/// new words must wait for another window. Confirmed words need only one copy.
fn show_unconfirmed(
    out: &mut Vec<String>,
    old: &[String],
    next: &[String],
    from: usize,
    until: usize,
) {
    let confirmed: Vec<bool> = old
        .iter()
        .zip(next.iter().skip(from))
        .map(|(before, after)| {
            let before = plain(before);
            let after = plain(after);
            before == after
                || (fragment(&before)
                    && fragment(&after)
                    && (before.starts_with(&after) || after.starts_with(&before)))
        })
        .collect();
    let mut offset = 0;
    while offset < old.len() {
        let begin = offset;
        let keep = !confirmed.get(offset).copied().unwrap_or(false);
        offset += 1;
        if keep {
            while offset < old.len() && !confirmed.get(offset).copied().unwrap_or(false) {
                offset += 1;
            }
            out.extend(old.get(begin..offset).unwrap_or_default().iter().cloned());
        }
        out.extend(
            next.get(from + begin..(from + offset).min(until))
                .unwrap_or_default()
                .iter()
                .cloned(),
        );
    }
}

/// Trailing disagreements do not show that the new window repeated those words.
fn agreed_length(previous: &[String], next: &[String]) -> usize {
    previous
        .iter()
        .zip(next)
        .enumerate()
        .rfind(|(at, (before, after))| {
            let before = plain(before);
            let after = plain(after);
            before == after
                || (fragment(&before)
                    && fragment(&after)
                    && (before.starts_with(&after) || after.starts_with(&before)))
                // The new window began inside this word.
                || (*at == 0 && before.ends_with(&after))
        })
        .map_or(0, |(at, _)| at + 1)
}

/// How many words at the end of `previous` are the words at the start of
/// `next`, or `None` when no overlay agrees.
fn overlay(previous: &[String], next: &[String], bound: Option<usize>) -> Option<usize> {
    let previous: Vec<String> = previous.iter().map(|word| plain(word)).collect();
    let next: Vec<String> = next.iter().map(|word| plain(word)).collect();
    let longest = previous
        .len()
        .min(next.len())
        .min(bound.unwrap_or(usize::MAX));

    let mut best: Option<(f64, usize)> = None;
    for length in 1..=longest {
        let tail = previous.get(previous.len() - length..)?;
        let head = next.get(..length)?;
        let same = tail
            .iter()
            .zip(head)
            .enumerate()
            .filter(|(at, (before, after))| {
                if before.is_empty() || after.is_empty() {
                    return false;
                }
                before == after
                    // The new window began inside this word.
                    || (*at == 0 && length > 1 && fragment(after) && before.ends_with(after.as_str()))
                    // The previous window ended inside this word.
                    || (*at + 1 == length && length > 1 && fragment(before) && after.starts_with(before.as_str()))
            })
            .count();
        #[allow(clippy::cast_precision_loss)]
        let (same_f, length_f) = (same as f64, length as f64);
        if same == 0 || same_f / length_f < AGREEMENT {
            continue;
        }
        // Agreement counts for it and disagreement against, so five words
        // with one different beat one word alone. A tie goes to the longer.
        let score = (length_f - same_f).mul_add(-0.5, same_f);
        if best.is_none_or(|(held, _)| score >= held) {
            best = Some((score, length));
        }
    }
    best.map(|(_, length)| length)
}

/// Long enough to be told from a coincidence when it matches part of a word.
fn fragment(word: &str) -> bool {
    word.chars().count() >= 2
}

/// A word as it is compared: its letters and digits, in lower case.
fn plain(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `text` as words.
#[must_use]
pub fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// Feed `windows` (five seconds every three) and return what each showed.
    fn shown(windows: &[&str]) -> Vec<String> {
        let mut seam = Seam::default();
        windows
            .iter()
            .enumerate()
            .map(|(at, window)| {
                #[allow(clippy::cast_precision_loss)]
                let start = at as f64 * 3.0;
                seam.advance(
                    words(window),
                    start,
                    start + 5.0,
                    None,
                    at + 1 == windows.len(),
                )
                .words
                .join(" ")
            })
            .collect()
    }

    #[test]
    fn the_shared_words_are_shown_once() {
        assert_eq!(
            shown(&[
                "we should start with the budget and",
                "the budget and then the roadmap for next year",
            ]),
            [
                // The last two are held until the next window has heard them.
                "we should start with the",
                "budget and then the roadmap for next year",
            ]
        );
    }

    #[test]
    fn a_word_cut_by_either_edge_still_joins() {
        assert_eq!(
            shown(&[
                "we should start with the budg",
                "art with the budget and then the roadmap",
            ]),
            [
                "we should start with",
                // "the" and "budg" were held, and are shown as the next
                // window heard them.
                "the budget and then the roadmap",
            ]
        );
    }

    #[test]
    fn one_word_heard_differently_does_not_break_the_join() {
        assert_eq!(
            shown(&[
                "so the plan for the next quarter is",
                "plan for a next quarter is to hire two people",
            ])[1],
            "quarter is to hire two people"
        );
    }

    #[test]
    fn a_word_whisper_splits_differently_does_not_break_the_join() {
        // Measured: "the road map." in one window, "the roadmap." in the next.
        assert_eq!(
            shown(&[
                "Okay, so the second topic is the road map.",
                "topic is the roadmap. The first release moves to",
            ])
            .join(" "),
            "Okay, so the second topic is the roadmap. The first release moves to"
        );
    }

    #[test]
    fn new_words_after_a_split_word_survive_when_nothing_was_held() {
        // Measured with the speech finder: "The" after "roadmap." was lost.
        let mut seam = Seam::default();
        let mut all = seam
            .advance(
                words("Okay, so the second topic is the road map."),
                0.0,
                5.0,
                Some(&[Span::new(0.0, 4.5)]),
                false,
            )
            .words;
        all.extend(
            seam.advance(
                words("topic is the roadmap. The first release moves to"),
                3.0,
                8.0,
                Some(&[Span::new(3.0, 8.0)]),
                true,
            )
            .words,
        );
        assert_eq!(
            all.join(" "),
            "Okay, so the second topic is the road map. The first release moves to"
        );
    }

    #[test]
    fn known_speech_keeps_new_words_after_a_disagreeing_tail() {
        let mut seam = Seam::default();
        let mut all = seam
            .advance(
                words("This is a test. The quick brown fox jumps over to the next one."),
                0.0,
                5.0,
                Some(&[Span::new(0.0, 5.0)]),
                false,
            )
            .words;
        all.extend(
            seam.advance(
                words("The quick brown fox jumps over the lazy dog. This is"),
                3.0,
                8.0,
                Some(&[Span::new(3.0, 8.0)]),
                true,
            )
            .words,
        );
        assert_eq!(
            all.join(" "),
            "This is a test. The quick brown fox jumps over to the the lazy dog. This is"
        );
    }

    #[test]
    fn unknown_speech_keeps_held_words_after_a_disagreeing_tail() {
        assert_eq!(
            shown(&[
                "This is a test. The quick brown fox jumps over to the next one.",
                "The quick brown fox jumps over the lazy dog. This is",
            ])
            .join(" "),
            "This is a test. The quick brown fox jumps over to the next one. the lazy dog. This is"
        );
    }

    #[test]
    fn held_words_are_shown_at_a_pause_and_at_the_end() {
        let mut seam = Seam::default();
        let first = seam.advance(words("that is all from me"), 0.0, 5.0, None, false);
        assert_eq!(first.words.join(" "), "that is all");
        assert_eq!(seam.pause().words.join(" "), "from me");
        assert!(seam.pause().words.is_empty());

        // After a pause the next window is a start, not a join.
        let next = seam.advance(words("me too"), 9.0, 14.0, None, true);
        assert_eq!(next.words.join(" "), "me too");
    }

    #[test]
    fn held_words_the_next_window_did_not_hear_are_not_lost() {
        // Measured: "...arrived two weeks late." and then a window that
        // heard only "Okay.". Dropping the held words lost "weeks late.".
        assert_eq!(
            shown(&[
                "and the hardware order arrived two weeks late.",
                "Okay.",
                "Okay Okay",
                "Okay, so the second topic",
            ])
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
            "and the hardware order arrived two weeks late. Okay Okay, so the second topic"
        );
    }

    #[test]
    fn a_window_that_does_not_overlap_shows_the_held_words_first() {
        // Audio was dropped to keep up, so the windows no longer overlap.
        let mut seam = Seam::default();
        seam.advance(words("one two three four"), 0.0, 5.0, None, false);
        let next = seam.advance(words("three four five"), 20.0, 25.0, None, true);
        assert_eq!(next.words.join(" "), "three four three four five");
    }

    #[test]
    fn with_no_join_the_held_words_and_the_window_are_shown_as_they_came() {
        assert_eq!(
            shown(&["alpha beta gamma delta", "epsilon zeta eta theta"]),
            ["alpha beta", "gamma delta epsilon zeta eta theta"]
        );
    }

    #[test]
    fn the_same_word_on_both_sides_of_a_short_pause_is_shown_once() {
        // What text alone cannot tell: said twice, or heard twice.
        assert_eq!(
            shown(&["that is fine okay", "okay so the budget"]).join(" "),
            "that is fine okay so the budget"
        );
    }

    #[test]
    fn an_empty_window_is_a_pause() {
        let mut seam = Seam::default();
        seam.advance(words("one two three"), 0.0, 5.0, None, false);
        assert_eq!(
            seam.advance(Vec::new(), 3.0, 8.0, None, false)
                .words
                .join(" "),
            "two three"
        );
    }

    const BUDGET: &str = "we should agree on the budget now";
    const SCHEDULE: &str = "we should agree on the schedule next";

    #[test]
    fn known_speech_keeps_new_words_after_the_last_agreement() {
        let mut seam = Seam::default();
        let mut all = seam
            .advance(words(BUDGET), 0.0, 5.0, Some(&[Span::new(2.0, 4.4)]), false)
            .words;
        all.extend(
            seam.advance(
                words(SCHEDULE),
                3.0,
                8.0,
                Some(&[Span::new(3.0, 7.0)]),
                true,
            )
            .words,
        );
        assert_eq!(
            all.join(" "),
            "we should agree on the budget now schedule next"
        );
    }

    #[test]
    fn new_words_after_the_last_agreement_wait_at_their_own_edge() {
        // No previous words are held, even though agreement ends before them.
        // An unknown next window must not show those words again.
        let mut seam = Seam::default();
        let first = seam.advance(words(BUDGET), 0.0, 5.0, Some(&[Span::new(2.0, 4.4)]), false);
        let next = seam.advance(words(SCHEDULE), 3.0, 8.0, None, false);
        assert_eq!(first.words.join(" "), BUDGET);
        assert!(next.words.is_empty());
        assert_eq!(seam.pause().words.join(" "), "schedule next");
    }

    #[test]
    fn separate_known_speech_keeps_both_similar_utterances() {
        let mut seam = Seam::default();
        let first = seam.advance(words(BUDGET), 0.0, 5.0, Some(&[Span::new(0.5, 2.8)]), false);
        let next = seam.advance(
            words(SCHEDULE),
            3.0,
            8.0,
            Some(&[Span::new(4.6, 7.0)]),
            false,
        );
        assert_eq!(first.words.join(" "), BUDGET);
        assert_eq!(next.words.join(" "), SCHEDULE);
        assert!(seam.pause().words.is_empty());
    }

    #[test]
    fn unknown_speech_keeps_unconfirmed_held_words() {
        let mut seam = Seam::default();
        let mut all = seam.advance(words(BUDGET), 0.0, 5.0, None, false).words;
        all.extend(seam.advance(words(SCHEDULE), 3.0, 8.0, None, false).words);
        all.extend(seam.pause().words);
        assert_eq!(
            all.join(" "),
            "we should agree on the budget now schedule next"
        );
    }

    #[test]
    fn shared_speech_bounds_the_length_of_an_overlay() {
        let mut seam = Seam::default();
        let first = seam.advance(words(BUDGET), 0.0, 5.0, Some(&[Span::new(1.0, 3.5)]), false);
        let next = seam.advance(
            words(SCHEDULE),
            3.0,
            8.0,
            Some(&[Span::new(4.5, 7.0)]),
            false,
        );
        // Each covers half a second in the zone: five words cannot cover
        // these seven-word sentences, even though their openings agree.
        assert_eq!(first.words.join(" "), BUDGET);
        assert_eq!(next.words.join(" "), SCHEDULE);
    }

    #[test]
    fn shared_known_speech_can_replace_a_held_word_heard_differently() {
        let mut seam = Seam::default();
        let mut all = seam
            .advance(words(BUDGET), 0.0, 5.0, Some(&[Span::new(0.0, 5.0)]), false)
            .words;
        all.extend(
            seam.advance(
                words(SCHEDULE),
                3.0,
                8.0,
                Some(&[Span::new(3.0, 8.0)]),
                true,
            )
            .words,
        );
        assert_eq!(all.join(" "), "we should agree on the schedule next");
    }

    #[test]
    fn either_unknown_window_keeps_unconfirmed_held_words() {
        for (before, after) in [
            (Some(vec![Span::new(0.0, 5.0)]), None),
            (None, Some(vec![Span::new(3.0, 8.0)])),
        ] {
            let mut seam = Seam::default();
            let mut all = seam
                .advance(words(BUDGET), 0.0, 5.0, before.as_deref(), false)
                .words;
            all.extend(
                seam.advance(words(SCHEDULE), 3.0, 8.0, after.as_deref(), true)
                    .words,
            );
            assert_eq!(
                all.join(" "),
                "we should agree on the budget now schedule next"
            );
        }
    }

    #[test]
    fn known_continuous_speech_keeps_the_shared_and_fragment_joins() {
        for (before, after) in [
            (
                "we should start with the budget and",
                "the budget and then the roadmap for next year",
            ),
            (
                "we should start with the budg",
                "art with the budget and then the roadmap",
            ),
        ] {
            let mut seam = Seam::default();
            let first = seam.advance(words(before), 0.0, 5.0, Some(&[Span::new(0.0, 5.0)]), false);
            let next = seam.advance(words(after), 3.0, 8.0, Some(&[Span::new(3.0, 8.0)]), true);
            assert_eq!(
                [first.words.join(" "), next.words.join(" ")],
                shown(&[before, after]).as_slice()
            );
        }
    }

    #[test]
    fn known_speech_keeps_the_same_word_on_both_sides_of_a_pause() {
        let mut seam = Seam::default();
        let mut all = seam
            .advance(
                words("that is fine okay"),
                0.0,
                5.0,
                Some(&[Span::new(0.5, 2.5)]),
                false,
            )
            .words;
        all.extend(
            seam.advance(
                words("okay so the budget"),
                3.0,
                8.0,
                Some(&[Span::new(5.5, 7.5)]),
                true,
            )
            .words,
        );
        assert_eq!(all.join(" "), "that is fine okay okay so the budget");
    }

    #[test]
    fn speech_ending_before_the_edge_holds_nothing() {
        let mut seam = Seam::default();
        let first = seam.advance(
            words("all words are here"),
            0.0,
            5.0,
            Some(&[Span::new(0.5, 4.7)]),
            false,
        );
        assert_eq!(first.words.join(" "), "all words are here");
        assert!(seam.pause().words.is_empty());
    }

    #[test]
    fn an_unconfirmed_word_follows_its_confirmed_neighbour() {
        assert_eq!(
            shown(&[
                "we promise April and Delay.",
                "we promise April and deliver early than",
            ])
            .join(" "),
            "we promise April and Delay. deliver early than"
        );
    }

    #[test]
    fn row_times_come_from_speech_or_the_previous_held_words() {
        let mut seam = Seam::default();
        let first = seam.advance(
            words("we should start with the budget and"),
            0.0,
            5.0,
            Some(&[Span::new(0.5, 5.0)]),
            false,
        );
        assert_eq!(first.at, 0.5);
        let joined = seam.advance(
            words("the budget and then the roadmap"),
            3.0,
            8.0,
            Some(&[Span::new(3.0, 8.0)]),
            true,
        );
        assert_eq!(joined.at, 4.0);
    }

    #[test]
    fn row_times_distinguish_a_failed_join_from_a_flush() {
        let mut seam = Seam::default();
        seam.advance(
            words("all said"),
            0.0,
            5.0,
            Some(&[Span::new(0.5, 2.0)]),
            false,
        );
        let next = seam.advance(
            words("new words"),
            3.0,
            8.0,
            Some(&[Span::new(5.5, 7.0)]),
            false,
        );
        assert_eq!(next.at, 5.5);
        seam.advance(
            words("held words"),
            6.0,
            11.0,
            Some(&[Span::new(6.5, 11.0)]),
            false,
        );
        let next = seam.advance(words("other sentence"), 9.0, 14.0, None, true);
        assert_eq!(
            next.at, 6.5,
            "a wholly held window starts at its first span"
        );
        seam.advance(words("one two three"), 15.0, 20.0, None, false);
        assert_eq!(seam.pause().at, 19.0);
    }

    #[test]
    fn an_empty_span_list_is_unknown_and_the_last_window_holds_nothing() {
        let mut seam = Seam::default();
        assert!(seam
            .advance(words("one two"), 0.0, 5.0, Some(&[]), false)
            .words
            .is_empty());
        assert_eq!(seam.pause().words, words("one two"));
        assert_eq!(
            seam.advance(
                words("last words"),
                3.0,
                8.0,
                Some(&[Span::new(3.0, 8.0)]),
                true
            )
            .words,
            words("last words")
        );
        assert!(seam.pause().words.is_empty());
    }
}
