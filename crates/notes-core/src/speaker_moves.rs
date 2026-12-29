//! Giving lines of a transcript to another speaker (KNEG-578).
//!
//! Speaker analysis can give one label to two people, or two labels to one.
//! A rename can't mend either: it names a label, and so every line with it.
//! Here the lines themselves are given to another speaker.
//!
//! **The correction is the line's own `speaker`**, the field the Transcript
//! tab, search, exports, shared folders and the summary already read. What it
//! replaced is kept beside it in `detected`, which lets a line be put back and
//! tells the speaker-labels job to leave the line alone.
//!
//! **A move needs a transcript that is staying.** It is refused while the
//! whole-recording pass is about to replace the transcript, and while a
//! speaker-labels job is reading it: that job applies nothing to a transcript
//! that changed under it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::value::RawValue;
use sqlx::{SqliteConnection, SqlitePool};
use ts_rs::TS;

use crate::note_error::NoteError;
use crate::transcript::{self, Attribution, Segment, SpeakerLabels};
use crate::transcript_page::{self, MAX_RAW_BYTES, MAX_ROWS, PAGE_BYTES};

/// One line to move, as the screen showed it. Nothing is written unless every
/// line still reads this way, so a screen that is out of date can't move the
/// wrong words.
#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct MovedLine {
    pub index: usize,
    /// The label the line had ([`Segment::addressable_speaker`]).
    pub speaker_id: Option<String>,
    pub text: String,
}

/// Who the lines go to.
#[derive(Debug, Clone, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MoveTarget {
    /// A speaker who already has lines in this note.
    Speaker { id: String },
    /// Someone with no lines yet.
    New { name: String },
    /// Whoever each line had before it was first moved.
    Detected,
}

const TOO_LARGE: &str = "The transcript would exceed the viewer's size limit. No lines were moved.";
const CHANGED: &str =
    "The transcript changed since it was shown. Nothing was moved; check the lines and try again.";

