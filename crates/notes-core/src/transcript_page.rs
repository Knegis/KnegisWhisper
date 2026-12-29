//! The transcript viewer indexes a bounded snapshot once and decodes one page at a time.
use crate::note_error::NoteError;
use crate::transcript::{self, Segment, SpeakerLabels, Word};
use serde::{
    de::{self, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use serde_json::value::RawValue;
use sqlx::SqlitePool;
use std::{collections::BTreeMap, fmt, ops::Range};
use ts_rs::TS;

pub const MAX_RAW_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_ROWS: usize = 65_536;
const PAGE_ROWS: usize = 256;
pub(crate) const PAGE_BYTES: usize = 1024 * 1024;
const VIEW_BYTES: usize = 32 * 1024 * 1024;
const INVALID: &str = "The stored transcript is not a list of valid segments.";
const LIMIT: &str = "This transcript exceeds the size supported by the transcript viewer.";

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PageSpeaker {
    pub name: Option<String>,
    pub id: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PagedTranscriptRow {
    pub index: usize,
    pub start_seconds: Option<f64>,
    pub end_seconds: Option<f64>,
    /// Position in this page's speaker dictionary.
    pub speaker: Option<usize>,
    /// Whether a person moved this row to its speaker, so it can be put back.
    pub moved: bool,
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    pub rows: Vec<PagedTranscriptRow>,
    pub speakers: Vec<PageSpeaker>,
    /// A single-use continuation for the same note snapshot.
    pub continuation: Option<String>,
}

struct IndexedRow {
    json: Range<usize>,
    next_start: Option<f64>,
}

struct Index<'a, 'b> {
    raw: &'a str,
    exceeded: &'b std::cell::Cell<bool>,
}

impl<'de> Visitor<'de> for Index<'de, '_> {
    type Value = (Vec<IndexedRow>, Option<f64>);
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a transcript segment array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        #[derive(Deserialize)]
        struct Timing {
            timestamp: Option<f64>,
        }
        let mut rows = Vec::new();
        let mut earliest: Option<f64> = None;
        while let Some(value) = sequence.next_element::<&RawValue>()? {
            let json = value.get();
            if rows.len() >= MAX_ROWS || json.len() > PAGE_BYTES {
                self.exceeded.set(true);
                return Err(de::Error::custom(LIMIT));
            }
            let Timing { timestamp } = serde_json::from_str(json).map_err(de::Error::custom)?;
            let start = timestamp.filter(|n| n.is_finite());
            if let Some(n) = start {
                earliest = Some(earliest.map_or(n, |old| old.min(n)));
            }
            // Both strings borrow from the same deserializer input.
            let from = json.as_ptr() as usize - self.raw.as_ptr() as usize;
            rows.push(IndexedRow {
                json: from..from + json.len(),
                next_start: start,
            });
        }
        let mut following = None;
        for row in rows.iter_mut().rev() {
            let start = row.next_start;
            row.next_start = following;
            following = start.or(following);
        }
        Ok((rows, earliest))
    }
}

/// At most two unfinished snapshots are retained across note switches.
#[derive(Default)]
pub struct PendingPages(std::collections::VecDeque<(i64, String, Reader)>);

impl fmt::Debug for PendingPages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingPages")
            .field("count", &self.0.len())
            .finish()
    }
}

impl PendingPages {
    pub async fn read(
        &mut self,
        pool: &SqlitePool,
        note: i64,
        continuation: Option<String>,
    ) -> Result<TranscriptPage, NoteError> {
        let mut reader = if let Some(token) = continuation {
            let index = self
                .0
                .iter()
                .position(|(id, key, _)| *id == note && *key == token)
                .ok_or("The transcript page has expired. Reopen the transcript.")?;
            self.0
                .remove(index)
                .ok_or("The transcript page has expired.")?
                .2
        } else {
            Reader::load(pool, note).await?
        };
        let page = reader.page()?;
        if let Some(token) = &page.continuation {
            if self.0.len() == 2 {
                self.0.pop_front();
            }
            self.0.push_back((note, token.clone(), reader));
        }
        Ok(page)
    }
}

