//! Portable folder snapshots. File bytes and local database identities never mix.
mod archive;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, Row, SqlitePool};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use ts_rs::TS;
use uuid::Uuid;

pub type ShareResult<T> = Result<T, ShareError>;

/// What stopped a share. File and package errors keep their own words, which
/// say what to do about them (a full disk, a damaged package). A database's
/// words are for the log.
#[derive(Debug, thiserror::Error)]
pub enum ShareError {
    #[error("Sharing cancelled.")]
    Cancelled,
    #[error("{0}")]
    Refused(String),
    #[error("Could not access note storage. Please retry.")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    File(#[from] std::io::Error),
    #[error(transparent)]
    Package(#[from] zip::result::ZipError),
    #[error(transparent)]
    Format(#[from] serde_json::Error),
    #[error(transparent)]
    Id(#[from] uuid::Error),
    #[error(transparent)]
    Audio(#[from] hound::Error),
    #[error(transparent)]
    Range(#[from] std::num::TryFromIntError),
}
impl From<&'static str> for ShareError {
    fn from(message: &'static str) -> Self {
        Self::Refused(message.to_owned())
    }
}
impl From<String> for ShareError {
    fn from(message: String) -> Self {
        Self::Refused(message)
    }
}
impl From<ShareError> for String {
    fn from(error: ShareError) -> Self {
        if let ShareError::Database(cause) = &error {
            tracing::warn!(failure = %kw_storage::database_diagnostic(cause), "folder sharing failed");
        }
        error.to_string()
    }
}
pub const MAX_NOTES: usize = 10_000;
pub const MAX_TOTAL: u64 = 32 * 1024 * 1024 * 1024;
pub const MAX_AUDIO: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_NOTE: u64 = 16 * 1024 * 1024;
pub const MAX_DOCUMENTS: u64 = 256 * 1024 * 1024;
pub const MAX_MANIFEST: u64 = 8 * 1024 * 1024;
fn err(e: impl Into<ShareError>) -> ShareError {
    e.into()
}
fn cancelled(cancel: &AtomicBool) -> ShareResult<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(ShareError::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ShareOptions {
    pub personal_notes: bool,
    pub summaries: bool,
    pub transcripts: bool,
    pub recordings: bool,
}
impl Default for ShareOptions {
    fn default() -> Self {
        Self {
            personal_notes: false,
            summaries: true,
            transcripts: false,
            recordings: false,
        }
    }
}
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ShareNotePreview {
    pub id: i64,
    pub title: String,
    pub recording_bytes: u64,
    pub recording_missing: bool,
    pub text_bytes: u64,
    pub personal_bytes: u64,
    pub summary_bytes: u64,
    pub transcript_bytes: u64,
    pub source_bytes: u64,
}
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SharePreview {
    pub folder_name: String,
    pub notes: Vec<ShareNotePreview>,
    pub options: ShareOptions,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct PortableSummary {
    pub revision: i64,
    pub edited: bool,
    pub source_hash: Option<String>,
    pub source_transcript: Option<String>,
    pub references_json: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub language: Option<String>,
    pub prompt_version: Option<i64>,
    pub generated_at: Option<String>,
}

#[derive(FromRow)]
struct StoredSummary {
    #[sqlx(flatten)]
    summary: PortableSummary,
    names_changed: bool,
}

impl StoredSummary {
    fn portable(mut self, note: &crate::Note, participants: Option<&str>) -> PortableSummary {
        if let Some(hash) = &mut self.summary.source_hash {
            // Version 1 compares this field with a hex digest. A reserved non-hex
            // value keeps an existing warning even in old readers, without
            // exporting a hash of private email addresses or historical names.
            if crate::summary::source_changed(hash, note, self.names_changed) {
                *hash = "outdated".into();
            } else if participants != note.participants.as_deref() {
                *hash = crate::summary::source_hash(
                    note.transcript.as_deref().unwrap_or_default(),
                    participants,
                );
            }
        }
        self.summary
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableRecording {
    pub entry: String,
    pub duration_seconds: Option<f64>,
    pub original_filename: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortableNote {
    pub title: String,
    pub content: String,
    pub note_type: String,
    pub enhanced_content: Option<String>,
    pub transcript: Option<String>,
    pub participants: Option<String>,
    pub audio_duration_seconds: Option<f64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    #[serde(deserialize_with = "bounded_speaker_mappings")]
    pub speakers: BTreeMap<String, String>,
    pub summary: Option<PortableSummary>,
    pub recording: Option<PortableRecording>,
}
fn bounded_speaker_mappings<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Mappings;
    impl<'de> serde::de::Visitor<'de> for Mappings {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("the speaker mappings for one shared note")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut speakers = BTreeMap::new();
            let mut count = 0;
            while let Some(key) = map.next_key::<String>()? {
                if count == MAX_MAPPINGS_PER_NOTE {
                    return Err(serde::de::Error::custom(
                        "A shared note contains too many speaker mappings.",
                    ));
                }
                count += 1;
                speakers.insert(key, map.next_value()?);
            }
            Ok(speakers)
        }
    }
    deserializer.deserialize_map(Mappings)
}

#[derive(Debug)]
pub struct ExportNote {
    pub entry: String,
    pub note: PortableNote,
    pub audio_source: Option<PathBuf>,
}
#[derive(Debug)]
pub struct ExportSnapshot {
    pub folder_name: String,
    pub options: ShareOptions,
    pub notes: Vec<ExportNote>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct InventoryEntry {
    path: String,
    bytes: u64,
    sha256: String,
}
#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format_version: u32,
    package_id: String,
    exported_at: String,
    folder_name: String,
    options: ShareOptions,
    notes: Vec<String>,
    entries: Vec<InventoryEntry>,
}
#[derive(Debug)]
pub struct StagedFolder {
    pub preview: SharePreview,
    pub notes: Vec<PortableNote>,
    pub directory: PathBuf,
    pending_audio: Option<(zip::ZipArchive<archive::PackageReader>, Vec<InventoryEntry>)>,
}

pub async fn preview(
    pool: &SqlitePool,
    recordings: &Path,
    folder_id: i64,
) -> ShareResult<SharePreview> {
    let folder_name: String = sqlx::query_scalar("SELECT name FROM folders WHERE id=?")
        .bind(folder_id)
        .fetch_optional(pool)
        .await
        .map_err(err)?
        .ok_or("This folder no longer exists.")?;
    // Do not load private bodies or audio into a preview. Measure each
    // field separately so exclusions change the estimate and eligibility.
    // Match str::trim in the transactional snapshot, including nonbreaking
    // spaces pasted from rich text. SQLite's default trim removes only U+0020.
    const SPACE: &str = "\t\n\u{b}\u{c}\r \u{85}\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}";
    let rows = sqlx::query(r"SELECT n.id,n.title,r.storage_key,
        CASE WHEN length(trim(n.content,?1))>0 THEN length(CAST(n.content AS BLOB)) ELSE 0 END AS personal_bytes,
        CASE WHEN length(trim(n.enhanced_content,?1))>0 THEN length(CAST(n.enhanced_content AS BLOB)) ELSE 0 END AS summary_bytes,
        CASE WHEN trim(n.transcript,?1) NOT IN ('','[]') THEN length(CAST(n.transcript AS BLOB)) ELSE 0 END AS transcript_bytes,
        COALESCE(length(CAST(m.source_transcript AS BLOB)),0) AS source_bytes
        FROM notes n LEFT JOIN note_recordings r ON r.note_id=n.id
        LEFT JOIN note_summary_meta m ON m.note_id=n.id
        WHERE n.folder_id=?2 AND n.trashed_at IS NULL ORDER BY n.created_at,n.id LIMIT 10001")
        .bind(SPACE).bind(folder_id).fetch_all(pool).await.map_err(err)?;
    if rows.len() > MAX_NOTES {
        return Err("A shared folder can contain at most 10,000 notes.".into());
    }
    let mut notes = Vec::new();
    for row in rows {
        let key: Option<String> = row.get("storage_key");
        let metadata = key
            .as_deref()
            .and_then(|k| crate::recordings::resolve(recordings, k))
            .and_then(|p| fs::symlink_metadata(p).ok());
        let missing = key.is_some()
            && !metadata
                .as_ref()
                .is_some_and(|m| m.is_file() && !m.file_type().is_symlink());
        let bytes = |name: &str| row.get::<i64, _>(name).max(0) as u64;
        let personal_bytes = bytes("personal_bytes");
        let summary_bytes = bytes("summary_bytes");
        let transcript_bytes = bytes("transcript_bytes");
        let source_bytes = bytes("source_bytes");
        notes.push(ShareNotePreview {
            id: row.get("id"),
            title: row.get("title"),
            recording_bytes: metadata.map_or(0, |m| m.len()),
            recording_missing: missing,
            personal_bytes,
            summary_bytes,
            transcript_bytes,
            source_bytes,
            text_bytes: personal_bytes + summary_bytes + transcript_bytes + source_bytes,
        });
    }
    let total_bytes = notes.iter().map(|n| n.recording_bytes + n.text_bytes).sum();
    Ok(SharePreview {
        folder_name,
        notes,
        options: ShareOptions::default(),
        total_bytes,
    })
}

/// All selected database content is captured on the same read transaction.
pub async fn capture(
    pool: &SqlitePool,
    recordings: &Path,
    folder_id: i64,
    ids: &[i64],
    options: ShareOptions,
) -> ShareResult<ExportSnapshot> {
    if ids.is_empty()
        || ids.len() > MAX_NOTES
        || ids.iter().collect::<HashSet<_>>().len() != ids.len()
    {
        return Err("Choose between 1 and 10,000 different notes.".into());
    }
    let mut tx = pool.begin().await.map_err(err)?;
    let folder_name = sqlx::query_scalar("SELECT name FROM folders WHERE id=?")
        .bind(folder_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(err)?
        .ok_or("This folder no longer exists.")?;
    let mut notes = Vec::new();
    let mut document_bytes = 0;
    let mut mappings_total = 0;
    // Every column `Note` decodes, so a column added to it is read here too.
    // A note moved to Trash since the preview is not packed (KNEG-401).
    let select_note = format!(
        "SELECT {} FROM notes WHERE id=? AND folder_id=? AND trashed_at IS NULL",
        crate::notes::COLUMNS
    );
    let select_summary = format!(
        "SELECT revision,edited,source_hash,source_transcript,references_json,provider,model,
                language,prompt_version,generated_at,
                source_speakers IS NOT NULL AND source_speakers <> {} AS names_changed
         FROM note_summary_meta AS m WHERE m.note_id=?",
        crate::summary::speakers_sql("m.note_id")
    );
    for id in ids {
        let note: crate::Note = sqlx::query_as(&select_note)
            .bind(id)
            .bind(folder_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(err)?
            .ok_or("A selected note was moved or deleted. Reopen Share folder and try again.")?;
        let speakers = if options.transcripts {
            sqlx::query_as::<_, (String, String)>(
                "SELECT speaker_id,display_name FROM speaker_mappings WHERE note_id=? LIMIT ?",
            )
            .bind(id)
            .bind((MAX_MAPPINGS_PER_NOTE + 1) as i64)
            .fetch_all(&mut *tx)
            .await
            .map_err(err)?
            .into_iter()
            .collect()
        } else {
            BTreeMap::new()
        };
        let participants = portable_participants(note.participants.as_deref());
        let summary = if options.summaries && options.transcripts && note.enhanced_content.is_some()
        {
            sqlx::query_as::<_, StoredSummary>(&select_summary)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .map(|stored| stored.portable(&note, participants.as_deref()))
        } else {
            None
        };
        let enhanced_content = if options.summaries {
            note.enhanced_content.map(|s| {
                if options.transcripts {
                    s
                } else {
                    crate::summary::plain_text(&s)
                }
            })
        } else {
            None
        };
        let recording: Option<(String, Option<f64>, Option<String>)> = if options.recordings {
            sqlx::query_as("SELECT storage_key,duration_seconds,original_filename FROM note_recordings WHERE note_id=?").bind(id).fetch_optional(&mut *tx).await.map_err(err)?
        } else {
            None
        };
        let portable_id = Uuid::new_v4();
        let mut audio_source = None;
        let recording = if let Some((key, duration_seconds, original_filename)) = recording {
            audio_source = Some(
                crate::recordings::resolve(recordings, &key)
                    .ok_or("A recording filename is invalid.")?,
            );
            Some(PortableRecording {
                entry: format!("recordings/{portable_id}.wav"),
                duration_seconds,
                original_filename: original_filename
                    .and_then(|s| s.rsplit(['/', '\\']).next().map(str::to_owned)),
            })
        } else {
            None
        };
        let portable = PortableNote {
            title: note.title,
            content: if options.personal_notes {
                note.content
            } else {
                String::new()
            },
            note_type: note.note_type,
            enhanced_content,
            transcript: if options.transcripts {
                note.transcript
            } else {
                None
            },
            participants,
            audio_duration_seconds: note.audio_duration_seconds,
            created_at: note.created_at,
            updated_at: note.updated_at,
            speakers,
            summary,
            recording,
        };
        // Recheck the filtered snapshot inside the read transaction. A
        // summary removed after preview must not leak its title alone.
        if portable.content.trim().is_empty()
            && portable
                .enhanced_content
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            && portable
                .transcript
                .as_deref()
                .is_none_or(|s| matches!(s.trim(), "" | "[]"))
            && portable.recording.is_none()
        {
            return Err("A selected note has no content for these choices. Reopen sharing and review the selection.".into());
        }
        mappings_total += portable.speakers.len();
        if mappings_total > MAX_MAPPINGS_PER_PACKAGE {
            return Err("The shared folder contains too many speaker mappings.".into());
        }
        let size = serde_json::to_vec(&portable).map_err(err)?.len() as u64;
        validate_note(&portable, options)?;
        document_bytes += size;
        if size > MAX_NOTE || document_bytes > MAX_DOCUMENTS {
            return Err("The selected note text exceeds the sharing limit (16 MiB per note, 256 MiB total).".into());
        }
        notes.push(ExportNote {
            entry: format!("notes/{portable_id}.json"),
            note: portable,
            audio_source,
        });
    }
    tx.commit().await.map_err(err)?;
    Ok(ExportSnapshot {
        folder_name,
        options,
        notes,
    })
}

fn copy_checked(
    reader: &mut impl Read,
    writer: &mut impl Write,
    limit: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> ShareResult<(u64, String)> {
    let mut buffer = [0u8; 64 * 1024];
    let mut count = 0;
    let mut hash = Sha256::new();
    loop {
        cancelled(cancel)?;
        let n = reader.read(&mut buffer).map_err(err)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > limit {
            return Err("The package exceeds the allowed size.".into());
        }
        let data = buffer.get(..n).ok_or("Could not read package bytes.")?;
        writer.write_all(data).map_err(err)?;
        hash.update(data);
        progress(n as u64);
    }
    Ok((count, format!("{:x}", hash.finalize())))
}

/// Writes a temporary file supplied by the desktop; publication is separate.
pub fn write_package(
    file: &mut File,
    snapshot: ExportSnapshot,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> ShareResult<()> {
    let mut zip = zip::ZipWriter::new(file);
    let mut entries = Vec::new();
    let mut total = 0;
    let mut note_paths = Vec::new();
    for item in snapshot.notes {
        let bytes = serde_json::to_vec(&item.note).map_err(err)?;
        zip.start_file(
            &item.entry,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(err)?;
        let (size, sha256) = copy_checked(
            &mut bytes.as_slice(),
            &mut zip,
            MAX_NOTE,
            cancel,
            &mut progress,
        )?;
        total += size;
        note_paths.push(item.entry.clone());
        entries.push(InventoryEntry {
            path: item.entry,
            bytes: size,
            sha256,
        });
        if let (Some(source), Some(recording)) = (item.audio_source, item.note.recording) {
            let metadata = fs::symlink_metadata(&source).map_err(|_|format!("The recording for ‘{}’ is missing. Retry without recordings or restore the file.",item.note.title))?;
            if !metadata.is_file() || metadata.file_type().is_symlink() {
                return Err("A recording is not a regular file.".into());
            }
            if metadata.len() > MAX_AUDIO || metadata.len() > MAX_TOTAL.saturating_sub(total) {
                return Err("A recording exceeds the sharing size limit.".into());
            }
            validate_audio(&source, cancel)?;
            zip.start_file(
                &recording.entry,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored)
                    .large_file(true),
            )
            .map_err(err)?;
            let mut audio = File::open(source).map_err(err)?;
            let (size, sha256) = copy_checked(
                &mut audio,
                &mut zip,
                MAX_AUDIO.min(MAX_TOTAL.saturating_sub(total)),
                cancel,
                &mut progress,
            )?;
            total += size;
            entries.push(InventoryEntry {
                path: recording.entry,
                bytes: size,
                sha256,
            });
        }
        if total > MAX_TOTAL {
            return Err("A shared package can contain at most 32 GiB.".into());
        }
    }
    let manifest = Manifest {
        format_version: 1,
        package_id: Uuid::new_v4().to_string(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        folder_name: snapshot.folder_name,
        options: snapshot.options,
        notes: note_paths,
        entries,
    };
    let bytes = serde_json::to_vec(&manifest).map_err(err)?;
    if bytes.len() as u64 > MAX_MANIFEST || total + bytes.len() as u64 > MAX_TOTAL {
        return Err("The package manifest exceeds the sharing limit.".into());
    }
    cancelled(cancel)?;
    zip.start_file(
        "manifest.json",
        zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated),
    )
    .map_err(err)?;
    zip.write_all(&bytes).map_err(err)?;
    zip.finish().map_err(err)?.sync_all().map_err(err)?;
    Ok(())
}

fn valid_entry(path: &str, prefix: &str, suffix: &str) -> bool {
    path.strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .is_some_and(|s| Uuid::parse_str(s).is_ok() && !s.contains(['/', '\\']))
}
const MAX_MAPPINGS_PER_NOTE: usize = 128;
const MAX_MAPPINGS_PER_PACKAGE: usize = 4096;

fn portable_participants(raw: Option<&str>) -> Option<String> {
    use serde_json::Value;
    let entries: Vec<Value> = serde_json::from_str(raw?).ok()?;
    let names: Vec<Value> = entries
        .into_iter()
        .filter_map(|entry| {
            let name = entry
                .as_str()
                .or_else(|| entry.get("displayName")?.as_str())?
                .trim();
            if name.is_empty() || name.contains('@') {
                return None;
            }
            Some(if entry.is_string() {
                Value::String(name.into())
            } else {
                serde_json::json!({ "displayName": name })
            })
        })
        .collect();
    if names.is_empty() {
        None
    } else {
        serde_json::to_string(&names).ok()
    }
}

fn validate_note(note: &PortableNote, options: ShareOptions) -> ShareResult<()> {
    if note.speakers.len() > MAX_MAPPINGS_PER_NOTE {
        return Err("A shared note contains too many speaker mappings.".into());
    }
    if note
        .speakers
        .values()
        .any(|name| name.len() > crate::transcript::MAX_SPEAKER_NAME_BYTES)
    {
        return Err("A mapped speaker name exceeds the supported length.".into());
    }
    if !note.speakers.is_empty() {
        if let Ok(segments) = crate::transcript::parse_stored(note.transcript.as_deref()) {
            if !crate::transcript::speaker_mappings_fit(&segments, &note.speakers) {
                return Err(
                    "Mapped speaker names would expand beyond the transcript size limit.".into(),
                );
            }
        }
    }
    if (!options.personal_notes && !note.content.is_empty())
        || (!options.summaries && (note.enhanced_content.is_some() || note.summary.is_some()))
        || (!options.transcripts
            && (note.transcript.is_some() || !note.speakers.is_empty() || note.summary.is_some()))
        || (!options.recordings && note.recording.is_some())
    {
        return Err("The package contains content its manifest says is excluded.".into());
    }
    if let Some(summary) = &note.summary {
        let references: Vec<crate::summary::SummaryReference> =
            serde_json::from_str(&summary.references_json).map_err(err)?;
        if !references.is_empty() {
            let source = summary
                .source_transcript
                .as_deref()
                .ok_or("Summary references have no source transcript.")?;
            let segments: Vec<crate::transcript::Segment> =
                serde_json::from_str(source).map_err(err)?;
            if references.iter().any(|r| r.row_index >= segments.len()) {
                return Err("A summary source reference is invalid.".into());
            }
        }
    }
    Ok(())
}
fn validate_audio(path: &Path, cancel: &AtomicBool) -> ShareResult<()> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| format!("A shared recording is not a valid WAV file: {e}"))?;
    let spec = reader.spec();
    if spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
        || !(1..=2).contains(&spec.channels)
        || spec.sample_rate == 0
        || reader.duration() == 0
    {
        return Err(
            "Shared recordings must be nonempty 16-bit PCM WAV audio with one or two channels."
                .into(),
        );
    }
    for sample in reader.samples::<i16>() {
        cancelled(cancel)?;
        sample.map_err(err)?;
    }
    Ok(())
}

/// Validate the catalog and note documents. Recording bytes stay in the open package until confirmation.
pub fn stage_package(
    source: &Path,
    directory: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> ShareResult<StagedFolder> {
    let mut zip = archive::open(File::open(source).map_err(err)?)?;
    if zip.len() > 2 * MAX_NOTES + 1 {
        return Err("A package can contain at most 20,001 entries.".into());
    }
    let mut actual = HashSet::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(err)?;
        if entry.encrypted()
            || entry.is_dir()
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
            || !actual.insert(entry.name().map_err(err)?.into_owned())
        {
            return Err(
                "Encrypted, duplicate, directory and symbolic-link entries are not supported."
                    .into(),
            );
        }
    }
    let mut bytes = Vec::new();
    let manifest_bytes = copy_checked(
        &mut zip.by_name("manifest.json").map_err(err)?,
        &mut bytes,
        MAX_MANIFEST,
        cancel,
        |_| {},
    )?
    .0;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(err)?;
    if manifest.format_version != 1 {
        return Err(
            "This sharing format is not supported. Update KnegisWhisper and try again.".into(),
        );
    }
    Uuid::parse_str(&manifest.package_id).map_err(err)?;
    if manifest.notes.is_empty()
        || manifest.notes.len() > MAX_NOTES
        || manifest.folder_name.trim().is_empty()
    {
        return Err("The package must contain a named folder with 1 to 10,000 notes.".into());
    }
    let mut expected = HashSet::from(["manifest.json".to_owned()]);
    let mut total = manifest_bytes;
    let mut documents = 0;
    kw_storage::paths::ensure_private_directory(directory).map_err(err)?;
    let mut note_documents = HashMap::new();
    let mut recordings = Vec::new();
    let mut inventory_notes = HashSet::new();
    let mut mappings_total = 0;
    let mut inventory_audio = HashMap::new();
    for entry in &manifest.entries {
        let note = valid_entry(&entry.path, "notes/", ".json");
        let audio = valid_entry(&entry.path, "recordings/", ".wav");
        if (!note && !audio) || !expected.insert(entry.path.clone()) {
            return Err("The package inventory contains an unsafe or duplicate filename.".into());
        }
        let limit = if note { MAX_NOTE } else { MAX_AUDIO };
        if entry.bytes > limit || entry.sha256.len() != 64 {
            return Err("An entry exceeds its size limit or has an invalid digest.".into());
        }
        let mut input = zip.by_name(&entry.path).map_err(err)?;
        if input.size() != entry.bytes {
            return Err("An entry size disagrees with the manifest.".into());
        }
        total = total
            .checked_add(entry.bytes)
            .ok_or("Package size overflow.")?;
        if total > MAX_TOTAL {
            return Err("The package exceeds its total size limit.".into());
        }
        if audio {
            if input.compression() != zip::CompressionMethod::Stored {
                return Err("Shared WAV entries must use the uncompressed package format.".into());
            }
            inventory_audio.insert(entry.path.clone(), entry.bytes);
            recordings.push(entry.clone());
            continue;
        }
        documents += entry.bytes;
        if documents > MAX_DOCUMENTS {
            return Err("The package exceeds its total text limit.".into());
        }
        let mut bytes = Vec::new();
        let (size, digest) =
            copy_checked(&mut input, &mut bytes, entry.bytes, cancel, &mut progress)?;
        if size != entry.bytes || digest != entry.sha256 {
            return Err("A shared note is damaged.".into());
        }
        let mut note: PortableNote = serde_json::from_slice(&bytes).map_err(err)?;
        validate_note(&note, manifest.options)?;
        note.participants = portable_participants(note.participants.as_deref());
        mappings_total += note.speakers.len();
        if mappings_total > MAX_MAPPINGS_PER_PACKAGE {
            return Err("The shared folder contains too many speaker mappings.".into());
        }
        if !note.speakers.is_empty() {
            let segments =
                crate::transcript::parse_stored(note.transcript.as_deref()).map_err(err)?;
            // A moved line can be put back, so the speaker it had keeps their name too.
            let used: HashSet<_> = segments
                .into_iter()
                .flat_map(|row| [row.speaker, row.detected.and_then(|before| before.speaker)])
                .flatten()
                .collect();
            note.speakers.retain(|speaker, _| used.contains(speaker));
        }
        note_documents.insert(entry.path.clone(), (note, size));
        inventory_notes.insert(entry.path.clone());
    }
    if actual != expected
        || manifest.notes.iter().collect::<HashSet<_>>().len() != manifest.notes.len()
        || inventory_notes != manifest.notes.iter().cloned().collect()
    {
        return Err("The archive files disagree with its inventory.".into());
    }
    let mut notes = Vec::new();
    let mut previews = Vec::new();
    let mut used_audio = HashSet::new();
    for (index, entry) in manifest.notes.iter().enumerate() {
        let (note, text_bytes) = note_documents
            .remove(entry)
            .ok_or("Missing note document.")?;
        let recording_bytes = if let Some(audio) = &note.recording {
            if !used_audio.insert(audio.entry.clone()) {
                return Err("A recording reference is missing or duplicated.".into());
            }
            *inventory_audio
                .get(&audio.entry)
                .ok_or("A recording reference is missing.")?
        } else {
            0
        };
        previews.push(ShareNotePreview {
            id: index as i64,
            title: note.title.clone(),
            recording_bytes,
            recording_missing: false,
            text_bytes,
            personal_bytes: note.content.len() as u64,
            summary_bytes: note.enhanced_content.as_ref().map_or(0, |s| s.len() as u64),
            transcript_bytes: note.transcript.as_ref().map_or(0, |s| s.len() as u64),
            source_bytes: note
                .summary
                .as_ref()
                .and_then(|s| s.source_transcript.as_ref())
                .map_or(0, |s| s.len() as u64),
        });
        notes.push(note);
    }
    if used_audio.len() != inventory_audio.len() {
        return Err("The package contains an unreferenced recording.".into());
    }
    Ok(StagedFolder {
        preview: SharePreview {
            folder_name: manifest.folder_name,
            notes: previews,
            options: manifest.options,
            total_bytes: total,
        },
        notes,
        directory: directory.to_owned(),
        pending_audio: (!recordings.is_empty()).then_some((zip, recordings)),
    })
}

/// Extract recordings only after the user has confirmed the expanded size.
pub fn stage_recordings(
    folder: &mut StagedFolder,
    cancel: &AtomicBool,
    mut available: impl FnMut(&Path) -> std::io::Result<u64>,
    mut progress: impl FnMut(u64),
) -> ShareResult<()> {
    const RESERVE: u64 = 64 * 1024 * 1024;
    let Some((zip, entries)) = folder.pending_audio.as_mut() else {
        return Ok(());
    };
    let required: u64 = entries.iter().map(|entry| entry.bytes).sum();
    if required
        > available(&folder.directory)
            .map_err(err)?
            .saturating_sub(RESERVE)
    {
        return Err("There is not enough free space for the expanded recordings.".into());
    }
    let mut buffer = [0_u8; 64 * 1024];
    for entry in entries {
        cancelled(cancel)?;
        let mut input = zip.by_name(&entry.path).map_err(err)?;
        let name = entry
            .path
            .rsplit('/')
            .next()
            .ok_or("Invalid recording entry.")?;
        let path = folder.directory.join(name);
        let mut options = File::options();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut output = options
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(err)?;
        let mut size = 0_u64;
        let mut digest = Sha256::new();
        loop {
            cancelled(cancel)?;
            let n = input.read(&mut buffer).map_err(err)?;
            if n == 0 {
                break;
            }
            if n as u64 > entry.bytes - size {
                return Err("A recording exceeds its declared length.".into());
            }
            let bytes = buffer.get(..n).ok_or("Invalid recording bytes.")?;
            {
                // Concurrent imports must observe free space after the previous write.
                static STAGING_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _guard = STAGING_WRITE
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if n as u64
                    > available(&folder.directory)
                        .map_err(err)?
                        .saturating_sub(RESERVE)
                {
                    return Err("Recording storage is running low.".into());
                }
                output.write_all(bytes).map_err(err)?;
            }
            digest.update(bytes);
            size += n as u64;
            progress(n as u64);
        }
        if size != entry.bytes || format!("{:x}", digest.finalize()) != entry.sha256 {
            return Err("A shared recording is damaged.".into());
        }
        output.sync_all().map_err(err)?;
        drop(output);
        validate_audio(&path, cancel)?;
    }
    folder.pending_audio = None;
    Ok(())
}

pub async fn journal(
    pool: &SqlitePool,
    id: &str,
    direction: &str,
    staging: &Path,
) -> ShareResult<()> {
    sqlx::query("INSERT INTO folder_share_operations(id,direction,stage,staging_path) VALUES (?,?,'preparing',?)").bind(id).bind(direction).bind(staging.to_string_lossy().as_ref()).execute(pool).await.map_err(err)?;
    Ok(())
}
pub async fn journal_stage(
    pool: &SqlitePool,
    id: &str,
    stage: &str,
    error: Option<&str>,
) -> ShareResult<()> {
    sqlx::query("UPDATE folder_share_operations SET stage=?,error=?,staging_path=CASE WHEN direction='export' AND ?='succeeded' THEN '' ELSE staging_path END WHERE id=?")
        .bind(stage)
        .bind(error)
        .bind(stage)
        .bind(id)
        .execute(pool)
        .await
        .map_err(err)?;
    Ok(())
}

#[derive(Debug, FromRow)]
pub struct SharingReceipt {
    pub id: String,
    pub direction: String,
    pub stage: String,
    pub result_folder_id: Option<i64>,
    pub result_path: Option<String>,
    pub error: Option<String>,
}
pub async fn last_receipt(pool: &SqlitePool) -> ShareResult<Option<SharingReceipt>> {
    sqlx::query_as("SELECT id,direction,stage,result_folder_id,result_path,error FROM folder_share_operations ORDER BY rowid DESC LIMIT 1").fetch_optional(pool).await.map_err(err)
}

pub async fn restore(
    pool: &SqlitePool,
    recordings: &Path,
    id: &str,
    folder: StagedFolder,
    requested_name: &str,
    cancel: &AtomicBool,
) -> ShareResult<i64> {
    if folder.pending_audio.is_some() {
        return Err("Confirm the recording import before saving.".into());
    }
    let requested_name = requested_name.trim();
    if requested_name.is_empty() || requested_name.len() > 1024 {
        return Err("Choose a folder name between 1 and 1,024 bytes.".into());
    }
    cancelled(cancel)?;
    let keys: Vec<String> = folder
        .notes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.recording.is_some())
        .map(|(i, _)| format!("shared-{id}-{i}.wav"))
        .collect();
    sqlx::query("UPDATE folder_share_operations SET stage='saving',recording_keys=? WHERE id=?")
        .bind(serde_json::to_string(&keys).map_err(err)?)
        .bind(id)
        .execute(pool)
        .await
        .map_err(err)?;
    kw_storage::paths::ensure_private_directory(recordings).map_err(err)?;
    for (i, note) in folder.notes.iter().enumerate() {
        if let Some(audio) = &note.recording {
            let source = folder.directory.join(
                audio
                    .entry
                    .split('/')
                    .next_back()
                    .ok_or("Invalid recording entry.")?,
            );
            let destination = recordings.join(format!("shared-{id}-{i}.wav"));
            if destination.exists() {
                return Err("A shared recording destination already exists.".into());
            }
            fs::rename(source, destination).map_err(err)?;
        }
    }
    let mut tx = pool.begin().await.map_err(err)?;
    // The first write holds the SQLite writer lock before choosing a unique name.
    sqlx::query("UPDATE folder_share_operations SET stage='saving' WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(err)?;
    let mut name = requested_name.to_owned();
    let mut suffix = 2;
    while sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM folders WHERE name=?)")
        .bind(&name)
        .fetch_one(&mut *tx)
        .await
        .map_err(err)?
    {
        name = format!("{requested_name} ({suffix})");
        suffix += 1;
    }
    let folder_id: i64 = sqlx::query_scalar("INSERT INTO folders(name) VALUES (?) RETURNING id")
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .map_err(err)?;
    // Baseline the mappings that survived validation, including an empty set.
    // Use the same JSON ordering and escaping as the summary reader.
    let insert_summary = format!(
        "INSERT INTO note_summary_meta(
            note_id,revision,edited,source_hash,source_transcript,references_json,
            provider,model,language,prompt_version,generated_at,source_speakers
         ) VALUES (?,?,?,?,?,?,?,?,?,?,?,{})",
        crate::summary::speakers_sql("?")
    );
    for (i, note) in folder.notes.into_iter().enumerate() {
        let note_id:i64=sqlx::query_scalar("INSERT INTO notes(title,content,note_type,enhanced_content,folder_id,transcript,participants,audio_duration_seconds,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?) RETURNING id")
            .bind(note.title).bind(note.content).bind(note.note_type).bind(note.enhanced_content).bind(folder_id).bind(note.transcript).bind(note.participants).bind(note.audio_duration_seconds).bind(note.created_at).bind(note.updated_at).fetch_one(&mut *tx).await.map_err(err)?;
        if !note.speakers.is_empty() {
            let mut insert = sqlx::QueryBuilder::new(
                "INSERT INTO speaker_mappings(note_id,speaker_id,display_name) ",
            );
            insert.push_values(note.speakers, |mut row, (speaker, name)| {
                row.push_bind(note_id).push_bind(speaker).push_bind(name);
            });
            insert.build().execute(&mut *tx).await.map_err(err)?;
        }
        if let Some(s) = note.summary {
            sqlx::query(&insert_summary)
                .bind(note_id)
                .bind(s.revision)
                .bind(s.edited)
                .bind(s.source_hash)
                .bind(s.source_transcript)
                .bind(s.references_json)
                .bind(s.provider)
                .bind(s.model)
                .bind(s.language)
                .bind(s.prompt_version)
                .bind(s.generated_at)
                .bind(note_id)
                .execute(&mut *tx)
                .await?;
        }
        if let Some(audio) = note.recording {
            sqlx::query("INSERT INTO note_recordings(note_id,storage_key,duration_seconds,original_filename) VALUES (?,?,?,?)").bind(note_id).bind(format!("shared-{id}-{i}.wav")).bind(audio.duration_seconds).bind(audio.original_filename).execute(&mut *tx).await.map_err(err)?;
        }
    }
    sqlx::query(
        "UPDATE folder_share_operations SET stage='succeeded',result_folder_id=? WHERE id=?",
    )
    .bind(folder_id)
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(err)?;
    tx.commit().await.map_err(err)?;
    Ok(folder_id)
}

/// Cleanup is limited to this operation's generated filenames and staging path.
pub async fn cleanup(pool: &SqlitePool, recordings: &Path, id: &str) -> ShareResult<()> {
    Uuid::parse_str(id).map_err(err)?;
    let row=sqlx::query("SELECT direction,staging_path,recording_keys,stage FROM folder_share_operations WHERE id=?").bind(id).fetch_optional(pool).await.map_err(err)?;
    let Some(row) = row else {
        return Ok(());
    };
    let keys: Vec<String> = serde_json::from_str(row.get("recording_keys")).map_err(err)?;
    if row.get::<String, _>("stage") != "succeeded" {
        for key in keys {
            if !crate::recordings::is_valid_storage_key(&key)
                || !key.starts_with(&format!("shared-{id}-"))
            {
                return Err("Refused to clean an unrelated recording.".into());
            }
            let attached: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM note_recordings WHERE storage_key=?)",
            )
            .bind(&key)
            .fetch_one(pool)
            .await
            .map_err(err)?;
            if !attached {
                remove_if_present(&recordings.join(key))?;
            }
        }
    }
    if row.get::<String, _>("staging_path").is_empty()
        || (row.get::<String, _>("direction") == "export"
            && row.get::<String, _>("stage") == "succeeded")
    {
        return Ok(());
    }
    let staging = PathBuf::from(row.get::<String, _>("staging_path"));
    if row.get::<String, _>("direction") == "import" {
        let own = Path::new(".sharing").join(id);
        if !staging.ends_with(&own) {
            return Err("Refused to clean an unrelated staging directory.".into());
        }
        // Where it is now. The row keeps the full path from when it was made,
        // and the data folder can have moved since.
        let staging = recordings.join(own);
        match fs::symlink_metadata(&staging) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {
                fs::remove_dir_all(staging).map_err(err)?
            }
            Ok(_) => return Err("Refused to clean a linked staging directory.".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(err(e)),
        }
    } else {
        if !staging
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with(&format!(".knegis-share-{id}-")))
        {
            return Err("Refused to clean an unrelated export file.".into());
        }
        remove_if_present(&staging)?;
    }
    sqlx::query("UPDATE folder_share_operations SET staging_path='' WHERE id=? AND staging_path=?")
        .bind(id)
        .bind(row.get::<String, _>("staging_path"))
        .execute(pool)
        .await
        .map_err(err)?;
    Ok(())
}
fn remove_if_present(path: &Path) -> ShareResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(e)),
    }
}
pub fn package_digest(path: &Path, cancel: &AtomicBool) -> ShareResult<String> {
    Ok(copy_checked(
        &mut File::open(path).map_err(err)?,
        &mut std::io::sink(),
        MAX_TOTAL + MAX_MANIFEST + 16 * 1024 * 1024,
        cancel,
        |_| {},
    )?
    .1)
}
pub async fn publishing(
    pool: &SqlitePool,
    id: &str,
    destination: &Path,
    digest: &str,
) -> ShareResult<()> {
    sqlx::query("UPDATE folder_share_operations SET stage='publishing',result_path=?,result_digest=? WHERE id=?")
        .bind(destination.to_string_lossy().as_ref()).bind(digest).bind(id).execute(pool).await.map_err(err)?;
    Ok(())
}
pub async fn recover(pool: &SqlitePool, recordings: &Path) -> ShareResult<()> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id,stage,direction FROM folder_share_operations WHERE staging_path!='' AND (direction!='export' OR stage NOT IN ('succeeded','dismissed'))")
            .fetch_all(pool)
            .await
            .map_err(err)?;
    for (id, stage, direction) in rows {
        if stage == "publishing" {
            let result: (Option<String>, Option<String>) = sqlx::query_as(
                "SELECT result_path,result_digest FROM folder_share_operations WHERE id=?",
            )
            .bind(&id)
            .fetch_one(pool)
            .await
            .map_err(err)?;
            if let (Some(path), Some(digest)) = result {
                if package_digest(Path::new(&path), &AtomicBool::new(false))
                    .is_ok_and(|actual| actual == digest)
                {
                    // Reconcile the original staging path once, before relinquishing it.
                    if cleanup(pool, recordings, &id).await.is_err() {
                        tracing::warn!(operation_id = %id, "previous export staging could not be removed");
                    }
                    journal_stage(pool, &id, "succeeded", None).await?;
                    continue;
                }
            }
        }
        // Not an error: this runs at startup, and one file that another
        // program held kept the application from opening at all (KNEG-714).
        // The row keeps its path, so the next start tries again.
        if cleanup(pool, recordings, &id).await.is_err() {
            tracing::warn!(operation_id = %id, %direction, "files from an unfinished share could not be removed");
        }
        if !matches!(
            stage.as_str(),
            "succeeded" | "failed" | "cancelled" | "interrupted" | "dismissed"
        ) {
            journal_stage(pool,&id,"interrupted",Some("The app closed before sharing finished. Choose the folder or package again to retry.")).await?;
        }
    }
    Ok(())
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

    fn everything() -> ShareOptions {
        ShareOptions {
            personal_notes: true,
            summaries: true,
            transcripts: true,
            recordings: true,
        }
    }

    #[test]
    fn portable_speaker_names_are_checked_before_import() {
        let mut note: PortableNote = serde_json::from_value(serde_json::json!({
            "title": "fixture", "content": "", "note_type": "meeting", "speakers": {}
        }))
        .unwrap();
        note.speakers.insert(
            "speaker_0".into(),
            "x".repeat(crate::transcript::MAX_SPEAKER_NAME_BYTES),
        );
        assert!(validate_note(&note, everything()).is_ok());
        note.speakers.get_mut("speaker_0").unwrap().push('x');
        assert!(validate_note(&note, everything()).is_err());
        note.speakers = (0..=MAX_MAPPINGS_PER_NOTE)
            .map(|n| (format!("speaker_{n}"), "Name".into()))
            .collect();
        assert!(validate_note(&note, everything()).is_err());
        assert!(
            serde_json::from_value::<PortableNote>(serde_json::to_value(note).unwrap()).is_err()
        );
    }

    use crate::{notes, recordings, speakers};

    #[tokio::test]
    async fn restore_keeps_all_speaker_mappings_at_the_package_limit() {
        let temp = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open(&temp.path().join("profile").join("notes.db"))
            .await
            .unwrap();
        let mappings: BTreeMap<_, _> = (0..MAX_MAPPINGS_PER_NOTE)
            .map(|i| (format!("speaker_{i}"), format!("Name {i}")))
            .collect();
        let segments: Vec<_> = mappings
            .keys()
            .map(|speaker| serde_json::json!({"text":"fixture", "speaker":speaker}))
            .collect();
        let note: PortableNote = serde_json::from_value(serde_json::json!({
            "title":"fixture","content":"","note_type":"meeting","speakers":mappings,
            "transcript":serde_json::to_string(&segments).unwrap()
        }))
        .unwrap();
        let notes = (0..MAX_MAPPINGS_PER_PACKAGE / MAX_MAPPINGS_PER_NOTE)
            .map(|_| ExportNote {
                entry: format!("notes/{}.json", Uuid::new_v4()),
                note: note.clone(),
                audio_source: None,
            })
            .collect();
        let package = temp.path().join("speakers.knegis");
        let cancel = AtomicBool::new(false);
        write_package(
            &mut File::create(&package).unwrap(),
            ExportSnapshot {
                folder_name: "Speakers".into(),
                options: everything(),
                notes,
            },
            &cancel,
            |_| {},
        )
        .unwrap();
        let (id, staged) = stage(&db, temp.path(), &package).await;
        let folder = restore(db.pool(), temp.path(), &id, staged, "Restored", &cancel)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM speaker_mappings m JOIN notes n ON n.id=m.note_id WHERE n.folder_id=?"
        ).bind(folder).fetch_one(db.pool()).await.unwrap();
        assert_eq!(count as usize, MAX_MAPPINGS_PER_PACKAGE);
    }

