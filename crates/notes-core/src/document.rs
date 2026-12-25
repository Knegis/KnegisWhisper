//! Shared note and transcript rendering without a file dialog.
use crate::{notes::Note, transcript};
use serde::Serialize;
use std::collections::BTreeMap;
#[derive(Debug, Serialize)]
pub struct Document {
    pub filename: String,
    pub content: String,
    pub segment_count: usize,
}
/// A file name made of the letters and digits of `title`, in any language. A
/// combining mark is part of the letter before it.
pub fn filename(title: &str, extension: &str) -> String {
    let stem = title
        .split(|c: char| !c.is_alphanumeric() && !matches!(c, '\u{300}'..='\u{36f}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let stem = if stem.is_empty() { "transcript" } else { &stem };
    format!(
        "{}.{}",
        stem.chars().take(80).collect::<String>(),
        extension
    )
}
pub fn render(
    note: &Note,
    format: transcript::Format,
    timed: bool,
    mappings: &BTreeMap<String, String>,
) -> Result<Document, serde_json::Error> {
    if !timed {
        return Ok(Document {
            filename: filename(&note.title, "md"),
            content: format!(
                "# {}\n\n{}\n",
                note.title.replace(['\r', '\n'], " "),
                note.content
            ),
            segment_count: 0,
        });
    }
    let segments = transcript::parse_stored(note.transcript.as_deref())?;
    Ok(Document {
        filename: filename(&note.title, format.extension()),
        content: transcript::export(
            format,
            &transcript::NoteMeta {
                title: note.title.clone(),
                created_at: note.created_at.clone(),
                participants: note.participants.clone(),
            },
            &segments,
            mappings,
            &transcript::SpeakerLabels::default(),
        ),
        segment_count: segments.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_keeps_its_letters() {
        assert_eq!(filename("Årsmöte på Åre", "md"), "Årsmöte-på-Åre.md");
        // The same letters written as a letter and a mark, as macOS does.
        assert_eq!(filename("A\u{30a}re 2/3", "md"), "A\u{30a}re-2-3.md");
        assert_eq!(filename("..\\a:b*?", "txt"), "a-b.txt");
        assert_eq!(filename("--", "md"), "transcript.md");
    }
}