/// Run the same size checks as a display request before committing an edited
/// transcript. A correction can grow both the stored JSON and a page on the wire.
pub(crate) fn validate_edit(
    raw: String,
    created: Option<&str>,
    mappings: BTreeMap<String, String>,
) -> Result<(), NoteError> {
    let mut reader = Reader::new(raw, created, mappings)?;
    while reader.page()?.continuation.is_some() {}
    Ok(())
}

struct Reader {
    raw: String,
    rows: Vec<IndexedRow>,
    origin_ms: Option<f64>,
    mappings: BTreeMap<String, String>,
    offset: usize,
    view_bytes: usize,
}

impl Reader {
    async fn load(pool: &SqlitePool, id: i64) -> Result<Self, NoteError> {
        // SQLite checks stored byte length before copying an old note into Rust.
        let mut tx = pool.begin().await?;
        let (raw, created, size): (Option<String>, Option<String>, i64) = sqlx::query_as(
            "SELECT CASE WHEN octet_length(transcript) <= ? THEN transcript END, substr(created_at,1,128), COALESCE(octet_length(transcript),0) FROM notes WHERE id = ?")
            .bind(MAX_RAW_BYTES as i64).bind(id).fetch_optional(&mut *tx).await?
            .ok_or(NoteError::Missing)?;
        if size > MAX_RAW_BYTES as i64 {
            return Err(LIMIT.into());
        }
        let mappings = crate::speakers::viewer_mappings(&mut tx, id).await?;
        tx.commit().await?;
        Self::new(raw.unwrap_or_default(), created.as_deref(), mappings)
    }

    fn new(
        raw: String,
        created: Option<&str>,
        mappings: BTreeMap<String, String>,
    ) -> Result<Self, NoteError> {
        if raw.len() > MAX_RAW_BYTES {
            return Err(LIMIT.into());
        }
        let (rows, earliest) = if raw.trim().is_empty() {
            (vec![], None)
        } else {
            if !raw.trim_start().starts_with('[') {
                return Err(INVALID.into());
            }
            let exceeded = std::cell::Cell::new(false);
            let mut decoder = serde_json::Deserializer::from_str(&raw);
            let result = (&mut decoder)
                .deserialize_seq(Index {
                    raw: &raw,
                    exceeded: &exceeded,
                })
                .map_err(|_| if exceeded.get() { LIMIT } else { INVALID })?;
            decoder.end().map_err(|_| INVALID)?;
            result
        };
        let origin_ms = earliest
            .or_else(|| {
                created
                    .and_then(transcript::parse_created_at)
                    .map(|dt| dt.timestamp_millis() as f64)
            })
            .filter(|n| *n > transcript::EPOCH_THRESHOLD);
        Ok(Self {
            raw,
            rows,
            origin_ms,
            mappings,
            offset: 0,
            view_bytes: 0,
        })
    }

    fn seconds(&self, t: f64) -> f64 {
        self.origin_ms.map_or(t, |start| (t - start) / 1000.0)
    }