    #[tokio::test]
    async fn a_moved_line_and_the_name_it_can_go_back_to_are_shared() {
        // KNEG-578. Every line of speaker_1's was given to speaker_0, so only
        // what the lines had before still says speaker_1.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
            .bind(r#"[{"text":"Moved","timestamp":0.0,"speaker":"speaker_0","detected":{"speaker":"speaker_1","speakerName":null,"speakerIsPlaceholder":false}}]"#)
            .bind(note)
            .execute(db.pool())
            .await
            .unwrap();
        speakers::rename(db.pool(), note, "speaker_1", "Bodil")
            .await
            .unwrap();
        let package = temp.path().join("folder.knegis");
        let options = ShareOptions {
            transcripts: true,
            summaries: false,
            ..ShareOptions::default()
        };
        export(&db, &root, folder, note, options, &package).await;
        let (operation, staged) = stage(&db, &root, &package).await;
        let imported = restore(
            db.pool(),
            &root,
            &operation,
            staged,
            "Copy",
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        let copy = notes::list(db.pool(), None, Some(imported), 10)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let mappings = speakers::mappings(db.pool(), copy.id).await.unwrap();
        assert_eq!(mappings.get("speaker_1").map(String::as_str), Some("Bodil"));
        let raw = notes::get(db.pool(), copy.id)
            .await
            .unwrap()
            .unwrap()
            .transcript;
        let segments = crate::transcript::parse_stored(raw.as_deref()).unwrap();
        assert_eq!(
            segments[0].detected.as_ref().unwrap().speaker.as_deref(),
            Some("speaker_1")
        );
    }

    async fn fixture(root: &Path) -> (kw_storage::Db, i64, i64) {
        fs::create_dir_all(root).unwrap();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = notes::create_folder(db.pool(), "Projekt Åäö")
            .await
            .unwrap();
        let transcript =
            r#"[{"text":"Sökord Göteborg","speaker":"speaker_0","start":0,"end":0.1}]"#;
        let id = notes::create(
            db.pool(),
            &crate::NewNote {
                title: "Möte 日本語".into(),
                content: "PERSONAL-PRIVATE".into(),
                folder_id: Some(folder),
                transcript: Some(transcript.into()),
                participants: Some("[\"Axel\"]".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        speakers::rename(db.pool(), id, "speaker_0", "Åsa")
            .await
            .unwrap();
        sqlx::query("UPDATE notes SET enhanced_content='SUMMARY [source](#summary-source-s1)',created_at='2026-01-02 03:04:05',updated_at='2026-02-03 04:05:06' WHERE id=?").bind(id).execute(db.pool()).await.unwrap();
        sqlx::query("INSERT INTO note_summary_meta(note_id,edited,source_hash,source_transcript,references_json,provider,model) VALUES (?,1,'older-source',?,'[{\"id\":\"s1\",\"rowIndex\":0}]','local','example')").bind(id).bind(transcript).execute(db.pool()).await.unwrap();
        let mut writer = hound::WavWriter::create(
            root.join("original.wav"),
            hound::WavSpec {
                channels: 1,
                sample_rate: 16000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..1600 {
            writer.write_sample(7i16).unwrap();
        }
        writer.finalize().unwrap();
        recordings::attach_and_get(db.pool(), id, "original.wav", Some(0.1), None)
            .await
            .unwrap();
        (db, folder, id)
    }
    async fn export(
        db: &kw_storage::Db,
        root: &Path,
        folder: i64,
        id: i64,
        options: ShareOptions,
        path: &Path,
    ) {
        let snapshot = capture(db.pool(), root, folder, &[id], options)
            .await
            .unwrap();
        write_package(
            &mut File::create(path).unwrap(),
            snapshot,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    }
    async fn stage(db: &kw_storage::Db, root: &Path, package: &Path) -> (String, StagedFolder) {
        let id = Uuid::new_v4().to_string();
        let directory = root.join(".sharing").join(&id);
        journal(db.pool(), &id, "import", &directory).await.unwrap();
        let mut staged =
            stage_package(package, &directory, &AtomicBool::new(false), |_| {}).unwrap();
        stage_recordings(
            &mut staged,
            &AtomicBool::new(false),
            |_| Ok(u64::MAX),
            |_| {},
        )
        .unwrap();
        (id, staged)
    }
    #[tokio::test]
    async fn preview_checks_space_and_defers_recordings_until_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let package = temp.path().join("folder.knegis");
        export(&db, &root, folder, note, everything(), &package).await;
        let directory = temp.path().join("preview");
        let cancel = AtomicBool::new(false);
        let mut staged = stage_package(&package, &directory, &cancel, |_| {}).unwrap();
        assert!(staged.preview.notes[0].recording_bytes > 0);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        assert!(stage_recordings(&mut staged, &cancel, |_| Ok(1024), |_| {}).is_err());
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        stage_recordings(&mut staged, &cancel, |_| Ok(u64::MAX), |_| {}).unwrap();
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn staging_stops_at_the_next_chunk_if_recording_space_falls() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let mut wav = hound::WavWriter::append(root.join("original.wav")).unwrap();
        for _ in 0..65536 {
            wav.write_sample(0i16).unwrap();
        }
        wav.finalize().unwrap();
        let package = temp.path().join("folder.knegis");
        export(&db, &root, folder, note, everything(), &package).await;
        let id = Uuid::new_v4().to_string();
        let directory = root.join(".sharing").join(&id);
        journal(db.pool(), &id, "import", &directory).await.unwrap();
        let cancel = AtomicBool::new(false);
        let mut staged = stage_package(&package, &directory, &cancel, |_| {}).unwrap();
        let mut checks = 0;
        let mut written = 0;
        let error = stage_recordings(
            &mut staged,
            &cancel,
            |_| {
                checks += 1;
                Ok(if checks <= 2 {
                    u64::MAX
                } else {
                    64 * 1024 * 1024
                })
            },
            |bytes| written += bytes,
        )
        .unwrap_err();
        assert!(error.to_string().contains("running low"));
        assert_eq!(written, 64 * 1024);
        drop(staged);
        cleanup(db.pool(), &root, &id).await.unwrap();
        assert!(!directory.exists());
        assert!(root.join("original.wav").is_file());
    }

    #[tokio::test]
    async fn sharing_preserves_summary_warnings_without_exporting_private_inputs() {
        use crate::people::{self, Participant};
        use crate::summary::{self, SummarySettings};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let pool = db.pool();
        let folder = notes::create_folder(pool, "Meetings").await.unwrap();
        let settings = SummarySettings {
            enabled: true,
            provider: "local".into(),
            model: "fixture".into(),
            ..Default::default()
        };
        kw_storage::settings::set(pool, summary::SETTINGS_KEY, &settings)
            .await
            .unwrap();
        for (email, renamed) in [(false, false), (true, false), (true, true)] {
            let id = notes::create(
                pool,
                &crate::NewNote {
                    title: "Budget".into(),
                    note_type: Some("meeting".into()),
                    folder_id: Some(folder),
                    transcript: Some(
                        r#"[{"timestamp":0,"speaker":"speaker_0","text":"I agree."}]"#.into(),
                    ),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            let person = Participant {
                display_name: Some("Alice".into()),
                email: email.then(|| "alice@example.test".into()),
            };
            people::set_participants(pool, id, &[person]).await.unwrap();
            if renamed {
                speakers::rename(pool, id, "speaker_0", "Previous name")
                    .await
                    .unwrap();
            }
            let job = summary::claim(pool).await.unwrap().unwrap();
            assert_eq!(job.note_id, id);
            summary::finish(pool, &job, "Approved.", &[], &[], "en")
                .await
                .unwrap();
            if renamed {
                speakers::rename(pool, id, "speaker_0", "Bea")
                    .await
                    .unwrap();
            }
            assert_eq!(summary::state(pool, id).await.unwrap().outdated, renamed);
            let options = ShareOptions {
                transcripts: true,
                ..ShareOptions::default()
            };
            let package = root.join(format!("case-{id}.knegis"));
            export(&db, root, folder, id, options, &package).await;
            let (operation, staged) = stage(&db, root, &package).await;
            let portable = &staged.notes[0];
            let json = serde_json::to_string(portable).unwrap();
            assert!(!json.contains("example.test"));
            assert!(!json.contains("Previous name"));
            assert!(!json.contains("source_speakers"));
            if email {
                let raw_hash = summary::source_hash(
                    &job.source_transcript,
                    job.source_participants.as_deref(),
                );
                assert!(!json.contains(&raw_hash));
            }
            let imported = restore(
                pool,
                root,
                &operation,
                staged,
                "Copy",
                &AtomicBool::new(false),
            )
            .await
            .unwrap();
            let copy = notes::list(pool, None, Some(imported), 1)
                .await
                .unwrap()
                .pop()
                .unwrap();
            let received = summary::state(pool, copy.id).await.unwrap();
            assert!(!received.legacy);
            assert_eq!(received.outdated, renamed);
            speakers::rename(pool, copy.id, "speaker_0", "New name")
                .await
                .unwrap();
            assert!(summary::state(pool, copy.id).await.unwrap().outdated);
            speakers::rename(pool, copy.id, "speaker_0", if renamed { "Bea" } else { "" })
                .await
                .unwrap();
            assert_eq!(
                summary::state(pool, copy.id).await.unwrap().outdated,
                renamed
            );
        }
    }

    #[tokio::test]
    async fn older_shared_summaries_keep_their_hash_or_legacy_status() {
        use crate::summary;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let (db, folder, id) = fixture(root).await;
        let options = ShareOptions {
            transcripts: true,
            ..ShareOptions::default()
        };
        for old_hash in [None, Some("older-source")] {
            // Version 1 archives from before portable hashes may carry a hash
            // of inputs the recipient cannot reconstruct. Preserve its meaning.
            let mut snapshot = capture(db.pool(), root, folder, &[id], options)
                .await
                .unwrap();
            snapshot.notes[0].note.summary.as_mut().unwrap().source_hash =
                old_hash.map(String::from);
            let path = root.join("old.knegis");
            write_package(
                &mut File::create(&path).unwrap(),
                snapshot,
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
            let (op, staged) = stage(&db, root, &path).await;
            let imported = restore(db.pool(), root, &op, staged, "Old", &AtomicBool::new(false))
                .await
                .unwrap();
            let copy = notes::list(db.pool(), None, Some(imported), 1)
                .await
                .unwrap()
                .pop()
                .unwrap();
            let state = summary::state(db.pool(), copy.id).await.unwrap();
            assert_eq!(state.legacy, old_hash.is_none());
            assert_eq!(state.outdated, old_hash.is_some());
        }
    }

    #[tokio::test]
    async fn portable_people_omit_identity_and_historical_summary_participants() {
        let temp = tempfile::tempdir().unwrap();
        let (db, folder, note) = fixture(temp.path()).await;
        let raw = r#"[{"displayName":"Name only","email":"fixture@example.test"},{"email":"hidden@example.test"}]"#;
        sqlx::query("UPDATE notes SET participants=? WHERE id=?")
            .bind(raw)
            .bind(note)
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE note_summary_meta SET source_participants=? WHERE note_id=?")
            .bind(raw)
            .bind(note)
            .execute(db.pool())
            .await
            .unwrap();
        let snapshot = capture(db.pool(), temp.path(), folder, &[note], everything())
            .await
            .unwrap();
        let outgoing = serde_json::to_string(&snapshot.notes[0].note).unwrap();
        assert!(!outgoing.contains("example.test"));
        assert!(!outgoing.contains("source_participants"));
        assert!(outgoing.contains("Name only"));
        assert_eq!(
            portable_participants(Some(raw)).as_deref(),
            Some(r#"[{"displayName":"Name only"}]"#)
        );
        assert!(portable_participants(Some(
            r#"[{"displayName":"fixture@example.test"},{"email":"fixture@example.test"}]"#
        ))
        .is_none());
    }

    #[tokio::test]
    async fn legacy_import_cannot_rename_an_existing_person() {
        use serde_json::Value;
        let temp = tempfile::tempdir().unwrap();
        let (db, folder, note) = fixture(temp.path()).await;
        let local = r#"[{"displayName":"Original","email":"fixture@example.test"}]"#;
        let incoming = r#"[{"displayName":"Imported","email":"fixture@example.test"}]"#;
        sqlx::query("UPDATE notes SET participants=? WHERE id=?")
            .bind(local)
            .bind(note)
            .execute(db.pool())
            .await
            .unwrap();
        let package = temp.path().join("legacy.knegis");
        export(&db, temp.path(), folder, note, everything(), &package).await;
        rewrite(&package, |manifest, entries| {
            let (name, bytes) = entries
                .iter_mut()
                .find(|(name, _)| name.starts_with("notes/"))
                .unwrap();
            let mut doc: Value = serde_json::from_slice(bytes).unwrap();
            doc["participants"] = Value::String(incoming.to_owned());
            doc["summary"]["source_participants"] = Value::String(incoming.to_owned());
            *bytes = serde_json::to_vec(&doc).unwrap();
            let item = manifest
                .entries
                .iter_mut()
                .find(|entry| &entry.path == name)
                .unwrap();
            item.bytes = bytes.len() as u64;
            item.sha256 = format!("{:x}", Sha256::digest(bytes));
        });
        let (id, staged) = stage(&db, temp.path(), &package).await;
        let dest = restore(
            db.pool(),
            temp.path(),
            &id,
            staged,
            "Imported",
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        let people = crate::people::people(db.pool()).await.unwrap();
        assert_eq!(people.len(), 1);
        assert_eq!(people[0].name.as_deref(), Some("Original"));
        assert_eq!(people[0].note_count, 1);
        let prior: Option<String> = sqlx::query_scalar("SELECT source_participants FROM note_summary_meta JOIN notes ON notes.id=note_id WHERE folder_id=?")
            .bind(dest).fetch_one(db.pool()).await.unwrap();
        assert!(prior.is_none());
    }

    #[tokio::test]
    async fn package_index_checks_the_declared_directory_budget() {
        use std::io::{Seek, SeekFrom};
        let temp = tempfile::tempdir().unwrap();
        let (db, folder, note) = fixture(temp.path()).await;
        let package = temp.path().join("folder.knegis");
        export(&db, temp.path(), folder, note, everything(), &package).await;
        let mut file = File::options().write(true).open(&package).unwrap();
        file.seek(SeekFrom::End(-14)).unwrap();
        for _ in 0..2 {
            file.write_all(&20_002u16.to_le_bytes()).unwrap();
        }
        drop(file);
        let error = archive::open(File::open(package).unwrap()).unwrap_err();
        assert!(error.to_string().contains("ZIP directory"));
    }

    #[tokio::test]
    async fn ordinary_zip64_directory_opens_without_gigabyte_fixtures() {
        use std::io::{Seek, SeekFrom};
        let temp = tempfile::tempdir().unwrap();
        let (db, folder, note) = fixture(temp.path()).await;
        let package = temp.path().join("zip64.knegis");
        export(&db, temp.path(), folder, note, everything(), &package).await;
        let mut file = File::options()
            .read(true)
            .write(true)
            .open(&package)
            .unwrap();
        let offset = file.seek(SeekFrom::End(-22)).unwrap();
        let mut end = [0u8; 22];
        file.read_exact(&mut end).unwrap();
        let count = u16::from_le_bytes(end[10..12].try_into().unwrap()) as u64;
        let size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as u64;
        let start = u32::from_le_bytes(end[16..20].try_into().unwrap()) as u64;
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(b"PK\x06\x06").unwrap();
        file.write_all(&44u64.to_le_bytes()).unwrap();
        file.write_all(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0])
            .unwrap();
        for field in [count, count, size, start] {
            file.write_all(&field.to_le_bytes()).unwrap();
        }
        file.write_all(b"PK\x06\x07\0\0\0\0").unwrap();
        file.write_all(&offset.to_le_bytes()).unwrap();
        file.write_all(&1u32.to_le_bytes()).unwrap();
        end[8..20].fill(0xff);
        file.write_all(&end).unwrap();
        drop(file);
        let preview = stage_package(
            &package,
            &temp.path().join("stage"),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(preview.notes.len(), 1);
    }

    #[tokio::test]
    async fn finished_exports_release_the_external_staging_name() {
        let temp = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let id = Uuid::new_v4().to_string();
        let old = temp.path().join(format!(".knegis-share-{id}-staging"));
        journal(db.pool(), &id, "export", &old).await.unwrap();
        journal_stage(db.pool(), &id, "succeeded", None)
            .await
            .unwrap();
        fs::create_dir(&old).unwrap();
        recover(db.pool(), temp.path()).await.unwrap();
        assert!(old.is_dir());
    }

    #[tokio::test]
    async fn round_trip_preserves_sources_audio_search_dates_and_independent_copies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let package = temp.path().join("folder.knegis");
        export(&db, &root, folder, note, everything(), &package).await;
        let (operation, staged) = stage(&db, &root, &package).await;
        let imported = restore(
            db.pool(),
            &root,
            &operation,
            staged,
            "Projekt Åäö",
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        assert_ne!(imported, folder);
        assert_eq!(
            notes::folders(db.pool())
                .await
                .unwrap()
                .iter()
                .find(|f| f.id == imported)
                .unwrap()
                .name,
            "Projekt Åäö (2)"
        );
        let imported_note = notes::list(db.pool(), None, Some(imported), 10)
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_ne!(imported_note.id, note);
        assert_eq!(imported_note.title, "Möte 日本語");
        assert_eq!(imported_note.content, "PERSONAL-PRIVATE");
        assert_eq!(
            imported_note.created_at.as_deref(),
            Some("2026-01-02 03:04:05")
        );
        assert_eq!(
            speakers::mappings(db.pool(), imported_note.id)
                .await
                .unwrap()
                .get("speaker_0")
                .unwrap(),
            "Åsa"
        );
        let audio = recordings::get(db.pool(), imported_note.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            fs::read(root.join(&audio.storage_key)).unwrap(),
            fs::read(root.join("original.wav")).unwrap()
        );
        let summary = crate::summary::state(db.pool(), imported_note.id)
            .await
            .unwrap();
        assert!(summary.edited);
        assert!(summary.outdated);
        assert_eq!(summary.references.len(), 1);
        assert!(notes::search(db.pool(), "Göteborg", 10)
            .await
            .unwrap()
            .iter()
            .any(|n| n.id == imported_note.id));
        let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM note_summary_jobs")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(jobs, 0);
        recover(db.pool(), &root).await.unwrap();
        assert!(root.join(&audio.storage_key).exists());
        let (again, staged) = stage(&db, &root, &package).await;
        let duplicate = restore(
            db.pool(),
            &root,
            &again,
            staged,
            "Projekt Åäö",
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        assert_ne!(duplicate, imported);
        assert!(root.join("original.wav").exists());
    }
    #[tokio::test]
    async fn a_note_that_says_where_it_was_transcribed_is_shared_without_saying_so() {
        // KNEG-368. Capture reads the note through `notes::COLUMNS`, so a
        // column added to `Note` is read here too rather than failing the
        // decode; the package format is unchanged, so the shared copy is a
        // note with no record of where it was transcribed.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        sqlx::query("UPDATE notes SET transcribed_by=? WHERE id=?")
            .bind(r#"{"provider":"openai","name":"OpenAI","onThisComputer":false}"#)
            .bind(note)
            .execute(db.pool())
            .await
            .unwrap();
        let package = temp.path().join("folder.knegis");
        export(&db, &root, folder, note, everything(), &package).await;
        let receiver = kw_storage::Db::open_in_memory().await.unwrap();
        let target = temp.path().join("target");
        let (operation, staged) = stage(&receiver, &target, &package).await;
        let json = serde_json::to_string(&staged.notes).unwrap();
        assert!(json.contains("Göteborg"), "the transcript is shared");
        assert!(!json.contains("OpenAI"), "{json}");
        let imported = restore(
            receiver.pool(),
            &target,
            &operation,
            staged,
            "Imported",
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        let notes = notes::list(receiver.pool(), None, Some(imported), 10)
            .await
            .unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].transcribed_by, None);
    }
    #[tokio::test]
    async fn unicode_whitespace_is_excluded_before_the_export_dialog() {
        let temp = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let folder = notes::create_folder(db.pool(), "Synthetic").await.unwrap();
        let blank = "\u{000b}\u{000c}\u{00a0}\u{2002}\u{2028}\u{3000}";
        sqlx::query(
            "INSERT INTO notes(folder_id,content,enhanced_content,transcript) VALUES(?,?,?,?)",
        )
        .bind(folder)
        .bind(blank)
        .bind(blank)
        .bind(blank)
        .execute(db.pool())
        .await
        .unwrap();
        let preview = preview(db.pool(), temp.path(), folder).await.unwrap();
        let note = preview.notes.first().unwrap();
        assert_eq!(
            (
                note.personal_bytes,
                note.summary_bytes,
                note.transcript_bytes
            ),
            (0, 0, 0)
        );
    }

    #[tokio::test]
    async fn a_new_snapshot_defaults_to_summary_text_and_rejects_empty_notes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (source, folder, meeting) = fixture(&root).await;
        let personal = notes::create(
            source.pool(),
            &crate::NewNote {
                title: "Not shared".into(),
                content: "ONLY-ME".into(),
                folder_id: Some(folder),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let first = preview(source.pool(), &root, folder).await.unwrap();
        let options = first.options;
        assert!(options.summaries);
        assert!(!options.recordings && !options.personal_notes && !options.transcripts);
        assert!(capture(source.pool(), &root, folder, &[personal], options)
            .await
            .is_err());
        assert!(
            capture(source.pool(), &root, folder, &[meeting, personal], options)
                .await
                .is_err()
        );
        let snapshot = capture(source.pool(), &root, folder, &[meeting], options)
            .await
            .unwrap();
        let text = serde_json::to_string(&snapshot.notes[0].note).unwrap();
        assert!(text.contains("SUMMARY"));
        for forbidden in [
            "PERSONAL-PRIVATE",
            "ONLY-ME",
            "Göteborg",
            "original.wav",
            "source_transcript",
            "summary-source",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}");
        }
        assert!(snapshot.notes[0].audio_source.is_none());
        let other = notes::create_folder(source.pool(), "Other").await.unwrap();
        let second = preview(source.pool(), &root, other).await.unwrap();
        assert!(
            !second.options.personal_notes
                && !second.options.recordings
                && !second.options.transcripts
        );
        assert!(second.notes.is_empty());
    }

    #[tokio::test]
    async fn all_content_combinations_exclude_private_data_and_restore_without_jobs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (source, folder, note) = fixture(&root).await;
        for mask in 0..16 {
            let options = ShareOptions {
                personal_notes: mask & 1 != 0,
                summaries: mask & 2 != 0,
                transcripts: mask & 4 != 0,
                recordings: mask & 8 != 0,
            };
            if mask == 0 {
                assert!(capture(source.pool(), &root, folder, &[note], options)
                    .await
                    .is_err());
                continue;
            }
            let package = temp.path().join(format!("{mask}.knegis"));
            export(&source, &root, folder, note, options, &package).await;
            // Inspect the ZIP independently of the importer. The importer
            // could filter content that should never have left the sender.
            let mut archive = zip::ZipArchive::new(File::open(&package).unwrap()).unwrap();
            let mut text = String::new();
            let mut wavs = 0;
            for index in 0..archive.len() {
                let mut entry = archive.by_index(index).unwrap();
                if entry.name().unwrap().ends_with(".wav") {
                    wavs += 1;
                    let mut actual = Vec::new();
                    entry.read_to_end(&mut actual).unwrap();
                    assert_eq!(actual, fs::read(root.join("original.wav")).unwrap());
                } else {
                    assert!(entry.name().unwrap().ends_with(".json"));
                    entry.read_to_string(&mut text).unwrap();
                }
            }
            assert_eq!(wavs, u32::from(options.recordings));
            assert_eq!(text.contains("PERSONAL-PRIVATE"), options.personal_notes);
            assert_eq!(text.contains("SUMMARY"), options.summaries);
            assert_eq!(text.contains("Göteborg"), options.transcripts);
            assert_eq!(
                text.contains("source_transcript"),
                options.summaries && options.transcripts
            );
            let receiver = kw_storage::Db::open_in_memory().await.unwrap();
            let target = temp.path().join(format!("target-{mask}"));
            let (operation, staged) = stage(&receiver, &target, &package).await;
            let json = serde_json::to_string(&staged.notes).unwrap();
            assert_eq!(json.contains("PERSONAL-PRIVATE"), options.personal_notes);
            assert_eq!(json.contains("SUMMARY"), options.summaries);
            assert_eq!(json.contains("Göteborg"), options.transcripts);
            assert_eq!(staged.notes[0].recording.is_some(), options.recordings);
            if !options.transcripts {
                assert!(!json.contains("summary-source"));
                assert!(!json.contains("source_transcript"));
            }
            let imported = restore(
                receiver.pool(),
                &target,
                &operation,
                staged,
                "Imported",
                &AtomicBool::new(false),
            )
            .await
            .unwrap();
            assert_eq!(
                notes::list(receiver.pool(), None, Some(imported), 10)
                    .await
                    .unwrap()
                    .len(),
                1
            );
        }
    }
    #[tokio::test]
    async fn rollback_and_startup_recovery_remove_only_uncommitted_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let package = temp.path().join("folder.knegis");
        export(&db, &root, folder, note, everything(), &package).await;
        let (operation, staged) = stage(&db, &root, &package).await;
        sqlx::query("CREATE TRIGGER fail_import BEFORE INSERT ON notes BEGIN SELECT RAISE(ABORT,'forced failure'); END").execute(db.pool()).await.unwrap();
        assert!(restore(
            db.pool(),
            &root,
            &operation,
            staged,
            "Imported",
            &AtomicBool::new(false)
        )
        .await
        .is_err());
        assert!(root.join(format!("shared-{operation}-0.wav")).exists());
        recover(db.pool(), &root).await.unwrap();
        assert!(!root.join(format!("shared-{operation}-0.wav")).exists());
        assert!(root.join("original.wav").exists());
        assert_eq!(notes::folders(db.pool()).await.unwrap().len(), 1);
        let stage: String =
            sqlx::query_scalar("SELECT stage FROM folder_share_operations WHERE id=?")
                .bind(operation)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(stage, "interrupted");
    }
    /// KNEG-714: either of these kept the application from starting.
    #[tokio::test]
    async fn an_unfinished_import_never_stops_startup_and_is_cleaned_when_it_can_be() {
        let temp = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let id = Uuid::new_v4().to_string();
        let stage = || async {
            sqlx::query_as::<_, (String, String)>(
                "SELECT stage,staging_path FROM folder_share_operations WHERE id=?",
            )
            .bind(&id)
            .fetch_one(db.pool())
            .await
            .unwrap()
        };
        let before = temp.path().join("before").join("meetings");
        let staging = before.join(".sharing").join(&id);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join("a.wav"), b"synthetic").unwrap();
        journal(db.pool(), &id, "import", &staging).await.unwrap();

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(staging.join("a.wav"))
                .unwrap();
            recover(db.pool(), &before).await.unwrap();
            let (now, path) = stage().await;
            assert_eq!(now, "interrupted");
            assert!(!path.is_empty(), "kept, so the next start tries again");
            drop(held);
        }
        // The data folder was moved, as a new account or computer does.
        fs::rename(temp.path().join("before"), temp.path().join("after")).unwrap();
        let after = temp.path().join("after").join("meetings");
        recover(db.pool(), &after).await.unwrap();
        assert!(!after.join(".sharing").join(&id).exists());
        assert_eq!(stage().await, ("interrupted".into(), String::new()));
    }

    #[tokio::test]
    async fn recovery_distinguishes_published_exports_from_incomplete_publication() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let destination = temp.path().join("published.knegis");
        export(&db, &root, folder, note, everything(), &destination).await;
        let digest = package_digest(&destination, &AtomicBool::new(false)).unwrap();
        for published in [true, false] {
            let operation = Uuid::new_v4().to_string();
            let staging = temp
                .path()
                .join(format!(".knegis-share-{operation}-staging"));
            fs::write(&staging, b"unfinished temporary file").unwrap();
            journal(db.pool(), &operation, "export", &staging)
                .await
                .unwrap();
            let expected = if published {
                digest.as_str()
            } else {
                "incorrect-digest"
            };
            publishing(db.pool(), &operation, &destination, expected)
                .await
                .unwrap();
            recover(db.pool(), &root).await.unwrap();
            assert!(!staging.exists());
            assert!(destination.exists());
            let receipt = last_receipt(db.pool()).await.unwrap().unwrap();
            assert_eq!(receipt.id, operation);
            assert_eq!(
                receipt.stage,
                if published {
                    "succeeded"
                } else {
                    "interrupted"
                }
            );
            assert_eq!(
                package_digest(&destination, &AtomicBool::new(false)).unwrap(),
                digest
            );
        }
    }
    #[tokio::test]
    async fn selection_missing_recording_and_cancel_are_explicit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        let other = notes::create_folder(db.pool(), "Other").await.unwrap();
        notes::create(
            db.pool(),
            &crate::NewNote {
                title: "Deselected private note".into(),
                content: "DESELECTED-PRIVATE".into(),
                folder_id: Some(folder),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            preview(db.pool(), &root, folder).await.unwrap().notes.len(),
            2
        );
        let selected = capture(db.pool(), &root, folder, &[note], everything())
            .await
            .unwrap();
        assert_eq!(selected.notes.len(), 1);
        assert!(!serde_json::to_string(&selected.notes[0].note)
            .unwrap()
            .contains("DESELECTED-PRIVATE"));
        assert!(capture(db.pool(), &root, other, &[note], everything())
            .await
            .is_err());
        assert!(
            capture(db.pool(), &root, folder, &[note, note], everything())
                .await
                .is_err()
        );
        fs::remove_file(root.join("original.wav")).unwrap();
        assert!(preview(db.pool(), &root, folder).await.unwrap().notes[0].recording_missing);
        let snapshot = capture(db.pool(), &root, folder, &[note], everything())
            .await
            .unwrap();
        assert!(write_package(
            &mut File::create(temp.path().join("missing")).unwrap(),
            snapshot,
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err());
        let options = ShareOptions {
            recordings: false,
            ..Default::default()
        };
        let package = temp.path().join("no-audio");
        export(&db, &root, folder, note, options, &package).await;
        assert!(stage_package(
            &package,
            &temp.path().join("cancelled"),
            &AtomicBool::new(true),
            |_| {}
        )
        .is_err());
    }
    fn rewrite(package: &Path, mutate: impl FnOnce(&mut Manifest, &mut Vec<(String, Vec<u8>)>)) {
        let mut zip = zip::ZipArchive::new(File::open(package).unwrap()).unwrap();
        let mut entries = Vec::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            entries.push((entry.name().unwrap().into_owned(), bytes));
        }
        let manifest_index = entries
            .iter()
            .position(|(n, _)| n == "manifest.json")
            .unwrap();
        let mut manifest: Manifest = serde_json::from_slice(&entries[manifest_index].1).unwrap();
        drop(zip);
        mutate(&mut manifest, &mut entries);
        entries[manifest_index].1 = serde_json::to_vec(&manifest).unwrap();
        let mut writer = zip::ZipWriter::new(File::create(package).unwrap());
        for (name, bytes) in entries {
            writer
                .start_file(
                    name,
                    zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Stored),
                )
                .unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();
    }
    #[tokio::test]
    async fn corrupt_and_hostile_archives_cannot_escape_staging_or_import() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("audio");
        let (db, folder, note) = fixture(&root).await;
        for case in 0..9 {
            let package = temp.path().join(format!("bad-{case}"));
            export(&db, &root, folder, note, everything(), &package).await;
            rewrite(&package, |manifest, entries| match case {
                0 => manifest.format_version = 999,
                1 => manifest.entries[0].sha256 = "0".repeat(64),
                2 => {
                    entries.push(("../outside".into(), b"bad".to_vec()));
                }
                3 => manifest.notes.push(manifest.notes[0].clone()),
                4 => manifest.entries[0].bytes = MAX_NOTE + 1,
                5 => {
                    manifest.entries[0].path = "../outside".into();
                }
                _ => {
                    let suffix = if case == 6 { ".wav" } else { ".json" };
                    let (name, bytes) = entries
                        .iter_mut()
                        .find(|(name, _)| name.ends_with(suffix))
                        .unwrap();
                    *bytes = match case {
                        6 => b"not WAV audio".to_vec(),
                        7 => b"not JSON".to_vec(),
                        _ => vec![b' '; (MAX_NOTE + 1) as usize],
                    };
                    let inventory = manifest
                        .entries
                        .iter_mut()
                        .find(|item| &item.path == name)
                        .unwrap();
                    inventory.bytes = bytes.len() as u64;
                    inventory.sha256 = format!("{:x}", Sha256::digest(bytes));
                }
            });
            assert!(stage_package(
                &package,
                &temp.path().join(format!("stage-{case}")),
                &AtomicBool::new(false),
                |_| {}
            )
            .and_then(|mut staged| stage_recordings(
                &mut staged,
                &AtomicBool::new(false),
                |_| Ok(u64::MAX),
                |_| {}
            ))
            .is_err());
        }
        assert!(!temp.path().join("outside").exists());
        assert_eq!(notes::folders(db.pool()).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn cancelling_a_share_and_losing_the_database_are_different_errors() {
        assert!(matches!(
            cancelled(&AtomicBool::new(true)),
            Err(ShareError::Cancelled)
        ));
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        db.pool().close().await;
        let error = last_receipt(db.pool()).await.unwrap_err();
        assert!(matches!(error, ShareError::Database(_)), "{error:?}");
        assert_eq!(
            String::from(error),
            "Could not access note storage. Please retry."
        );
    }
}
