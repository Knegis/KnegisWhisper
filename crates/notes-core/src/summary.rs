//! Durable summary state. Generated prose never replaces the original note.
use crate::note_error::NoteError;
use crate::write_error::WriteError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, SqliteConnection, SqlitePool};
use ts_rs::TS;

pub const SETTINGS_KEY: &str = "reasoning.summaries";

#[derive(Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct SummarySettings {
    pub enabled: bool,
    pub provider: String,
    pub model: String,
    pub self_hosted_url: Option<String>,
    pub enterprise: bool,
    pub language: String,
    /// Total context budget, including instructions and output; never a secret.
    pub context_budget: u32,
}
impl Default for SummarySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            model: String::new(),
            self_hosted_url: None,
            enterprise: false,
            language: "match".into(),
            context_budget: 8192,
        }
    }
}
impl SummarySettings {
    pub fn validate(&self) -> Result<(), NoteError> {
        if self.model.trim().is_empty()
            || (self.provider.trim().is_empty() && self.self_hosted_url.is_none())
        {
            return Err("Choose a summary provider and model.".into());
        }
        if !matches!(self.language.as_str(), "match" | "sv" | "en") {
            return Err("Choose Match meeting, Swedish or English.".into());
        }
        if !(4096..=262_144).contains(&self.context_budget) {
            return Err("Context budget must be between 4096 and 262144.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize, TS, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryReference {
    pub id: String,
    pub row_index: usize,
}

/// A transcript section named by topic (KNEG-449): its title, and the row it
/// starts on, as the transcript was when the summary was made.
#[derive(Clone, Serialize, Deserialize, TS, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryTopic {
    pub title: String,
    pub row_index: usize,
}

impl std::fmt::Debug for SummaryTopic {
    /// Shape, never words: a title is drawn from the transcript.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SummaryTopic")
            .field("row_index", &self.row_index)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SummaryState {
    pub note_id: i64,
    pub content: Option<String>,
    pub revision: i64,
    pub edited: bool,
    pub outdated: bool,
    pub legacy: bool,
    pub status: Option<String>,
    pub completed: i64,
    pub total: i64,
    pub error: Option<String>,
    pub language: Option<String>,
    pub generated_at: Option<String>,
    /// The model that wrote the summary, as the settings named it when it
    /// succeeded: an id such as `qwen3.5-9b-q4_k_m`, not a display name.
    /// `None` until a generation succeeds. Not where the transcript went:
    /// `provider` alone can't say that (a typed URL wins over it), so the
    /// summary names only the model (KNEG-367).
    pub model: Option<String>,
    pub references: Vec<SummaryReference>,
    /// The topics the summary named, empty when it named none. Meant only for
    /// a summary that is neither edited nor out of date: a reader checks.
    pub topics: Vec<SummaryTopic>,
}

#[derive(Clone, FromRow)]
pub struct Job {
    pub note_id: i64,
    pub generation: i64,
    pub settings_json: String,
    pub source_transcript: String,
    pub source_participants: Option<String>,
    /// The note's speaker names when the job started, as
    /// [`speakers_sql`] writes them (KNEG-605).
    pub source_speakers: Option<String>,
    pub expected_revision: i64,
    pub chunks_json: String,
}

/// SQL for a note's speaker names as one JSON object, keyed by speaker label
/// in order, and `{}` for a note with none (KNEG-605). A summary names the
/// speakers, so their names are part of what it is made from, beside its
/// transcript and people: kept with a job and a finished summary, and
/// compared like them. `note` is the SQL for the note's id. Fixed fragments
/// only; nothing a caller sends reaches the SQL text.
pub(crate) fn speakers_sql(note: &str) -> String {
    format!(
        "(SELECT json_group_object(speaker_id,display_name ORDER BY speaker_id) FROM speaker_mappings WHERE note_id={note})"
    )
}

/// The speaker names `job` is made with, keyed by speaker label: the ones
/// the note had when it started, not the note's now (KNEG-605).
pub fn job_speakers(job: &Job) -> Result<std::collections::BTreeMap<String, String>, NoteError> {
    job.source_speakers
        .as_deref()
        .map_or_else(
            || Ok(std::collections::BTreeMap::new()),
            serde_json::from_str,
        )
        .map_err(NoteError::SpeakerNames)
}

pub fn source_hash(transcript: &str, participants: Option<&str>) -> String {
    let mut digest = Sha256::new();
    digest.update(transcript.as_bytes());
    digest.update([0]);
    digest.update(participants.unwrap_or_default().as_bytes());
    format!("{:x}", digest.finalize())
}

/// Compare the original note before removing private fields for sharing.
/// A pre-KNEG-605 summary has no speaker snapshot to compare.
pub(crate) fn source_changed(hash: &str, note: &crate::Note, names_changed: bool) -> bool {
    names_changed
        || hash
            != source_hash(
                note.transcript.as_deref().unwrap_or_default(),
                note.participants.as_deref(),
            )
}

/// Called only by native note creation, not the foreign database importer,
/// and by a note's speaker labels once they settle. A note that already has
/// a summary job keeps it: labels can settle more than once.
pub async fn enqueue_automatic(
    connection: &mut SqliteConnection,
    id: i64,
) -> Result<(), sqlx::Error> {
    enqueue_completed(connection, id, false).await
}

/// A completion raced by Trash may queue a snapshot, but claim() cannot
/// start work or send anything to a provider until the note is restored.
pub(crate) async fn enqueue_completed(
    connection: &mut SqliteConnection,
    id: i64,
    defer_in_trash: bool,
) -> Result<(), sqlx::Error> {
    let sql = format!("INSERT OR IGNORE INTO note_summary_jobs(note_id,status,automatic,settings_json,source_transcript,source_participants,source_speakers,expected_revision)
        SELECT n.id,'queued',1,s.value,n.transcript,n.participants,{},0 FROM notes n JOIN settings s ON s.key='reasoning.summaries'
        WHERE n.id=? AND (n.trashed_at IS NULL OR ?) AND n.note_type IN ('meeting','import') AND n.transcript IS NOT NULL AND length(trim(n.transcript))>2
        AND n.enhanced_content IS NULL AND CASE WHEN json_valid(s.value)
        THEN json_type(s.value,'$.enabled')='true' ELSE 0 END", speakers_sql("n.id"));
    sqlx::query(&sql)
        .bind(id)
        .bind(defer_in_trash)
        .execute(connection)
        .await?;
    Ok(())
}

/// A note's summary as one consistent pair of text and revision: every read
/// runs in one read transaction, so a write committed between them cannot mix
/// two versions (plan 1 T2).
pub async fn state(pool: &SqlitePool, id: i64) -> Result<SummaryState, NoteError> {
    let mut tx = pool.begin().await?;
    let state = state_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(state)
}

/// The same reads on the caller's connection, inside its transaction.
pub async fn state_in(
    connection: &mut SqliteConnection,
    id: i64,
) -> Result<SummaryState, NoteError> {
    let sql = format!("SELECT {} FROM notes WHERE id = ?", crate::notes::COLUMNS);
    let note = sqlx::query_as::<_, crate::notes::Note>(&sql)
        .bind(id)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or(NoteError::Missing)?;
    type Meta = (
        i64,
        bool,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        Option<String>,
    );
    let meta: Option<Meta> = sqlx::query_as("SELECT revision,edited,source_hash,references_json,language,generated_at,model,topics_json,source_speakers FROM note_summary_meta WHERE note_id=?").bind(id).fetch_optional(&mut *connection).await?;
    let legacy = note.enhanced_content.is_some() && meta.as_ref().is_none_or(|m| m.2.is_none());
    let (revision, edited, hash, refs, language, generated_at, model, topics, speakers) = meta
        .unwrap_or((
            0,
            legacy,
            None,
            "[]".into(),
            None,
            None,
            None,
            "[]".into(),
            None,
        ));
    let current_speakers: String = sqlx::query_scalar(&format!("SELECT {}", speakers_sql("?")))
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    let job: Option<(String, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT status,completed,total,error FROM note_summary_jobs WHERE note_id=?",
    )
    .bind(id)
    .fetch_optional(&mut *connection)
    .await?;
    let (status, completed, total, error) =
        job.map_or((None, 0, 0, None), |(s, c, t, e)| (Some(s), c, t, e));
    // The names are compared beside the hash rather than in it, so a summary
    // made before they were kept is judged by what it was made from, and
    // not by names it says nothing about (KNEG-605).
    let outdated = hash.is_some_and(|h| {
        source_changed(
            &h,
            &note,
            speakers.is_some_and(|made_with| made_with != current_speakers),
        )
    });
    Ok(SummaryState {
        note_id: id,
        content: note.enhanced_content,
        revision,
        edited,
        outdated,
        legacy,
        status,
        completed,
        total,
        error,
        language,
        generated_at,
        model: model.filter(|m| !m.trim().is_empty()),
        references: serde_json::from_str(&refs).unwrap_or_default(),
        topics: serde_json::from_str(&topics).unwrap_or_default(),
    })
}

/// A note's last summary job, read as a new one is queued over it: its saved
/// progress is kept for a retry made from the same source and settings.
#[derive(FromRow)]
struct PreviousJob {
    status: String,
    source_transcript: String,
    source_participants: Option<String>,
    source_speakers: Option<String>,
    settings_json: String,
    chunks_json: String,
}

pub async fn enqueue(
    pool: &SqlitePool,
    id: i64,
    settings: &SummarySettings,
    expected_revision: i64,
    replace_edited: bool,
    retry: bool,
) -> Result<(), NoteError> {
    settings.validate()?;
    let mut tx = pool.begin().await?;
    // Acquire the writer lock before reading revisions.
    sqlx::query("INSERT OR IGNORE INTO note_summary_meta(note_id,edited) SELECT id,enhanced_content IS NOT NULL FROM notes WHERE id=?").bind(id).execute(&mut *tx).await?;
    let (source,participants,speakers,revision,edited,trashed): (Option<String>,Option<String>,String,i64,bool,bool)=sqlx::query_as(&format!("SELECT n.transcript,n.participants,{},m.revision,m.edited,n.trashed_at IS NOT NULL FROM notes n JOIN note_summary_meta m ON n.id=m.note_id WHERE n.id=?", speakers_sql("n.id"))).bind(id).fetch_optional(&mut *tx).await?.ok_or(NoteError::Missing)?;
    // Nothing works on a note in Trash (KNEG-401). Dropping the transaction
    // takes back the meta row inserted above.
    if trashed {
        return Err(NoteError::Trashed(
            "This note is in Trash. Restore it to summarise it.",
        ));
    }
    if revision != expected_revision {
        return Err(NoteError::Conflict(
            "Summary changed. Reload before regenerating.",
        ));
    }
    if edited && !replace_edited {
        return Err("Confirm replacing the edited summary first.".into());
    }
    let source = source
        .filter(|s| !s.trim().is_empty() && s.trim() != "[]")
        .ok_or("This note has no transcript to summarise.")?;
    let config = serde_json::to_string(settings)?;
    let previous: Option<PreviousJob> = sqlx::query_as("SELECT status,source_transcript,source_participants,source_speakers,settings_json,chunks_json FROM note_summary_jobs WHERE note_id=?").bind(id).fetch_optional(&mut *tx).await?;
    if previous
        .as_ref()
        .is_some_and(|p| matches!(p.status.as_str(), "queued" | "processing"))
    {
        return Err(NoteError::Conflict(
            "A summary is already queued or processing.",
        ));
    }
    let chunks = previous
        .filter(|p| {
            retry
                && p.source_transcript == source
                && p.source_participants == participants
                && p.source_speakers.as_deref() == Some(speakers.as_str())
                && p.settings_json == config
        })
        .map_or_else(|| "{}".into(), |p| p.chunks_json);
    sqlx::query("INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,source_participants,source_speakers,expected_revision,chunks_json) VALUES (?,'queued',?,?,?,?,?,?) ON CONFLICT(note_id) DO UPDATE SET generation=generation+1,status='queued',automatic=0,settings_json=excluded.settings_json,source_transcript=excluded.source_transcript,source_participants=excluded.source_participants,source_speakers=excluded.source_speakers,expected_revision=excluded.expected_revision,chunks_json=excluded.chunks_json,error=NULL,completed=0,total=0,created_at=CURRENT_TIMESTAMP")
      .bind(id).bind(config).bind(source).bind(participants).bind(speakers).bind(revision).bind(chunks).execute(&mut *tx).await?;
    tx.commit().await.map_err(NoteError::Commit)
}

pub async fn edit(
    pool: &SqlitePool,
    id: i64,
    revision: i64,
    content: &str,
) -> Result<(), NoteError> {
    let mut tx = pool.begin().await?;
    apply_edit(&mut tx, id, revision, content).await?;
    tx.commit().await.map_err(NoteError::Commit)
}

fn summary_write_error(error: sqlx::Error) -> WriteError {
    NoteError::Database(error)
        .before_write("Could not write the summary. Your draft is still open.")
}

/// An edit, replying with exactly the text and revision it committed: the
/// reply is read inside the edit's own transaction, before commit, so a later
/// writer's change can never be reported as this edit's (plan 1 T2). The
/// summary pane judges whether a write was its own by this pair.
pub async fn edit_and_state(
    pool: &SqlitePool,
    id: i64,
    revision: i64,
    content: &str,
) -> Result<SummaryState, WriteError> {
    let mut tx = pool.begin().await.map_err(summary_write_error)?;
    apply_edit(&mut tx, id, revision, content).await?;
    let state = state_in(&mut tx, id).await.map_err(|error| {
        error.before_write("The summary could not be checked. Your edit remains in this window.")
    })?;
    tx.commit().await.map_err(|error| {
        NoteError::Commit(error)
            .after_write("Could not confirm the summary save. Retry to check the stored version.")
    })?;
    Ok(state)
}

async fn apply_edit(
    tx: &mut SqliteConnection,
    id: i64,
    revision: i64,
    content: &str,
) -> Result<(), WriteError> {
    sqlx::query("INSERT OR IGNORE INTO note_summary_meta(note_id) SELECT id FROM notes WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(summary_write_error)?;
    // Nothing edits a note in Trash (KNEG-401): a save already on its way when
    // it went is refused. Read under the writer lock the insert above took, and
    // dropping the transaction takes that insert back.
    let trashed: Option<bool> =
        sqlx::query_scalar("SELECT trashed_at IS NOT NULL FROM notes WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(summary_write_error)?;
    match trashed {
        None => return Err(WriteError::missing()),
        Some(true) => return Err(WriteError::trashed()),
        Some(false) => {}
    }
    let changed = sqlx::query(
        "UPDATE note_summary_meta SET revision=revision+1,edited=1 WHERE note_id=? AND revision=?",
    )
    .bind(id)
    .bind(revision)
    .execute(&mut *tx)
    .await
    .map_err(summary_write_error)?
    .rows_affected();
    if changed != 1 {
        return Err(WriteError::conflict(
            "Summary changed. Reload before saving.",
        ));
    }
    sqlx::query("UPDATE notes SET enhanced_content=?,updated_at=CURRENT_TIMESTAMP WHERE id=?")
        .bind(content)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(summary_write_error)?;
    Ok(())
}

pub async fn cancel(pool: &SqlitePool, id: i64) -> Result<(), NoteError> {
    let mut connection = pool.acquire().await?;
    cancel_on(&mut connection, id)
        .await
        .map_err(NoteError::from)
}
/// [`cancel`] on a connection, so moving a note to Trash cancels its summary
/// in the same transaction (KNEG-401).
pub(crate) async fn cancel_on(
    connection: &mut SqliteConnection,
    id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE note_summary_jobs SET status='cancelled',generation=generation+1,error=NULL WHERE note_id=? AND status IN ('queued','processing')").bind(id).execute(connection).await?;
    Ok(())
}
/// Save the privacy switch in the same transaction as the other routes.
/// A pre-existing job holds its own destination, including manual requests.
/// Only an exact match to the verified local configuration can stay queued.
pub async fn save_local_only(
    connection: &mut SqliteConnection,
    settings: &SummarySettings,
    on_device: bool,
) -> Result<(), kw_storage::StorageError> {
    kw_storage::settings::set_on(&mut *connection, "reasoning.summaries", settings).await?;
    let verified = on_device
        .then(|| serde_json::to_string(settings).ok())
        .flatten();
    sqlx::query("UPDATE note_summary_jobs SET status='cancelled',generation=generation+1,error=NULL
                 WHERE status IN ('queued','processing') AND (settings_json IS NOT ? OR (automatic=1 AND ?=0))")
        .bind(verified).bind(settings.enabled).execute(connection).await?;
    Ok(())
}

pub async fn save_settings(
    pool: &SqlitePool,
    settings: &SummarySettings,
) -> Result<(), kw_storage::StorageError> {
    let mut tx = pool.begin().await?;
    kw_storage::settings::set_on(&mut *tx, "reasoning.summaries", settings).await?;
    if !settings.enabled {
        sqlx::query("UPDATE note_summary_jobs SET status='cancelled',generation=generation+1 WHERE automatic=1 AND status IN ('queued','processing')").execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
/// Readable export: remove generated citation links and heading markers.
pub fn plain_text(markdown: &str) -> String {
    let mut text = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some((before, target)) = rest.split_once("](#summary-source-") {
        let Some((_, after)) = target.split_once(')') else {
            break;
        };
        text.push_str(before);
        text.push(']');
        rest = after;
    }
    text.push_str(rest);
    let mut output = String::with_capacity(text.len());
    for (index, line) in text.lines().enumerate() {
        if index != 0 {
            output.push('\n');
        }
        output.push_str(line.trim_start_matches('#').trim_start());
    }
    output
}
pub async fn recover(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE note_summary_jobs SET status='cancelled',generation=generation+1
        WHERE status IN ('queued','processing') AND (
            NOT EXISTS (SELECT 1 FROM notes n WHERE n.id=note_id AND (n.trashed_at IS NULL OR (automatic=1 AND note_summary_jobs.status='queued')))
            OR (automatic=1 AND NOT EXISTS (SELECT 1 FROM settings WHERE key='reasoning.summaries'
            AND CASE WHEN json_valid(value) THEN json_type(value,'$.enabled')='true' ELSE 0 END)))",
    )
    .execute(pool)
    .await?;
    sqlx::query("UPDATE note_summary_jobs SET status='interrupted',error='Summary generation was interrupted. Retry to continue.' WHERE status='processing'").execute(pool).await?;
    Ok(())
}
/// Start the oldest queued job.
///
/// It takes the note's people as they are now, not as they were when it was
/// queued (KNEG-362): people are added to a meeting's note just after it is
/// saved, which is when its automatic summary is queued, and a job still
/// waiting has nothing to lose by starting from them. Its saved progress is
/// kept only when they are the ones it was made with. `SET` expressions read
/// the row as it was, so the `CASE` compares the old copy, and `RETURNING`
/// gives the new one to `finish` and `source_hash`. The speakers' names are
/// taken the same way (KNEG-605): the automatic summary is queued when a
/// meeting's labels settle, usually before anyone names a speaker.
pub async fn claim(pool: &SqlitePool) -> Result<Option<Job>, sqlx::Error> {
    let speakers = speakers_sql("note_summary_jobs.note_id");
    let sql = format!(
        "UPDATE note_summary_jobs
         SET status='processing', error=NULL,
             source_participants=(SELECT participants FROM notes WHERE id=note_summary_jobs.note_id),
             source_speakers={speakers},
             chunks_json=CASE WHEN source_participants IS (SELECT participants FROM notes WHERE id=note_summary_jobs.note_id)
                 AND source_speakers IS {speakers} THEN chunks_json ELSE '{{}}' END
         WHERE note_id=(SELECT j.note_id FROM note_summary_jobs j JOIN notes n ON n.id=j.note_id
            WHERE j.status='queued' AND n.trashed_at IS NULL AND (j.automatic=0 OR EXISTS (
                SELECT 1 FROM settings WHERE key='reasoning.summaries' AND CASE WHEN json_valid(value)
                THEN json_type(value,'$.enabled')='true' ELSE 0 END))
            ORDER BY j.created_at,j.note_id LIMIT 1)
         RETURNING note_id,generation,settings_json,source_transcript,source_participants,source_speakers,expected_revision,chunks_json"
    );
    sqlx::query_as(&sql).fetch_optional(pool).await
}
pub async fn active(pool: &SqlitePool, job: &Job) -> Result<bool, sqlx::Error> {
    let sql = format!("SELECT EXISTS(SELECT 1 FROM note_summary_jobs j JOIN notes n ON n.id=j.note_id LEFT JOIN note_summary_meta m ON m.note_id=n.id WHERE j.note_id=? AND j.generation=? AND j.status='processing' AND n.trashed_at IS NULL AND n.transcript=j.source_transcript AND n.participants IS j.source_participants AND {} IS j.source_speakers AND COALESCE(m.revision,0)=j.expected_revision AND (j.automatic=0 OR EXISTS (SELECT 1 FROM settings WHERE key='reasoning.summaries' AND CASE WHEN json_valid(value) THEN json_type(value,'$.enabled')='true' ELSE 0 END)))", speakers_sql("n.id"));
    sqlx::query_scalar(&sql)
        .bind(job.note_id)
        .bind(job.generation)
        .fetch_one(pool)
        .await
}
pub async fn progress(
    pool: &SqlitePool,
    job: &Job,
    completed: i64,
    total: i64,
    chunks: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE note_summary_jobs SET completed=?,total=?,chunks_json=? WHERE note_id=? AND generation=? AND status='processing'").bind(completed).bind(total).bind(chunks).bind(job.note_id).bind(job.generation).execute(pool).await?;
    Ok(())
}
pub async fn fail(pool: &SqlitePool, job: &Job, error: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE note_summary_jobs SET status='failed',error=? WHERE note_id=? AND generation=? AND status='processing'").bind(error).bind(job.note_id).bind(job.generation).execute(pool).await?;
    Ok(())
}
pub async fn finish(
    pool: &SqlitePool,
    job: &Job,
    content: &str,
    refs: &[SummaryReference],
    topics: &[SummaryTopic],
    language: &str,
) -> Result<(), NoteError> {
    let settings: SummarySettings = serde_json::from_str(&job.settings_json)?;
    let mut tx = pool.begin().await?;
    let accept = format!("UPDATE note_summary_jobs SET status='succeeded',chunks_json='{{}}',completed=total WHERE note_id=? AND generation=? AND status='processing' AND EXISTS(SELECT 1 FROM notes n LEFT JOIN note_summary_meta m ON m.note_id=n.id WHERE n.id=note_summary_jobs.note_id AND n.transcript=note_summary_jobs.source_transcript AND n.participants IS note_summary_jobs.source_participants AND {} IS note_summary_jobs.source_speakers AND COALESCE(m.revision,0)=note_summary_jobs.expected_revision)", speakers_sql("n.id"));
    let changed = sqlx::query(&accept)
        .bind(job.note_id)
        .bind(job.generation)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed != 1 {
        return Err(NoteError::Conflict(
            "The source or summary changed; this result was not saved.",
        ));
    }
    let refs = serde_json::to_string(refs)?;
    let topics = serde_json::to_string(topics)?;
    // prompt_version 3: the prompt asks for topics (KNEG-449).
    sqlx::query("INSERT INTO note_summary_meta(note_id,revision,edited,source_hash,source_transcript,source_participants,source_speakers,references_json,topics_json,provider,model,language,prompt_version,generated_at) VALUES (?,?,0,?,?,?,?,?,?,?,?,?,3,CURRENT_TIMESTAMP) ON CONFLICT(note_id) DO UPDATE SET revision=excluded.revision,edited=0,source_hash=excluded.source_hash,source_transcript=excluded.source_transcript,source_participants=excluded.source_participants,source_speakers=excluded.source_speakers,references_json=excluded.references_json,topics_json=excluded.topics_json,provider=excluded.provider,model=excluded.model,language=excluded.language,prompt_version=excluded.prompt_version,generated_at=CURRENT_TIMESTAMP")
      .bind(job.note_id).bind(job.expected_revision+1).bind(source_hash(&job.source_transcript,job.source_participants.as_deref())).bind(&job.source_transcript).bind(&job.source_participants).bind(&job.source_speakers).bind(refs).bind(topics).bind(&settings.provider).bind(&settings.model).bind(language).execute(&mut *tx).await?;
    sqlx::query("UPDATE notes SET enhanced_content=?,updated_at=CURRENT_TIMESTAMP WHERE id=?")
        .bind(content)
        .bind(job.note_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await.map_err(NoteError::Commit)
}

impl std::fmt::Debug for SummarySettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SummarySettings").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SummaryReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SummaryReference").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SummaryState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SummaryState").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::notes::{self, NewNote};
    #[test]
    fn plain_text_preserves_surrounding_text_and_an_unfinished_citation() {
        let source = "[word](#summary-source-1) ".repeat(256);
        let markdown = format!("## Heading\n{source}[last](#summary-source-");
        assert_eq!(
            plain_text(&markdown),
            format!("Heading\n{}[last](#summary-source-", "[word] ".repeat(256))
        );
    }

    #[test]
    fn plain_text_handles_an_entire_note_of_short_lines_and_citations() {
        let line = "## [A](#summary-source-1)\r\n\n";
        let repeats = crate::sharing::MAX_NOTE as usize / line.len();
        let markdown = line.repeat(repeats);
        let rendered = plain_text(&markdown);
        let mut lines = rendered.split('\n');
        for _ in 0..repeats {
            assert_eq!(lines.next(), Some("[A]"));
            assert_eq!(lines.next(), Some(""));
        }
        assert_eq!(lines.next(), None);
    }

    async fn fixture(enabled: bool) -> (kw_storage::Db, SummarySettings, i64) {
        let db = kw_storage::Db::open_in_memory().await.unwrap();
        let settings = SummarySettings {
            enabled,
            provider: "local".into(),
            model: "fixture".into(),
            ..Default::default()
        };
        kw_storage::settings::set(db.pool(), SETTINGS_KEY, &settings)
            .await
            .unwrap();
        let id = notes::create(
            db.pool(),
            &NewNote {
                title: "Fixture".into(),
                content: "Original notes".into(),
                note_type: Some("meeting".into()),
                transcript: Some(
                    r#"[{"text":"Åsa will send the report Friday.","timestamp":0}]"#.into(),
                ),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        (db, settings, id)
    }
    #[tokio::test]
    async fn local_only_revokes_queued_manual_and_automatic_cloud_consent_across_restart() {
        for automatic in [false, true] {
            let (db, local, id) = fixture(automatic).await;
            let cloud = SummarySettings {
                provider: "openai".into(),
                ..local.clone()
            };
            if automatic {
                sqlx::query("UPDATE note_summary_jobs SET settings_json=? WHERE note_id=?")
                    .bind(serde_json::to_string(&cloud).unwrap())
                    .bind(id)
                    .execute(db.pool())
                    .await
                    .unwrap();
            } else {
                enqueue(db.pool(), id, &cloud, 0, false, false)
                    .await
                    .unwrap();
            }
            let mut tx = db.pool().begin().await.unwrap();
            save_local_only(&mut tx, &local, true).await.unwrap();
            tx.commit().await.unwrap();
            recover(db.pool()).await.unwrap();
            assert!(claim(db.pool()).await.unwrap().is_none());
            assert_eq!(
                state(db.pool(), id).await.unwrap().status.as_deref(),
                Some("cancelled")
            );
        }
        let (db, local, _) = fixture(true).await;
        let mut tx = db.pool().begin().await.unwrap();
        save_local_only(&mut tx, &local, true).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            claim(db.pool()).await.unwrap().is_some(),
            "verified local work can continue"
        );
    }

    #[tokio::test]
    async fn automatic_jobs_follow_enablement_and_ignore_personal_notes() {
        let (db, _, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(job.note_id, id);
        let personal = notes::create(
            db.pool(),
            &NewNote {
                transcript: Some("[]".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(state(db.pool(), personal).await.unwrap().status.is_none());
        let (disabled, _, _) = fixture(false).await;
        assert!(claim(disabled.pool()).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn unreadable_or_non_boolean_consent_never_queues_a_transcript() {
        let (db, _, id) = fixture(false).await;
        for value in [r#"{"enabled":1}"#, r#"{"enabled":"true"}"#, "invalid"] {
            sqlx::query("UPDATE settings SET value=? WHERE key=?")
                .bind(value)
                .bind(SETTINGS_KEY)
                .execute(db.pool())
                .await
                .unwrap();
            let mut connection = db.pool().acquire().await.unwrap();
            enqueue_automatic(&mut connection, id).await.unwrap();
            let count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM note_summary_jobs WHERE note_id=?")
                    .bind(id)
                    .fetch_one(&mut *connection)
                    .await
                    .unwrap();
            assert_eq!(count, 0);
        }
    }
    #[tokio::test]
    async fn imported_recording_and_job_roll_back_together() {
        let (db, _, _) = fixture(true).await;
        let before: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(db.pool())
            .await
            .unwrap();
        let result = notes::create_with_recording_job(
            db.pool(),
            &NewNote {
                note_type: Some("import".into()),
                transcript: Some("[]".into()),
                ..Default::default()
            },
            "fixture.wav",
            1.0,
            "fixture.wav",
            Some("nonexistent-job"),
        )
        .await;
        assert!(result.is_err());
        let after: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(before, after);
    }
    #[tokio::test]
    async fn restart_preserves_checkpoints_and_retry_deduplicates() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        progress(db.pool(), &job, 1, 3, r#"{"extract-0":{}}"#)
            .await
            .unwrap();
        recover(db.pool()).await.unwrap();
        assert_eq!(
            state(db.pool(), id).await.unwrap().status.as_deref(),
            Some("interrupted")
        );
        enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .unwrap();
        assert!(enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .is_err());
        let retry = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(retry.chunks_json, r#"{"extract-0":{}}"#);
        assert!(retry.generation > job.generation);
    }
    /// The model that wrote it, as stored at success, so the summary can name
    /// it (KNEG-367). A note whose summary row exists without one -- created
    /// by an edit before any generation -- names none.
    /// KNEG-449: the topics a summary named are stored with it and read back;
    /// a summary made without them reads as none, and a regenerated one
    /// replaces them.
    #[tokio::test]
    async fn a_summarys_topics_are_stored_and_replaced_with_it() {
        let (db, settings, id) = fixture(true).await;
        assert!(state(db.pool(), id).await.unwrap().topics.is_empty());
        let job = claim(db.pool()).await.unwrap().unwrap();
        let topics = vec![
            SummaryTopic {
                title: "Release date".into(),
                row_index: 0,
            },
            SummaryTopic {
                title: "Installer sign-off".into(),
                row_index: 2,
            },
        ];
        finish(db.pool(), &job, "Generated", &[], &topics, "en")
            .await
            .unwrap();
        assert_eq!(state(db.pool(), id).await.unwrap().topics, topics);
        let prompt_version: i64 =
            sqlx::query_scalar("SELECT prompt_version FROM note_summary_meta WHERE note_id=?")
                .bind(id)
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(prompt_version, 3);

        enqueue(db.pool(), id, &settings, 1, false, false)
            .await
            .unwrap();
        let again = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &again, "Regenerated", &[], &[], "en")
            .await
            .unwrap();
        assert!(state(db.pool(), id).await.unwrap().topics.is_empty());
    }

    /// A file database, so two connections can hold different snapshots, with
    /// one summary edit: revision 1, text "A".
    async fn file_fixture() -> (tempfile::TempDir, kw_storage::Db, i64) {
        let dir = tempfile::tempdir().unwrap();
        let db = kw_storage::Db::open(&dir.path().join("notes.db"))
            .await
            .unwrap();
        let id = notes::create(
            db.pool(),
            &NewNote {
                title: "Fixture".into(),
                content: "Original notes".into(),
                note_type: Some("meeting".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        edit(db.pool(), id, 0, "A").await.unwrap();
        (dir, db, id)
    }

    #[tokio::test]
    async fn a_summary_state_is_read_from_one_snapshot() {
        let (_dir, db, id) = file_fixture().await;
        let mut reader = db.pool().begin().await.unwrap();
        // The first read fixes this transaction's snapshot.
        let before = state_in(&mut reader, id).await.unwrap();
        edit(db.pool(), id, before.revision, "B").await.unwrap();
        let again = state_in(&mut reader, id).await.unwrap();
        assert_eq!((again.content.as_deref(), again.revision), (Some("A"), 1));
        drop(reader);
        let after = state(db.pool(), id).await.unwrap();
        assert_eq!((after.content.as_deref(), after.revision), (Some("B"), 2));
    }

    /// The reply to a summary edit is what that edit committed, never a later
    /// writer's text read after it (plan 1 T2): the pane judges whether a
    /// write was its own by this pair.
    ///
    /// The in-memory database has one connection and the pool hands it out
    /// first come, first served. So with "ours" queued before "theirs", a
    /// reply read after the edit's commit would queue behind "theirs" and read
    /// its text.
    #[tokio::test]
    async fn edit_errors_distinguish_rejected_conflicting_trashed_and_missing_notes() {
        use crate::write_error::WriteCode;
        let (db, _, id) = fixture(false).await;
        let pool = db.pool();
        let first = edit_and_state(pool, id, 0, "One").await.unwrap();
        assert_eq!(
            edit_and_state(pool, id, 0, "Wrong revision")
                .await
                .err()
                .unwrap()
                .code,
            WriteCode::Conflict
        );
        sqlx::query("CREATE TRIGGER reject_edit BEFORE UPDATE OF enhanced_content ON notes BEGIN SELECT RAISE(ABORT, 'rejected'); END")
            .execute(pool).await.unwrap();
        let error = edit_and_state(pool, id, first.revision, "Do not log this text")
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, WriteCode::Rejected);
        assert!(error.unchanged);
        assert!(!format!("{error:?}").contains("Do not log"));
        let stored = state(pool, id).await.unwrap();
        assert_eq!(
            stored.revision, first.revision,
            "the metadata change rolled back too"
        );
        assert_eq!(stored.content.as_deref(), Some("One"));
        crate::trash::trash(pool, id).await.unwrap();
        assert_eq!(
            edit_and_state(pool, id, first.revision, "Trash")
                .await
                .err()
                .unwrap()
                .code,
            WriteCode::Trashed
        );
        assert_eq!(
            edit_and_state(pool, id + 99, 0, "Missing")
                .await
                .err()
                .unwrap()
                .code,
            WriteCode::Missing
        );
    }

    #[tokio::test]
    async fn an_edit_replies_with_what_it_committed_while_another_writer_waits() {
        let (db, _, id) = fixture(false).await;
        edit(db.pool(), id, 0, "A").await.unwrap();
        let held = db.pool().begin().await.unwrap();
        let pool = db.pool().clone();
        let ours = tokio::spawn(async move { edit_and_state(&pool, id, 1, "ours").await });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let pool = db.pool().clone();
        let theirs = tokio::spawn(async move { edit(&pool, id, 2, "theirs").await });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        drop(held);
        let reply = ours.await.unwrap().unwrap();
        assert_eq!(
            (reply.content.as_deref(), reply.revision),
            (Some("ours"), 2)
        );
        theirs.await.unwrap().unwrap();
        let stored = state(db.pool(), id).await.unwrap();
        assert_eq!(
            (stored.content.as_deref(), stored.revision),
            (Some("theirs"), 3)
        );
    }

    #[tokio::test]
    async fn a_finished_summary_reports_its_model() {
        let (db, _, id) = fixture(true).await;
        assert_eq!(state(db.pool(), id).await.unwrap().model, None);
        let job = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        assert_eq!(
            state(db.pool(), id).await.unwrap().model.as_deref(),
            Some("fixture")
        );

        let (db, _, id) = fixture(false).await;
        edit(db.pool(), id, 0, "Written by hand").await.unwrap();
        assert_eq!(state(db.pool(), id).await.unwrap().model, None);
    }

    #[tokio::test]
    async fn failed_regeneration_keeps_edits_and_original_notes() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        edit(db.pool(), id, 1, "My edit").await.unwrap();
        assert!(enqueue(db.pool(), id, &settings, 2, false, false)
            .await
            .is_err());
        enqueue(db.pool(), id, &settings, 2, true, false)
            .await
            .unwrap();
        let retry = claim(db.pool()).await.unwrap().unwrap();
        fail(db.pool(), &retry, "Provider unavailable")
            .await
            .unwrap();
        let note = notes::get(db.pool(), id).await.unwrap().unwrap();
        assert_eq!(note.content, "Original notes");
        assert_eq!(note.enhanced_content.as_deref(), Some("My edit"));
    }
    #[tokio::test]
    async fn edits_cancellation_and_source_changes_reject_late_results() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        edit(db.pool(), id, 0, "Human edit").await.unwrap();
        assert!(!active(db.pool(), &job).await.unwrap());
        assert!(finish(db.pool(), &job, "Late result", &[], &[], "en")
            .await
            .is_err());
        cancel(db.pool(), id).await.unwrap();
        enqueue(db.pool(), id, &settings, 1, true, false)
            .await
            .unwrap();
        let next = claim(db.pool()).await.unwrap().unwrap();
        cancel(db.pool(), id).await.unwrap();
        assert!(finish(db.pool(), &next, "Late", &[], &[], "en")
            .await
            .is_err());
        enqueue(db.pool(), id, &settings, 1, true, false)
            .await
            .unwrap();
        let changed = claim(db.pool()).await.unwrap().unwrap();
        sqlx::query("UPDATE notes SET transcript='[]' WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(!active(db.pool(), &changed).await.unwrap());
        assert!(finish(db.pool(), &changed, "Late", &[], &[], "en")
            .await
            .is_err());
    }
    fn anna() -> [crate::people::Participant; 1] {
        [crate::people::Participant {
            display_name: Some("Anna".into()),
            email: Some("anna@example.com".into()),
        }]
    }

    /// KNEG-362. A note's people are part of what its summary is made from,
    /// and since they became editable they can change after it. A summary
    /// still queued -- the automatic one queued when a meeting is saved, the
    /// moment people get added -- starts from the note as it is when it
    /// starts. One already being made is stopped rather than finished from
    /// the old people, and a finished one is marked out of date.
    #[tokio::test]
    async fn a_queued_summary_starts_from_the_people_on_the_note_when_it_starts() {
        let (db, _, id) = fixture(true).await;
        crate::people::set_participants(db.pool(), id, &anna())
            .await
            .unwrap();
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(
            job.source_participants.as_deref(),
            Some(r#"[{"displayName":"Anna","email":"anna@example.com"}]"#)
        );
        assert!(active(db.pool(), &job).await.unwrap());
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        assert!(!state(db.pool(), id).await.unwrap().outdated);
    }

    #[tokio::test]
    async fn changing_a_note_s_people_stops_a_summary_being_made_and_outdates_a_finished_one() {
        let (db, settings, id) = fixture(true).await;
        let running = claim(db.pool()).await.unwrap().unwrap();
        crate::people::set_participants(db.pool(), id, &anna())
            .await
            .unwrap();
        assert!(!active(db.pool(), &running).await.unwrap());
        assert!(finish(db.pool(), &running, "Late", &[], &[], "en")
            .await
            .is_err());
        fail(db.pool(), &running, "stopped").await.unwrap();

        enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .unwrap();
        let job = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        assert!(!state(db.pool(), id).await.unwrap().outdated);

        crate::people::set_participants(db.pool(), id, &[])
            .await
            .unwrap();
        assert!(state(db.pool(), id).await.unwrap().outdated);
    }

    /// Saved progress was made with the people the job had: kept when they
    /// are still the note's at the start, dropped when they changed while it
    /// waited, so a retry never mixes extracts made for two sets of people.
    #[tokio::test]
    async fn a_retry_s_saved_progress_is_dropped_when_the_people_changed_while_it_waited() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        progress(db.pool(), &job, 1, 3, r#"{"extract-0":{}}"#)
            .await
            .unwrap();
        recover(db.pool()).await.unwrap();
        enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .unwrap();
        crate::people::set_participants(db.pool(), id, &anna())
            .await
            .unwrap();
        let retry = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(retry.chunks_json, "{}");
        assert!(active(db.pool(), &retry).await.unwrap());
    }

    /// KNEG-605. A summary names the speakers as they were named when it was
    /// made, so the names are part of what it is made from. Renaming one
    /// stops a summary being made from the old name, and marks a finished one
    /// out of date, as changing the people does.
    #[tokio::test]
    async fn renaming_a_speaker_stops_a_summary_being_made_and_outdates_a_finished_one() {
        let (db, settings, id) = fixture(true).await;
        crate::speakers::rename(db.pool(), id, "speaker_0", "Alice")
            .await
            .unwrap();
        let running = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(
            job_speakers(&running).unwrap(),
            [("speaker_0".to_owned(), "Alice".to_owned())].into()
        );
        crate::speakers::rename(db.pool(), id, "speaker_0", "Bea")
            .await
            .unwrap();
        assert!(!active(db.pool(), &running).await.unwrap());
        assert!(finish(
            db.pool(),
            &running,
            "Alice will send the quote",
            &[],
            &[],
            "en"
        )
        .await
        .is_err());
        fail(db.pool(), &running, "stopped").await.unwrap();

        enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .unwrap();
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(
            job_speakers(&job).unwrap(),
            [("speaker_0".to_owned(), "Bea".to_owned())].into()
        );
        finish(db.pool(), &job, "Bea will send the quote", &[], &[], "en")
            .await
            .unwrap();
        assert!(!state(db.pool(), id).await.unwrap().outdated);

        crate::speakers::rename(db.pool(), id, "speaker_1", "Carl")
            .await
            .unwrap();
        assert!(state(db.pool(), id).await.unwrap().outdated, "a new name");
        crate::speakers::rename(db.pool(), id, "speaker_1", "")
            .await
            .unwrap();
        assert!(
            !state(db.pool(), id).await.unwrap().outdated,
            "back as it was"
        );
        crate::speakers::rename(db.pool(), id, "speaker_0", "")
            .await
            .unwrap();
        assert!(
            state(db.pool(), id).await.unwrap().outdated,
            "a name removed"
        );
    }

    /// The automatic summary is queued when a meeting's speaker labels
    /// settle, usually before anyone renames a speaker; it starts from the
    /// names the note has when it starts.
    #[tokio::test]
    async fn a_queued_summary_starts_from_the_names_on_the_note_when_it_starts() {
        let (db, _, id) = fixture(true).await;
        crate::speakers::rename(db.pool(), id, "speaker_0", "Bea")
            .await
            .unwrap();
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(
            job_speakers(&job).unwrap(),
            [("speaker_0".to_owned(), "Bea".to_owned())].into()
        );
        assert!(active(db.pool(), &job).await.unwrap());
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        assert!(!state(db.pool(), id).await.unwrap().outdated);
    }

    /// A summary made before the names were kept with it says nothing about
    /// them, so it isn't marked out of date by them.
    #[tokio::test]
    async fn a_summary_made_before_names_were_kept_is_not_judged_by_them() {
        let (db, _, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &job, "Generated", &[], &[], "en")
            .await
            .unwrap();
        sqlx::query("UPDATE note_summary_meta SET source_speakers=NULL WHERE note_id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        crate::speakers::rename(db.pool(), id, "speaker_0", "Bea")
            .await
            .unwrap();
        assert!(!state(db.pool(), id).await.unwrap().outdated);
    }

    /// Saved progress was made with the names the job had, as with people.
    #[tokio::test]
    async fn a_retry_s_saved_progress_is_dropped_when_a_name_changed_while_it_waited() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        progress(db.pool(), &job, 1, 3, r#"{"extract-0":{}}"#)
            .await
            .unwrap();
        recover(db.pool()).await.unwrap();
        enqueue(db.pool(), id, &settings, 0, false, true)
            .await
            .unwrap();
        crate::speakers::rename(db.pool(), id, "speaker_0", "Bea")
            .await
            .unwrap();
        let retry = claim(db.pool()).await.unwrap().unwrap();
        assert_eq!(retry.chunks_json, "{}");
        assert!(active(db.pool(), &retry).await.unwrap());
    }

    #[tokio::test]
    async fn summaries_are_searchable_and_deleted_with_notes() {
        let (db, _, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        finish(db.pool(), &job, "UniqueSummaryWord", &[], &[], "en")
            .await
            .unwrap();
        assert_eq!(
            notes::search(db.pool(), "UniqueSummaryWord", 10)
                .await
                .unwrap()
                .len(),
            1
        );
        sqlx::query("DELETE FROM notes WHERE id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        let count:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM note_summary_jobs)+(SELECT count(*) FROM note_summary_meta)").fetch_one(db.pool()).await.unwrap();
        assert_eq!(count, 0);
    }
    #[tokio::test]
    async fn an_invalidated_generation_can_be_retried_without_restarting() {
        let (db, settings, id) = fixture(true).await;
        let pool = db.pool();
        let stale = claim(pool).await.unwrap().unwrap();
        sqlx::query("UPDATE notes SET transcript=? WHERE id=?")
            .bind(r#"[{"text":"Revised"}]"#)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        assert!(!active(pool, &stale).await.unwrap());
        assert!(enqueue(pool, id, &settings, 0, false, false).await.is_err());
        fail(pool, &stale, "source changed").await.unwrap();
        enqueue(pool, id, &settings, 0, false, false).await.unwrap();
        let next = claim(pool).await.unwrap().unwrap();
        fail(pool, &stale, "late reply").await.unwrap();
        assert!(active(pool, &next).await.unwrap());
    }

    #[tokio::test]
    async fn enqueue_distinguishes_missing_note_and_storage_failure() {
        let (db, settings, id) = fixture(false).await;
        assert!(matches!(
            enqueue(db.pool(), -1, &settings, 0, false, false).await,
            Err(NoteError::Missing)
        ));
        sqlx::query("DROP TABLE speaker_mappings")
            .execute(db.pool())
            .await
            .unwrap();
        assert!(matches!(
            enqueue(db.pool(), id, &settings, 0, false, false).await,
            Err(NoteError::Database(_))
        ));
    }

    /// KNEG-401. A note moved to Trash takes its summary work with it: a
    /// queued job is cancelled before it starts, one being made can't be
    /// finished, and none is queued while the note is there. Restored, it can
    /// be summarised again.
    #[tokio::test]
    async fn a_note_in_trash_is_not_summarised() {
        let (db, settings, id) = fixture(true).await;
        assert!(crate::trash::trash(db.pool(), id).await.unwrap());
        assert_eq!(
            state(db.pool(), id).await.unwrap().status.as_deref(),
            Some("cancelled")
        );
        assert!(claim(db.pool()).await.unwrap().is_none());
        let refused = enqueue(db.pool(), id, &settings, 0, false, false)
            .await
            .unwrap_err();
        assert!(matches!(refused, NoteError::Trashed(_)));
        let refused = WriteError::from(refused);
        assert_eq!(refused.recovery, crate::write_error::WriteRecovery::Restore);
        assert_eq!(
            refused.message,
            "This note is in Trash. Restore it to summarise it."
        );
        assert!(claim(db.pool()).await.unwrap().is_none());
        let error: WriteError = edit(db.pool(), id, 0, "Written in Trash")
            .await
            .unwrap_err()
            .into();
        assert_eq!(error.code, crate::write_error::WriteCode::Trashed);
        assert_eq!(
            notes::get(db.pool(), id)
                .await
                .unwrap()
                .unwrap()
                .enhanced_content,
            None
        );
        assert_eq!(state(db.pool(), id).await.unwrap().revision, 0);

        assert!(crate::trash::restore(db.pool(), id).await.unwrap());
        enqueue(db.pool(), id, &settings, 0, false, false)
            .await
            .unwrap();
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert!(crate::trash::trash(db.pool(), id).await.unwrap());
        assert!(!active(db.pool(), &job).await.unwrap());
        assert!(finish(db.pool(), &job, "Late", &[], &[], "en")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn disabling_summaries_cancels_automatic_jobs_and_preserves_manual_requests() {
        let (db, settings, id) = fixture(true).await;
        save_settings(
            db.pool(),
            &SummarySettings {
                enabled: false,
                ..settings.clone()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            state(db.pool(), id).await.unwrap().status.as_deref(),
            Some("cancelled")
        );
        enqueue(db.pool(), id, &settings, 0, false, false)
            .await
            .unwrap();
        save_settings(
            db.pool(),
            &SummarySettings {
                enabled: false,
                ..settings.clone()
            },
        )
        .await
        .unwrap();
        assert_eq!(
            state(db.pool(), id).await.unwrap().status.as_deref(),
            Some("queued")
        );
    }
    #[tokio::test]
    async fn stale_automatic_jobs_require_current_permission_before_claim_and_dispatch() {
        let (db, settings, id) = fixture(true).await;
        let job = claim(db.pool()).await.unwrap().unwrap();
        assert!(active(db.pool(), &job).await.unwrap());
        save_settings(
            db.pool(),
            &SummarySettings {
                enabled: false,
                ..settings.clone()
            },
        )
        .await
        .unwrap();
        assert!(!active(db.pool(), &job).await.unwrap());
        sqlx::query("UPDATE note_summary_jobs SET status='queued' WHERE note_id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(claim(db.pool()).await.unwrap().is_none());
        recover(db.pool()).await.unwrap();
        assert_eq!(
            state(db.pool(), id).await.unwrap().status.as_deref(),
            Some("cancelled")
        );
        save_settings(db.pool(), &settings).await.unwrap();
        sqlx::query("DELETE FROM note_summary_jobs WHERE note_id=?")
            .bind(id)
            .execute(db.pool())
            .await
            .unwrap();
        crate::trash::trash(db.pool(), id).await.unwrap();
        let mut connection = db.pool().acquire().await.unwrap();
        enqueue_automatic(&mut connection, id).await.unwrap();
        drop(connection);
        assert!(claim(db.pool()).await.unwrap().is_none());
    }
    #[test]
    fn debug_output_never_contains_prose_or_endpoints() {
        let settings = SummarySettings {
            self_hosted_url: Some("https://private.example".into()),
            ..Default::default()
        };
        assert!(!format!("{settings:?}").contains("private"));
    }
}
