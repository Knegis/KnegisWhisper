//! Explicitly enrolled local voices. Automatic matches never update enrollment.
use kw_storage::StorageError;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

pub const KNOWN_VOICES_ENABLED_KEY: &str = "meetings.knownVoices";
pub const FORMAT: &str = "f32-le-normalized-256-v1";
pub const DIM: usize = 256;
pub const MODEL_ID: &str = "sherpa-1.13.4/wespeaker-resnet34-lm-ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b/guarded-turn-centroid-v3";

/// Why a voice can't be remembered from a speaker whose lines a person moved
/// (KNEG-578): the sample is cut at the analysis's turns, not the corrected ones.
pub const LINES_MOVED: &str = "Lines were moved from or to this speaker, so their voice can't be told apart in this recording. Remember it from another meeting.";

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Policy {
    pub threshold: f32,
    pub margin: f32,
    pub min_seconds: f64,
    /// Only the isolated development policy opts in. Never enabled by JSON.
    #[serde(skip)]
    pub recover_fragments: bool,
}
// Replace only with a frozen policy backed by the held-out evaluation report.
pub const RELEASE_POLICY: Option<Policy> = None;

/// Opt in at compile time only. Release builds have no preview policy.
#[cfg(all(windows, debug_assertions))]
pub fn preview_build() -> bool {
    option_env!("KW_KNOWN_VOICES_PREVIEW") == Some("1")
}

#[cfg(all(windows, debug_assertions))]
fn preview_policy(preview: bool, pinned: bool) -> Option<Policy> {
    (preview && pinned).then_some(Policy {
        threshold: 0.525_430_74,
        margin: 0.03,
        min_seconds: 3.0,
        recover_fragments: true,
    })
}

pub fn active_policy() -> Option<Policy> {
    #[cfg(all(windows, debug_assertions))]
    if let Some(policy) = preview_policy(
        preview_build(),
        kw_storage::paths::development_profile_pinned(),
    ) {
        return Some(policy);
    }
    RELEASE_POLICY
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub speaker_id: String,
    pub embedding: Vec<f32>,
    /// Transient normalized chunks. Only the centroid can be enrolled.
    pub chunks: Vec<Vec<f32>>,
    pub seconds: f64,
}

/// Timing/provenance only, never a voice embedding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VoiceTurn {
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub speaker: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Source {
    pub storage_key: String,
    pub sha256: String,
    pub pipeline: String,
    pub turns: Vec<VoiceTurn>,
    pub duration: f64,
}
#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub samples: Vec<Sample>,
    pub source: Option<Source>,
    pub generation: i64,
    pub warning: Option<String>,
}
pub async fn generation(pool: &SqlitePool) -> Result<i64, StorageError> {
    Ok(
        sqlx::query_scalar("SELECT generation FROM known_voice_state WHERE singleton=1")
            .fetch_one(pool)
            .await?,
    )
}
pub async fn source(pool: &SqlitePool, note_id: i64) -> Result<Source, StorageError> {
    let raw: Option<String> = sqlx::query_scalar("SELECT s.source_json FROM note_voice_sources s JOIN notes n ON n.id=s.note_id WHERE s.note_id=? AND n.trashed_at IS NULL").bind(note_id).fetch_optional(pool).await?;
    serde_json::from_str(&raw.ok_or_else(|| invalid("This note has no trustworthy voice turn metadata. Record a new meeting to remember this voice."))?).map_err(|_| invalid("Invalid voice turn metadata"))
}

#[derive(Debug, Clone, Serialize, ts_rs::TS, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct KnownVoice {
    pub id: i64,
    pub display_name: String,
    pub compatible: bool,
}

