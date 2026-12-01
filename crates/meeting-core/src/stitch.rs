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
//! window's, at every length, and the best overlay wins: most words the same,
//! fewest different. The new window's words after it are the new ones. The
//! idea is the one CrisperWhisper's `chunked_lcs` and Hugging Face's chunked
//! pipeline use; none of their code is here.
//!
//! Two things whisper does at a window's edge shape the rules:
//!
//! * **A word cut by the edge comes back as part of itself, or as another
//!   word.** So the first and last word of an overlay may match as a
//!   fragment, and an overlay need only mostly agree.
//! * **The last words of a window are the least reliable**, for the same
//!   reason. The last two are held back until the next window has heard them
//!   whole, and shown from that window. Held words are shown as they are when
//!   no next window covers them: at a silent window, when no overlay agrees,
//!   and at the end.
//!
//! When no overlay agrees, the held words and the whole new window are shown,
//! repeat and all, which is what every seam did before.
//!
//! # Why this joins on text and not on word times
//!
//! The issue proposed joining on the word times local whisper returns
//! (KNEG-408). Measured on 2026-12-01 with `ggml-base` and the pinned server
//! (`tests/live_stitch.rs`), on 56 s of synthesised English with three pauses,
//! which one pass over the whole recording hears as 125 words:
//!
//! | live view | words shown |
//! | --- | --- |
//! | the windows as they came | 210 |
//! | joined on text, bounded by word times | 134 |
//! | joined on text alone | 125 |
//!
//! Word times inside a five-second window were off by up to about a second.
//! Used to bound which words may be overlaid, they cut correct overlays short
//! three times in eighteen windows, each time a repeated phrase. Asking for
//! them also costs `verbose_json`: 1.5 to 1.8 s a window against 0.8 to 0.9 s,
//! over two runs, with a three-second hop to fit in. So the live windows are
//! still asked for text only, and the bounded join was not kept.
//!
//! The test fixture four times over, 22 s with no silence: 98 words as the
//! windows came, 64 joined, 64 in one pass. One seam of six was heard two
//! ways ("over the lazy dog" and "over to the next one") and is shown as
//! "over to the dog".
//!
//! # What text alone cannot tell
//!
//! The same word on both sides of a short pause -- "okay", two seconds,
//! "okay, so" -- reads as one word heard twice, and is shown once. One
//! synthesised voice, one fixture and one model is what was measured; a real
//! room, two people, another language or a larger model was not.

/// How many of a window's last words are held back for the next to confirm.
const HELD: usize = 2;

/// How far before a window's end its held words are taken to start. An
/// estimate, because the windows are asked for text and not for times.
const HELD_SECONDS: f64 = 1.0;

/// An overlay is believed when at least this share of its words agree.
const AGREEMENT: f64 = 0.6;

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
}

impl Seam {
    /// The words to show for a window, in order: those it heard that have
    /// not been shown, after any held words it did not confirm.
    ///
    /// `start` and `end` are the window's, in seconds from the meeting's
    /// start. `last` is the final window of the source: nothing is held.
    pub fn advance(&mut self, words: Vec<String>, start: f64, end: f64, last: bool) -> Vec<String> {
        if words.is_empty() {
            return self.pause();
        }

        let count = self.previous.len();
        let shown = self.shown.min(count);
        // A window that starts where the last one ended or later shares
        // nothing with it: audio was dropped to keep up.
        let overlaid = if start < self.previous_end {
            overlay(&self.previous, &words)
        } else {
            None
        };

        let mut fresh = Vec::new();
        let from = match overlaid {
            // previous[count - length..] lies over words[..length].
            Some(length) if shown > count - length => shown - (count - length),
            // The overlay is all held words; any held before it are not in
            // this window.
            Some(length) => {
                fresh.extend(self.previous.drain(shown..count - length));
                0
            }
            // Nothing confirms the held words, so they are shown as they are.
            None => {
                fresh.extend(self.previous.drain(shown..));
                0
            }
        };

        let held = if last { 0 } else { HELD };
        let until = words.len().saturating_sub(held).max(from.min(words.len()));
        fresh.extend(words.get(from..until).unwrap_or_default().iter().cloned());

        self.previous = words;
        self.shown = until;
        self.previous_start = start;
        self.previous_end = end;
        fresh
    }

    /// The held words, when no window will follow to confirm them: at a
    /// silent window, and at the end.
    pub fn pause(&mut self) -> Vec<String> {
        let shown = self.shown.min(self.previous.len());
        let held = self.previous.drain(shown..).collect();
        self.previous.clear();
        self.shown = 0;
        held
    }

    /// About when the words a window starting at `start` adds were said, in
    /// seconds from the meeting's start: the row time of a row they begin.
    ///
    /// Where the held words of the last window began, when the two share
    /// audio -- the new words are those, or follow them -- and `start` when
    /// they do not.
    #[must_use]
    pub fn adds_from(&self, start: f64) -> f64 {
        if !self.previous.is_empty() && start < self.previous_end {
            self.held_from()
        } else {
            start
        }
    }

    /// About when the held words were said: the whole of a window none of
    /// which was shown, and otherwise its last second.
    #[must_use]
    pub fn held_from(&self) -> f64 {
        if self.shown == 0 {
            self.previous_start
        } else {
            (self.previous_end - HELD_SECONDS).max(self.previous_start)
        }
    }
}

/// How many words at the end of `previous` are the words at the start of
/// `next`, or `None` when no overlay agrees.
fn overlay(previous: &[String], next: &[String]) -> Option<usize> {
    let previous: Vec<String> = previous.iter().map(|word| plain(word)).collect();
    let next: Vec<String> = next.iter().map(|word| plain(word)).collect();
    let longest = previous.len().min(next.len());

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
                seam.advance(words(window), start, start + 5.0, at + 1 == windows.len())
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
    fn held_words_are_shown_at_a_pause_and_at_the_end() {
        let mut seam = Seam::default();
        let first = seam.advance(words("that is all from me"), 0.0, 5.0, false);
        assert_eq!(first.join(" "), "that is all");
        assert_eq!(seam.pause().join(" "), "from me");
        assert!(seam.pause().is_empty());

        // After a pause the next window is a start, not a join.
        let next = seam.advance(words("me too"), 9.0, 14.0, true);
        assert_eq!(next.join(" "), "me too");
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
        seam.advance(words("one two three four"), 0.0, 5.0, false);
        let next = seam.advance(words("three four five"), 20.0, 25.0, true);
        assert_eq!(next.join(" "), "three four three four five");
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
        seam.advance(words("one two three"), 0.0, 5.0, false);
        assert_eq!(
            seam.advance(Vec::new(), 3.0, 8.0, false).join(" "),
            "two three"
        );
    }
}
