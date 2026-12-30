//! One conversion for words saved by imports and meetings.

pub(crate) const TIMING_MISMATCH: &str = "The timed rows differed from the full transcript. The full text was saved without individual timings for the affected audio. Check it against the recording.";

pub fn stored_words(words: &[kw_transcription_core::local::TimedWord]) -> Vec<kw_notes_core::Word> {
    words
        .iter()
        .map(|word| kw_notes_core::Word {
            text: word.text.clone(),
            start: word.start,
            end: word.end,
        })
        .collect()
}