    fn page(&mut self) -> Result<TranscriptPage, NoteError> {
        let mut page = TranscriptPage {
            rows: vec![],
            speakers: vec![],
            continuation: None,
        };
        // Covers the page envelope including its UUID continuation.
        let mut bytes = 128;
        let labels = SpeakerLabels::default();
        while page.rows.len() < PAGE_ROWS {
            let Some(entry) = self.rows.get(self.offset) else {
                break;
            };
            let raw = self.raw.get(entry.json.clone()).ok_or(LIMIT)?;
            let segment: Segment = serde_json::from_str(raw).map_err(|_| INVALID)?;
            let name = transcript::identified_speaker(&segment, &self.mappings, &labels)
                .map(|name| transcript::bounded_name(&name).to_owned());
            let id = segment.addressable_speaker();
            let speaker = (name.is_some() || id.is_some()).then(|| PageSpeaker {
                name,
                id: id.map(str::to_owned),
            });
            let speaker_index = speaker.as_ref().map(|item| {
                page.speakers
                    .iter()
                    .position(|s| s == item)
                    .unwrap_or(page.speakers.len())
            });
            let start = segment
                .timestamp
                .map(|t| self.seconds(t))
                .filter(|n| n.is_finite());
            let end = segment
                .end_timestamp
                .map(|t| self.seconds(t))
                .filter(|n| n.is_finite() && start.is_some_and(|s| *n >= s))
                .or_else(|| entry.next_start.map(|n| self.seconds(n)));
            let mut words = segment.words;
            if transcript::spells(&words, &segment.text) {
                if self.origin_ms.is_some() {
                    for word in &mut words {
                        word.start = self.seconds(word.start);
                        word.end = self.seconds(word.end);
                    }
                }
            } else {
                words.clear();
            }
            let row = PagedTranscriptRow {
                index: self.offset,
                start_seconds: start,
                end_seconds: end,
                speaker: speaker_index,
                moved: segment.detected.is_some(),
                text: segment.text,
                words,
            };
            let new_speaker = speaker.filter(|_| speaker_index == Some(page.speakers.len()));
            let mut extra = serialized_bytes(&row)? + 1;
            if let Some(item) = &new_speaker {
                extra += serialized_bytes(item)? + 1;
            }
            if bytes + extra > PAGE_BYTES {
                if page.rows.is_empty() {
                    return Err(LIMIT.into());
                }
                break;
            }
            if self.view_bytes + bytes + extra > VIEW_BYTES {
                return Err(LIMIT.into());
            }
            bytes += extra;
            if let Some(item) = new_speaker {
                page.speakers.push(item);
            }
            page.rows.push(row);
            self.offset += 1;
        }
        self.view_bytes += bytes;
        if self.offset < self.rows.len() {
            page.continuation = Some(uuid::Uuid::new_v4().to_string());
        }
        Ok(page)
    }
}