fn invalid(message: &str) -> StorageError {
    StorageError::Import(message.into())
}
pub fn normalize(values: &[f32]) -> Option<Vec<f32>> {
    if values.len() != DIM || values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let norm = values
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        return None;
    }
    Some(
        values
            .iter()
            .map(|v| (f64::from(*v) / norm) as f32)
            .collect(),
    )
}
fn encode(values: &[f32]) -> Option<Vec<u8>> {
    Some(
        normalize(values)?
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect(),
    )
}
fn decode(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() != DIM * 4 {
        return None;
    }
    let (words, _) = bytes.as_chunks::<4>();
    normalize(
        &words
            .iter()
            .copied()
            .map(f32::from_le_bytes)
            .collect::<Vec<_>>(),
    )
}
pub fn choose(sample: &[f32], profiles: &[(i64, Vec<f32>)], policy: Policy) -> Option<i64> {
    let normalized: Vec<_> = profiles
        .iter()
        .filter_map(|(id, v)| Some((*id, normalize(v)?)))
        .collect();
    choose_normalized(sample, &normalized, policy)
}

// decode() normalizes each enrolled profile once per save. Keep the two
// best scores in one pass so chunk checks never sort or copy the profiles.
fn choose_normalized(sample: &[f32], profiles: &[(i64, Vec<f32>)], policy: Policy) -> Option<i64> {
    scored_choice(sample, profiles, policy).map(|(id, _)| id)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x * y)
        .sum::<f32>()
        .clamp(-1.0, 1.0)
}

fn scored_choice(
    sample: &[f32],
    profiles: &[(i64, Vec<f32>)],
    policy: Policy,
) -> Option<(i64, f32)> {
    if !policy.threshold.is_finite()
        || !(0.0..=1.0).contains(&policy.threshold)
        || !policy.margin.is_finite()
        || !(0.0..=2.0).contains(&policy.margin)
        || policy.margin <= 0.0
    {
        return None;
    }
    let sample = normalize(sample)?;
    let (mut best, mut second) = (-1.0, -1.0);
    let mut winner = None;
    for (id, v) in profiles {
        let score = cosine(&sample, v);
        if score > best {
            second = best;
            best = score;
            winner = Some(*id);
        } else if score > second {
            second = score;
        }
    }
    winner
        .filter(|_| best >= policy.threshold && best - second >= policy.margin)
        .map(|id| (id, best))
}

/// A confident conflicting chunk vetoes the whole speaker group. Averages
/// alone cannot identify a voice if none of its chunks support that name.
fn choose_consistent(sample: &Sample, profiles: &[(i64, Vec<f32>)], policy: Policy) -> Option<i64> {
    let candidate = choose_normalized(&sample.embedding, profiles, policy)?;
    let mut supported = false;
    for chunk in &sample.chunks {
        if let Some(id) = choose_normalized(chunk, profiles, policy) {
            if id != candidate {
                return None;
            }
            supported = true;
        }
    }
    supported.then_some(candidate)
}

// Build two independent sets of references from direct matches only. Each
// identity gets one vote in each set, regardless of how often it spoke.
type References = Vec<(i64, Vec<f32>)>;
fn meeting_references(
    direct: &[(&Sample, Option<i64>)],
    profiles: &[(i64, Vec<f32>)],
    policy: Policy,
) -> [References; 2] {
    let strong = Policy {
        threshold: policy.threshold.max(0.65),
        margin: policy.margin.max(0.08),
        ..policy
    };
    let mut groups = std::collections::BTreeMap::<i64, Vec<&Sample>>::new();
    for &(sample, id) in direct {
        let Some(id) = id else { continue };
        if sample.seconds >= 6.0 && choose_consistent(sample, profiles, strong) == Some(id) {
            groups.entry(id).or_default().push(sample);
        }
    }
    let mut panels = [Vec::new(), Vec::new()];
    for (id, mut group) in groups {
        group.sort_by(|a, b| {
            b.seconds
                .total_cmp(&a.seconds)
                .then(a.speaker_id.cmp(&b.speaker_id))
        });
        let [first, rest @ ..] = group.as_slice() else {
            continue;
        };
        let Some(second) = rest.iter().find(|s| s.speaker_id != first.speaker_id) else {
            continue;
        };
        let (Some(a), Some(b)) = (normalize(&first.embedding), normalize(&second.embedding)) else {
            continue;
        };
        if cosine(&a, &b) >= 0.65 {
            panels[0].push((id, a));
            panels[1].push((id, b));
        }
    }
    panels
}