/// Give `lines` to `target`.
///
/// A name that a speaker of the note is already shown under is that speaker,
/// not a second person with the same name. A line given back to the speaker it
/// had to begin with is no longer a moved one. A speaker who was added here and
/// has no lines left goes, with their name.
///
/// # Errors
///
/// A refusal, a stale edit, or a storage error with a safe message for the screen.
pub async fn move_lines(
    pool: &SqlitePool,
    note_id: i64,
    lines: &[MovedLine],
    target: &MoveTarget,
) -> Result<(), NoteError> {
    if lines.is_empty() {
        return Err("Choose the lines to move first.".into());
    }
    if lines.len() > MAX_ROWS {
        return Err(NoteError::Conflict(CHANGED));
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (stored, created) = movable_transcript(&mut tx, note_id).await?;
    let mut raw: Vec<Box<RawValue>> =
        serde_json::from_str(&stored).map_err(|_| "The saved transcript could not be read.")?;
    if raw.len() > MAX_ROWS || raw.iter().any(|row| row.get().len() > PAGE_BYTES) {
        return Err(TOO_LARGE.into());
    }
    let mut segments = transcript::parse_stored(Some(&stored))
        .map_err(|_| "The saved transcript could not be read.")?;
    let mappings = crate::speakers::viewer_mappings(&mut tx, note_id).await?;

    let mut added = None;
    let to = match target {
        MoveTarget::Detected => None,
        MoveTarget::Speaker { id } => Some(
            segments
                .iter()
                .any(|segment| segment.addressable_speaker() == Some(id))
                .then(|| id.clone())
                .ok_or("That speaker has no lines in this note any more.")?,
        ),
        MoveTarget::New { name } => {
            let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                return Err("Type a name for the new speaker.".into());
            }
            if name.len() > transcript::MAX_SPEAKER_NAME_BYTES {
                return Err("That name is too long.".into());
            }
            let id = shown_as(&segments, &mappings, &name).unwrap_or_else(|| {
                let id = format!("added_{}", next_added(&segments, &mappings));
                added = Some((id.clone(), name));
                id
            });
            Some(id)
        }
    };

    // Bound growth while rewriting. A long imported speaker id can be
    // repeated by a move across many rows.
    let mut bytes = raw.iter().map(|row| row.get().len() + 1).sum::<usize>() + 1;
    let mut seen = BTreeSet::new();
    for line in lines {
        if !seen.insert(line.index) {
            return Err(NoteError::Conflict(CHANGED));
        }
        let (Some(segment), Some(json)) = (segments.get_mut(line.index), raw.get_mut(line.index))
        else {
            return Err(NoteError::Conflict(CHANGED));
        };
        if segment.text != line.text || segment.addressable_speaker() != line.speaker_id.as_deref()
        {
            return Err(NoteError::Conflict(CHANGED));
        }
        let moved = give(segment, to.as_deref());
        let next = rewritten(json, segment, &moved)?;
        bytes = bytes - json.get().len() + next.get().len();
        if bytes > MAX_RAW_BYTES || next.get().len() > PAGE_BYTES {
            return Err(TOO_LARGE.into());
        }
        *json = next;
        *segment = moved;
    }

    let after = serde_json::to_string(&raw)?;
    drop(raw);
    if after == stored {
        return Ok(());
    }
    sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
        .bind(&after)
        .bind(note_id)
        .execute(&mut *tx)
        .await?;
    if let Some((id, name)) = added {
        sqlx::query("INSERT INTO speaker_mappings(note_id,speaker_id,display_name) VALUES(?,?,?)")
            .bind(note_id)
            .bind(id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    let speaking: BTreeSet<&str> = segments
        .iter()
        .filter_map(|segment| segment.speaker.as_deref())
        .collect();
    for id in mappings
        .keys()
        .filter(|id| transcript::added_number(id).is_some() && !speaking.contains(id.as_str()))
    {
        sqlx::query("DELETE FROM speaker_mappings WHERE note_id=? AND speaker_id=?")
            .bind(note_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    let final_names = crate::speakers::viewer_mappings(&mut tx, note_id).await?;
    transcript_page::validate_edit(after.clone(), created.as_deref(), final_names)?;
    // As when speaker labels land: a summary that has not started reads the
    // corrected transcript, one being made stops, and one already made is
    // shown as out of date.
    sqlx::query(
        "UPDATE note_summary_jobs SET source_transcript=?,chunks_json='{}',completed=0,total=0 WHERE note_id=? AND status='queued'",
    )
    .bind(&after)
    .bind(note_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(NoteError::Commit)
}

/// The note's transcript, when its lines are there to stay.
async fn movable_transcript(
    connection: &mut SqliteConnection,
    note_id: i64,
) -> Result<(String, Option<String>), NoteError> {
    #[derive(sqlx::FromRow)]
    struct Source {
        stored: Option<String>,
        created: Option<String>,
        too_large: bool,
        trashed: bool,
        replaced: bool,
        labelling: bool,
    }
    let Source {stored, created, too_large, trashed, replaced, labelling} = sqlx::query_as::<_, Source>(
            "SELECT CASE WHEN octet_length(transcript) <= ?1 THEN transcript END AS stored,
                substr(created_at,1,128) AS created, COALESCE(octet_length(transcript),0)>?1 AS too_large, trashed_at IS NOT NULL AS trashed,
                EXISTS(SELECT 1 FROM meeting_provisional_notes p WHERE p.note_id=notes.id) AS replaced,
                EXISTS(SELECT 1 FROM note_speaker_jobs j WHERE j.note_id=notes.id AND j.status IN ('queued','processing')) AS labelling
             FROM notes WHERE id=?2",
        )
        .bind(MAX_RAW_BYTES as i64)
        .bind(note_id)
        .fetch_optional(connection)
        .await?
        .ok_or(NoteError::Missing)?;
    if trashed {
        return Err(NoteError::Trashed(
            "This note is in Trash. Restore it to change who said what.",
        ));
    }
    if too_large {
        return Err(TOO_LARGE.into());
    }
    if replaced {
        return Err("The whole recording has not been transcribed yet, and this transcript will be replaced when it is. Move the lines after that.".into());
    }
    if labelling {
        return Err(
            "Wait for the speaker labels to finish, or continue without speaker labels.".into(),
        );
    }
    stored
        .filter(|raw| !raw.trim().is_empty())
        .map(|raw| (raw, created))
        .ok_or(NoteError::Conflict(CHANGED))
}

/// `segment` given to the speaker labelled `to`, or put back when that is none.
fn give(segment: &Segment, to: Option<&str>) -> Segment {
    let mut moved = segment.clone();
    let Some(to) = to else {
        if let Some(before) = moved.detected.take() {
            moved.attribute(before);
        }
        return moved;
    };
    if segment.addressable_speaker() == Some(to) {
        return moved;
    }
    let before = moved
        .detected
        .take()
        .unwrap_or_else(|| segment.attribution());
    if !before.typed() && before.speaker.as_deref() == Some(to) {
        moved.attribute(before);
    } else {
        moved.attribute(Attribution {
            speaker: Some(to.to_owned()),
            ..Default::default()
        });
        moved.detected = Some(before);
    }
    moved
}

/// `raw`, which reads as `before`, saying `after`.
///
/// A segment this application wrote is written the same way again, so a line
/// put back is the bytes it was and a summary made from them is up to date
/// again. Any other keeps the fields a [`Segment`] does not have.
fn rewritten(
    raw: &RawValue,
    before: &Segment,
    after: &Segment,
) -> Result<Box<RawValue>, serde_json::Error> {
    if serde_json::to_string(before)? == raw.get() {
        return RawValue::from_string(serde_json::to_string(after)?);
    }
    let mut fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(raw.get())?;
    if let serde_json::Value::Object(who) = serde_json::to_value(after.attribution())? {
        fields.extend(who);
    }
    fields.remove("detected");
    if let Some(detected) = &after.detected {
        fields.insert("detected".to_owned(), serde_json::to_value(detected)?);
    }
    RawValue::from_string(serde_json::to_string(&fields)?)
}

/// The speaker with lines in the note who is shown as `name`, case aside.
fn shown_as(
    segments: &[Segment],
    mappings: &BTreeMap<String, String>,
    name: &str,
) -> Option<String> {
    let labels = SpeakerLabels::default();
    let wanted = name.to_lowercase();
    segments
        .iter()
        .filter_map(Segment::addressable_speaker)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .find(|id| {
            let shown = Segment {
                speaker: Some((*id).to_owned()),
                ..Default::default()
            };
            transcript::speaker_name(&shown, mappings, &labels).to_lowercase() == wanted
        })
        .map(str::to_owned)
}

/// A number no added speaker of the note has.
fn next_added(segments: &[Segment], mappings: &BTreeMap<String, String>) -> u32 {
    segments
        .iter()
        .filter_map(|segment| segment.speaker.as_deref())
        .chain(mappings.keys().map(String::as_str))
        .filter_map(transcript::added_number)
        .max()
        .unwrap_or_default()
        .saturating_add(1)
}

/// Both ends of a correction use voice turns that may mix different
/// people. They are ineligible for automatic matches and enrollment.
pub(crate) async fn corrected_speakers(
    connection: &mut SqliteConnection,
    note_id: i64,
) -> Result<BTreeSet<String>, sqlx::Error> {
    let (stored, too_large): (Option<String>, bool) = sqlx::query_as(
        "SELECT CASE WHEN octet_length(transcript) <= ?1 THEN transcript END,
            COALESCE(octet_length(transcript),0)>?1 FROM notes WHERE id=?2",
    )
    .bind(MAX_RAW_BYTES as i64)
    .bind(note_id)
    .fetch_one(connection)
    .await?;
    if too_large {
        return Err(sqlx::Error::Protocol(TOO_LARGE.into()));
    }
    let segments = transcript::parse_stored(stored.as_deref())
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
    let mut excluded = BTreeSet::new();
    for segment in segments {
        if let Some(before) = segment.detected {
            excluded.extend(before.speaker);
            excluded.extend(segment.speaker);
        }
    }
    Ok(excluded)
}

/// Whether lines were moved to or from this speaker.
///
/// # Errors
///
/// When the note cannot be read or its transcript cannot be verified.
pub async fn touched(
    connection: &mut SqliteConnection,
    note_id: i64,
    speaker: &str,
) -> Result<bool, sqlx::Error> {
    Ok(corrected_speakers(connection, note_id)
        .await?
        .contains(speaker))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
#[path = "speaker_moves_tests.rs"]
mod tests;