fn serialized_bytes(value: &impl Serialize) -> Result<usize, NoteError> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Counter(0);
    serde_json::to_writer(&mut count, value)?;
    Ok(count.0)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::notes::{self, NewNote};
    use kw_storage::Db;
    use serde_json::json;

    #[tokio::test]
    async fn pages_intern_legacy_labels_and_preserve_snapshot_indices_timing_and_rename() {
        let db = Db::open_in_memory().await.unwrap();
        let start = 1_700_000_000_000u64;
        let mut segments: Vec<_> = (0..300)
            .map(|i| json!({"text":"word","timestamp":start+i*1000,"speaker":"speaker_0"}))
            .collect();
        segments[256] = json!({"text":"untimed","source":"mic"});
        segments[257] = json!({"text":"word","timestamp":start+257000,"speaker":"speaker_0","speakerName":"Typed","words":[{"text":"word","start":start+257000,"end":start+257500}]});
        let id = notes::create(
            db.pool(),
            &NewNote {
                title: "Paging".into(),
                transcript: Some(json!(segments).to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let legacy_name = "Å".repeat(800);
        sqlx::query("INSERT INTO speaker_mappings(note_id,speaker_id,display_name) VALUES(?,?,?)")
            .bind(id)
            .bind("speaker_0")
            .bind(legacy_name)
            .execute(db.pool())
            .await
            .unwrap();
        let workspace = notes::workspace_note(db.pool(), id).await.unwrap().unwrap();
        assert!(workspace.has_transcript && workspace.note.transcript.is_none());
        let mut pending = PendingPages::default();
        let page = pending.read(db.pool(), id, None).await.unwrap();
        assert_eq!(page.rows.len(), 256);
        assert_eq!(page.speakers.len(), 1);
        let label = "Å".repeat(128);
        assert_eq!(page.speakers[0].name.as_deref(), Some(label.as_str()));
        let wire = serde_json::to_string(&page).unwrap();
        assert_eq!(wire.matches(&label).count(), 1);
        assert!(wire.len() < PAGE_BYTES);
        assert_eq!(page.rows[255].end_seconds, Some(257.0));
        let token = page.continuation.unwrap();
        assert!(pending
            .read(db.pool(), id + 1, Some(token.clone()))
            .await
            .is_err());
        sqlx::query("UPDATE speaker_mappings SET display_name='Changed' WHERE note_id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let second = pending
            .read(db.pool(), id, Some(token.clone()))
            .await
            .unwrap();
        assert!(pending.read(db.pool(), id, Some(token)).await.is_err());
        assert_eq!(second.rows[0].index, 256);
        assert_eq!(second.rows[1].words[0].start, 257.0);
        assert_eq!(second.rows[1].words[0].end, 257.5);
        assert_eq!(second.speakers[second.rows[1].speaker.unwrap()].id, None);
        assert_eq!(
            second.speakers[second.rows[1].speaker.unwrap()]
                .name
                .as_deref(),
            Some("Typed")
        );
        assert_eq!(
            second.speakers[second.rows[2].speaker.unwrap()]
                .name
                .as_deref(),
            Some(label.as_str())
        );
        assert!(second.continuation.is_none());
        assert_eq!(
            pending.read(db.pool(), id, None).await.unwrap().speakers[0]
                .name
                .as_deref(),
            Some("Changed")
        );
    }

    #[test]
    fn legacy_rows_and_actual_serialized_output_have_independent_bounds() {
        let row = json!({"text":"line".repeat(110_000),"timestamp":0}).to_string();
        let mut reader =
            Reader::new(format!("[{row},{row},{row}]"), None, BTreeMap::new()).unwrap();
        let first = reader.page().unwrap();
        assert_eq!(first.rows.len(), 2);
        assert!(serde_json::to_vec(&first).unwrap().len() <= PAGE_BYTES);
        assert_eq!(reader.page().unwrap().rows[0].index, 2);
        let almost = json!([{"text":"x".repeat(PAGE_BYTES-24)}]).to_string();
        assert!(almost.len() < PAGE_BYTES);
        assert_eq!(
            Reader::new(almost, None, BTreeMap::new())
                .unwrap()
                .page()
                .unwrap_err()
                .to_string(),
            LIMIT
        );
        let invalid = r#"[{"text":{"private":"synthetic private detail"}}]"#;
        assert_eq!(
            Reader::new(invalid.into(), None, BTreeMap::new())
                .unwrap()
                .page()
                .unwrap_err()
                .to_string(),
            INVALID
        );
        let huge = json!([{"text":"x".repeat(PAGE_BYTES)}]).to_string();
        assert!(Reader::new(huge, None, BTreeMap::new()).is_err());
        let tiny = format!(
            "[{}]",
            std::iter::repeat_n("{}", MAX_ROWS + 1)
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(Reader::new(tiny, None, BTreeMap::new()).is_err());
        let mut reader = Reader::new("[{}]".into(), None, BTreeMap::new()).unwrap();
        reader.view_bytes = VIEW_BYTES;
        assert!(reader.page().is_err());
    }

    #[tokio::test]
    async fn oversized_old_raw_transcript_is_omitted_from_editor_and_refused_before_decode() {
        let db = Db::open_in_memory().await.unwrap();
        let id = notes::create(
            db.pool(),
            &NewNote {
                title: "Legacy".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // Raw bytes from an old store can exceed the shared-note import ceiling.
        sqlx::query("UPDATE notes SET transcript=CAST(zeroblob(?) AS TEXT) WHERE id=?")
            .bind(MAX_RAW_BYTES as i64 + 1)
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let detail = notes::workspace_note(db.pool(), id).await.unwrap().unwrap();
        assert!(detail.has_transcript);
        assert!(detail.note.transcript.is_none());
        assert_eq!(
            Reader::load(db.pool(), id)
                .await
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some(LIMIT)
        );
    }
}