fn recover_short(
    sample: &Sample,
    profiles: &[(i64, Vec<f32>)],
    panels: &[References; 2],
    unknown: &[(&str, Vec<f32>)],
    policy: Policy,
) -> Option<i64> {
    if sample.seconds > 6.0 || panels[0].is_empty() {
        return None;
    }
    // Keep the enrolled runner-up margin even for a near miss. A local
    // reference must never switch the best enrolled identity.
    let near = Policy {
        threshold: (policy.threshold - 0.05).max(0.47),
        ..policy
    };
    let id = choose_normalized(&sample.embedding, profiles, near)?;
    let local = Policy {
        threshold: policy.threshold.max(0.55),
        ..policy
    };
    let [Some((first, a)), Some((second, b))] = panels
        .each_ref()
        .map(|p| scored_choice(&sample.embedding, p, local))
    else {
        return None;
    };
    if first != id || second != id {
        return None;
    }
    // An unidentified speaker can veto a name, never supply one. Freeze
    // these competitors before recovery so iteration order cannot matter.
    let competes = |v: &[f32], score: f32| {
        unknown.iter().any(|(speaker, other)| {
            *speaker != sample.speaker_id && score - cosine(v, other) < policy.margin
        })
    };
    if competes(&normalize(&sample.embedding)?, a.min(b)) {
        return None;
    }
    // With only one chunk the centroid repeats that same evidence.
    if sample.chunks.len() == 1 && a.max(b) < 0.65 {
        return None;
    }
    let mut supported = false;
    for chunk in &sample.chunks {
        if choose_normalized(chunk, profiles, policy).is_some_and(|vote| vote != id) {
            return None;
        }
        let votes = panels.each_ref().map(|p| scored_choice(chunk, p, local));
        if votes.iter().flatten().any(|(vote, _)| *vote != id) {
            return None;
        }
        let weaker = votes
            .into_iter()
            .map(|vote| vote.map_or(local.threshold, |(_, score)| score))
            .fold(1.0_f32, f32::min);
        if competes(&normalize(chunk)?, weaker) {
            return None;
        }
        supported |= votes.iter().all(Option::is_some);
    }
    supported.then_some(id)
}

fn match_meeting<'a>(
    samples: impl Iterator<Item = &'a Sample>,
    profiles: &[(i64, Vec<f32>)],
    policy: Policy,
) -> Vec<(&'a Sample, Option<i64>)> {
    let mut matches: Vec<_> = samples
        .filter(|s| s.seconds.is_finite() && s.seconds >= policy.min_seconds)
        .map(|s| (s, choose_consistent(s, profiles, policy)))
        .collect();
    if policy.recover_fragments
        && cfg!(any(test, all(windows, debug_assertions)))
        && matches
            .iter()
            .any(|(s, id)| id.is_none() && s.seconds <= 6.0)
    {
        let panels = meeting_references(&matches, profiles, policy);
        if panels[0].is_empty() {
            return matches;
        }
        let unknown: Vec<_> = matches
            .iter()
            .filter(|(_, id)| id.is_none())
            .filter_map(|(s, _)| Some((s.speaker_id.as_str(), normalize(&s.embedding)?)))
            .collect();
        for (sample, id) in &mut matches {
            if id.is_none() {
                *id = recover_short(sample, profiles, &panels, &unknown, policy);
            }
        }
    }
    matches
}

pub async fn enabled(pool: &SqlitePool) -> bool {
    kw_storage::settings::get_or(pool, KNOWN_VOICES_ENABLED_KEY, false)
        .await
        .unwrap_or(false)
}
pub async fn list(pool: &SqlitePool) -> Result<Vec<KnownVoice>, StorageError> {
    Ok(sqlx::query_as("SELECT id, display_name, COALESCE(model_id = ? AND embedding_format = ?, 0) AS compatible FROM speaker_profiles ORDER BY display_name, id")
        .bind(MODEL_ID).bind(FORMAT).fetch_all(pool).await?)
}

/// Called inside the note-save transaction, after the note exists. Match against
/// current profiles so a concurrent deletion cannot restore a forgotten voice.
pub async fn persist(
    conn: &mut SqliteConnection,
    note_id: i64,
    analysis: &Analysis,
    policy: Policy,
) -> Result<(), StorageError> {
    let opted: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(KNOWN_VOICES_ENABLED_KEY)
        .fetch_optional(&mut *conn)
        .await?;
    let generation: i64 =
        sqlx::query_scalar("SELECT generation FROM known_voice_state WHERE singleton=1")
            .fetch_one(&mut *conn)
            .await?;
    if opted.as_deref() != Some("true") || generation != analysis.generation {
        return Ok(());
    }
    if let Some(source) = &analysis.source {
        sqlx::query("INSERT INTO note_voice_sources(note_id,source_json) VALUES(?,?) ON CONFLICT(note_id) DO NOTHING")
            .bind(note_id).bind(serde_json::to_string(source).map_err(|_| invalid("Invalid voice source"))?).execute(&mut *conn).await?;
    }
    if !policy.min_seconds.is_finite() || policy.min_seconds <= 0.0 {
        return Err(invalid("Invalid voice policy"));
    }
    let rows = sqlx::query("SELECT id, display_name, embedding FROM speaker_profiles WHERE model_id=? AND embedding_format=?")
        .bind(MODEL_ID).bind(FORMAT).fetch_all(&mut *conn).await?;
    let profiles: Vec<_> = rows
        .iter()
        .filter_map(|r| decode(r.get("embedding")).map(|v| (r.get::<i64, _>("id"), v)))
        .collect();
    if profiles.is_empty() {
        return Ok(());
    }
    let mut excluded: std::collections::HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT speaker_id FROM speaker_manual_overrides WHERE note_id=? UNION SELECT speaker_id FROM speaker_mappings WHERE note_id=?"
    ).bind(note_id).bind(note_id).fetch_all(&mut *conn).await?.into_iter().collect();
    excluded.extend(crate::speaker_moves::corrected_speakers(conn, note_id).await?);
    let samples = analysis
        .samples
        .iter()
        .filter(|s| !excluded.contains(&s.speaker_id));
    for (sample, id) in match_meeting(samples, &profiles, policy) {
        if let Some(id) = id {
            let name: String = rows
                .iter()
                .find(|r| r.get::<i64, _>("id") == id)
                .ok_or_else(|| invalid("Missing voice"))?
                .get("display_name");
            sqlx::query("INSERT INTO speaker_mappings(note_id,speaker_id,profile_id,display_name,origin) SELECT ?,?,?,?,'automatic' WHERE NOT EXISTS(SELECT 1 FROM speaker_manual_overrides WHERE note_id=? AND speaker_id=?) ON CONFLICT(note_id,speaker_id) DO NOTHING")
                .bind(note_id).bind(&sample.speaker_id).bind(id).bind(name).bind(note_id).bind(&sample.speaker_id).execute(&mut *conn).await?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn enroll(
    pool: &SqlitePool,
    note_id: i64,
    speaker: &str,
    name: &str,
    replace_id: Option<i64>,
    policy: Policy,
    sample: &Sample,
    source: &Source,
    expected_generation: i64,
) -> Result<i64, StorageError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(invalid("Name this speaker before remembering their voice"));
    }
    let mut tx = pool.begin().await?;
    // Serialize enrollment with settings/profile writes before taking a snapshot.
    sqlx::query("UPDATE known_voice_state SET generation=generation WHERE singleton=1")
        .execute(&mut *tx)
        .await?;
    let opted: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key=?")
        .bind(KNOWN_VOICES_ENABLED_KEY)
        .fetch_optional(&mut *tx)
        .await?;
    if opted.as_deref() != Some("true") {
        return Err(invalid("Enable Known voices first"));
    }
    let current: i64 =
        sqlx::query_scalar("SELECT generation FROM known_voice_state WHERE singleton=1")
            .fetch_one(&mut *tx)
            .await?;
    if current != expected_generation {
        return Err(invalid(
            "Voice settings changed during extraction. Please try again.",
        ));
    }
    let raw: Option<String> = sqlx::query_scalar("SELECT s.source_json FROM note_voice_sources s JOIN notes n ON n.id=s.note_id JOIN note_recordings r ON r.note_id=n.id WHERE n.id=? AND n.trashed_at IS NULL AND r.storage_key=?")
        .bind(note_id).bind(&source.storage_key).fetch_optional(&mut *tx).await?;
    if raw
        .as_deref()
        .and_then(|r| serde_json::from_str::<Source>(r).ok())
        .as_ref()
        != Some(source)
        || sample.speaker_id != speaker
    {
        return Err(invalid(
            "The recording or speaker metadata changed. Please reload this note.",
        ));
    }
    if crate::speaker_moves::touched(&mut tx, note_id, speaker).await? {
        return Err(invalid(LINES_MOVED));
    }
    let bytes = encode(&sample.embedding).ok_or_else(|| invalid("Invalid voice sample"))?;
    let seconds = sample.seconds;
    if !policy.min_seconds.is_finite()
        || policy.min_seconds <= 0.0
        || !seconds.is_finite()
        || seconds < policy.min_seconds
    {
        return Err(invalid("Not enough usable speech to remember this voice"));
    }
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT profile_id FROM known_voice_enrollments WHERE note_id=? AND speaker_id=?",
    )
    .bind(note_id)
    .bind(speaker)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    if replace_id.is_none() {
        if let Some(id) = existing {
            let previous: String =
                sqlx::query_scalar("SELECT display_name FROM speaker_profiles WHERE id=?")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
            if previous != name {
                return Err(invalid("This sample already belongs to a remembered voice. Select that profile explicitly to replace it."));
            }
        }
    }
    let id = if let Some(id) = replace_id.or(existing) {
        let changed = sqlx::query("UPDATE speaker_profiles SET display_name=?,embedding=?,model_id=?,embedding_format=?,speech_seconds=?,sample_count=1,updated_at=CURRENT_TIMESTAMP WHERE id=?")
            .bind(&name).bind(&bytes).bind(MODEL_ID).bind(FORMAT).bind(seconds).bind(id).execute(&mut *tx).await?;
        if changed.rows_affected() != 1 {
            return Err(invalid("This voice was deleted. Reload the voice list."));
        }
        id
    } else {
        sqlx::query("INSERT INTO speaker_profiles(display_name,embedding,model_id,embedding_format,speech_seconds) VALUES(?,?,?,?,?)")
            .bind(&name).bind(&bytes).bind(MODEL_ID).bind(FORMAT).bind(seconds).execute(&mut *tx).await?.last_insert_rowid()
    };
    sqlx::query("INSERT INTO known_voice_enrollments(note_id,speaker_id,profile_id) VALUES(?,?,?) ON CONFLICT(note_id,speaker_id) DO UPDATE SET profile_id=excluded.profile_id")
        .bind(note_id).bind(speaker).bind(id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO speaker_mappings(note_id,speaker_id,profile_id,display_name,origin) VALUES(?,?,?,?,'manual') ON CONFLICT(note_id,speaker_id) DO UPDATE SET profile_id=excluded.profile_id,display_name=excluded.display_name,origin='manual'")
        .bind(note_id).bind(speaker).bind(id).bind(name).execute(&mut *tx).await?;
    sqlx::query("INSERT OR IGNORE INTO speaker_manual_overrides VALUES(?,?)")
        .bind(note_id)
        .bind(speaker)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}
pub async fn rename(pool: &SqlitePool, id: i64, name: &str) -> Result<(), StorageError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(invalid("A voice needs a name"));
    }
    sqlx::query(
        "UPDATE speaker_profiles SET display_name=?,updated_at=CURRENT_TIMESTAMP WHERE id=?",
    )
    .bind(name)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}
pub async fn delete(pool: &SqlitePool, id: i64) -> Result<(), StorageError> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM speaker_profiles WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    kw_storage::erase::finish(pool, None).await;
    Ok(())
}

#[cfg(test)]
#[path = "known_voices_tests.rs"]
mod tests;
