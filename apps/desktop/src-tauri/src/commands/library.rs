//! Note queries, edits, folder membership, Trash and recording commands.

use super::*;
use kw_notes_core::speaker_moves::{self, MoveTarget, MovedLine};

// The local API serves this same data over HTTP (`crates/local-api/src/server.rs`),
// and the two surfaces read one database, so they must not disagree about what
// is allowed. Every judgement below is the one already made there, referenced
// rather than re-derived.

/// The default number of rows a list command returns, matching the local API's
/// `wire::DEFAULT_LIMIT`.
pub(super) const NOTES_DEFAULT_LIMIT: i64 = 100;

/// The most rows any list command will return, matching `wire::MAX_LIMIT`.
/// A larger request is clamped rather than refused — the caller gets fewer rows
/// than it asked for, never an error it has to handle.
pub(super) const NOTES_MAX_LIMIT: i64 = 500;

pub(super) fn notes_limit(requested: Option<i64>) -> CmdResult<i64> {
    match requested {
        None => Ok(NOTES_DEFAULT_LIMIT),
        Some(0) => Err("a limit of 0 returns nothing; omit it for the default".to_owned()),
        Some(n) if n < 0 => Err("a limit must be positive".to_owned()),
        Some(n) => Ok(n.min(NOTES_MAX_LIMIT)),
    }
}

fn positive_id(value: Option<i64>, field: &str) -> CmdResult<Option<i64>> {
    match value {
        Some(id) if id <= 0 => Err(format!("{field:?} must be a positive id")),
        other => Ok(other),
    }
}

/// A new note, as the renderer sends it.
///
/// A separate type from `notes::NewNote`, which is not `Deserialize`. That is
/// the right boundary: this is where an untrusted payload is validated, and the
/// domain type stays free of serialization concerns.
///
/// `deny_unknown_fields` is deliberate. A mistyped field name would otherwise be
/// dropped in silence and the note saved without it — the same shape of defect
/// as a frontend type declaring a field the backend never sends.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
// serde defaults an absent `Option<T>` to `None`, so these keys may be omitted
// as well as sent as null. The declaration says both rather than only one.
#[ts(optional_fields = nullable)]
pub struct NewNoteRequest {
    pub title: String,
    pub content: String,
    pub note_type: Option<String>,
    pub folder_id: Option<i64>,
    /// A JSON array of transcript segments, as stored.
    pub transcript: Option<String>,
    /// A JSON array of `{displayName, email}`, as stored.
    pub participants: Option<String>,
    pub audio_duration_seconds: Option<f64>,
}

/// The fields of a note to change. Absent means leave it alone.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
// serde defaults an absent `Option<T>` to `None`, so these keys may be omitted
// as well as sent as null. The declaration says both rather than only one.
#[ts(optional_fields = nullable)]
pub struct NoteUpdateRequest {
    pub title: Option<String>,
    pub content: Option<String>,
    pub folder_id: Option<i64>,
    /// The title the editor last read or saved. When sent, the save goes
    /// through only if the note still has it (KNEG-598).
    pub expected_title: Option<String>,
    /// The text the editor last read or saved, as `expected_title` is.
    pub expected_content: Option<String>,
}

/// The editor's save was made from a copy that has changed since: through the
/// local API, or another window. Compared by the editor, so keep it in step
/// with `NOTE_CHANGED_ELSEWHERE` in `apps/desktop/src/lib/ipc.ts` (KNEG-598).
pub(crate) const CHANGED_ELSEWHERE: &str =
    "This note was changed outside this window since you opened it.";

impl NoteUpdateRequest {
    /// Refuse an update that would change nothing.
    ///
    /// Same rule as the API's `NotePatch::validate` (`crates/local-api/src/wire.rs:247`):
    /// an empty patch is almost always a caller bug, and answering "saved" to it
    /// hides one.
    pub(super) fn validate(&self) -> CmdResult<notes::NoteUpdate> {
        if self.title.is_none() && self.content.is_none() && self.folder_id.is_none() {
            return Err(
                "nothing to change: send at least one of 'title', 'content', or 'folderId'"
                    .to_owned(),
            );
        }
        positive_id(self.folder_id, "folderId")?;
        if let Some(title) = &self.title {
            if title.len() > 1000 {
                return Err("'title' is too long".to_owned());
            }
        }

        Ok(notes::NoteUpdate {
            title: self.title.clone(),
            content: self.content.clone(),
            folder_id: self.folder_id,
        })
    }
}

/// One of a note's people, as the renderer sends them: an email, a name, or
/// both (KNEG-362). Checked and tidied by `people::set_participants`.
#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[ts(optional_fields = nullable)]
pub struct ParticipantRequest {
    pub email: Option<String>,
    pub display_name: Option<String>,
}

/// Notes, most recently updated first.
///
/// There is no cursor, and that is not an omission. Notes are ordered by
/// `updated_at`, so an id cursor would skip or repeat rows as notes are edited.
/// The local API refuses a cursor here explicitly for the same reason
/// (`crates/local-api/src/server.rs:219`), and `notes::list` records the
/// reasoning at `crates/notes-core/src/notes.rs:104`.
///
/// `person` is an email: the notes that person is on, for the Notes panel's
/// People list (KNEG-362). It is a filter of its own, not one more clause
/// beside the type and the folder, so it is refused alongside either rather
/// than one of them being dropped in silence.
#[tauri::command]
pub async fn notes_list(
    state: State<'_, AppState>,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::Note>> {
    list_notes(&state, note_type, folder_id, person, limit).await
}

/// Desktop metadata list. The full `notes_list` wire contract stays unchanged.
#[tauri::command]
pub async fn notes_list_summaries(
    state: State<'_, AppState>,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
    unfiled: Option<bool>,
) -> CmdResult<Vec<notes::NoteListItem>> {
    let folder_id = positive_id(folder_id, "folderId")?;
    let limit = notes_limit(limit)?;
    // The notes in no folder, for the library when it holds more than the
    // newest hundred (KNEG-601). A filter of its own, as `person` is.
    if unfiled == Some(true) {
        if note_type.is_some() || folder_id.is_some() || person.is_some() {
            return Err("'unfiled' is a filter of its own: send it without 'noteType', 'folderId' or 'person'".to_owned());
        }
        return notes::list_unfiled_summaries(state.db().pool(), limit)
            .await
            .map_err(|e| fail("could not list the notes in no folder", e));
    }
    if let Some(email) = person {
        if email.trim().is_empty() {
            return Err("a person filter needs an email".to_owned());
        }
        if note_type.is_some() || folder_id.is_some() {
            return Err(
                "'person' is a filter of its own: send it without 'noteType' or 'folderId'"
                    .to_owned(),
            );
        }
        return people::list_summaries_by_person(state.db().pool(), &email, limit)
            .await
            .map_err(|e| fail("could not list the person's notes", e));
    }
    notes::list_summaries(state.db().pool(), note_type.as_deref(), folder_id, limit)
        .await
        .map_err(|e| fail("could not list notes", e))
}

/// How many notes the library holds outside Trash, in all, in no folder and
/// in each folder (KNEG-601). The library loads only the newest notes, so its
/// counts come from here.
#[tauri::command]
pub async fn notes_counts(state: State<'_, AppState>) -> CmdResult<notes::NoteCounts> {
    notes::counts(state.db().pool())
        .await
        .map_err(|e| fail("could not count the notes", e))
}

#[tauri::command]
pub async fn notes_get_summary(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<notes::NoteListItem>> {
    notes::get_summary(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read note metadata", e))
}

/// `notes_list`'s work, apart from Tauri's `State` so a test can run it.
pub(super) async fn list_notes(
    state: &AppState,
    note_type: Option<String>,
    folder_id: Option<i64>,
    person: Option<String>,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::Note>> {
    let folder_id = positive_id(folder_id, "folderId")?;
    let limit = notes_limit(limit)?;

    if let Some(email) = person {
        if email.trim().is_empty() {
            return Err("a person filter needs an email".to_owned());
        }
        if note_type.is_some() || folder_id.is_some() {
            return Err(
                "'person' is a filter of its own: send it without 'noteType' or 'folderId'"
                    .to_owned(),
            );
        }
        return people::list_by_person(state.db().pool(), &email, limit)
            .await
            .map_err(|e| fail("could not list the person's notes", e));
    }

    notes::list(state.db().pool(), note_type.as_deref(), folder_id, limit)
        .await
        .map_err(|e| fail("could not list notes", e))
}

/// Everyone named by email on a note, with how many notes each is on, for
/// the Notes panel's People list (KNEG-362).
#[tauri::command]
pub async fn people_page(
    state: State<'_, AppState>,
    limit: i64,
    offset: i64,
) -> CmdResult<Vec<people::Person>> {
    people::page(state.db().pool(), limit, offset)
        .await
        .map_err(|e| fail("could not read people", e))
}

#[tauri::command]
pub async fn people_list(state: State<'_, AppState>) -> CmdResult<Vec<people::Person>> {
    people::people(state.db().pool())
        .await
        .map_err(|e| fail("could not list people", e))
}

/// Replace a note's people. Returns whether the note existed. What the
/// person typed wrong -- an email that isn't one -- comes back in plain words,
/// to be shown as it is.
#[tauri::command]
pub async fn notes_set_participants(
    state: State<'_, AppState>,
    id: i64,
    participants: Vec<ParticipantRequest>,
) -> CmdResult<bool> {
    save_participants(&state, id, participants).await
}

/// `notes_set_participants`' work, apart from Tauri's `State`.
pub(super) async fn save_participants(
    state: &AppState,
    id: i64,
    participants: Vec<ParticipantRequest>,
) -> CmdResult<bool> {
    let list: Vec<people::Participant> = participants
        .into_iter()
        .map(|request| people::Participant {
            display_name: request.display_name,
            email: request.email,
        })
        .collect();
    let saved = people::set_participants(state.db().pool(), id, &list)
        .await
        .map_err(|error| match error {
            refused @ (people::PeopleError::NotAnEmail(_)
            | people::PeopleError::Unnamed
            | people::PeopleError::TooMany) => refused.to_string(),
            people::PeopleError::Storage(e) => fail("could not save the note's people", e),
            people::PeopleError::Encode(e) => fail("could not save the note's people", e),
        })?;
    unless_in_trash(state, id, saved).await
}

/// Full-text search across notes.
///
/// The query is escaped into FTS5 syntax by `notes::escape_query` rather than
/// passed through, because users type prose and FTS5 reads expressions. A query
/// with nothing searchable in it returns no rows rather than every note.
#[tauri::command]
pub async fn notes_search(
    state: State<'_, AppState>,
    query: String,
    limit: Option<i64>,
) -> CmdResult<Vec<notes::SearchHit>> {
    if query.trim().is_empty() {
        return Err("a search needs something to search for".to_owned());
    }
    let limit = notes_limit(limit)?;

    notes::search(state.db().pool(), &query, limit)
        .await
        .map_err(|e| fail("could not search notes", e))
}

/// One note, or `None` if there is no such id. A note in Trash is returned
/// too, with `trashedAt`, so the screen can show it as in Trash (KNEG-401).
#[tauri::command]
pub async fn notes_get(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<notes::WorkspaceNote>> {
    notes::workspace_note(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note", e))
}

/// Create a note, returning its id.
#[tauri::command]
pub async fn notes_create(state: State<'_, AppState>, request: NewNoteRequest) -> CmdResult<i64> {
    positive_id(request.folder_id, "folderId")?;

    notes::create(
        state.db().pool(),
        &notes::NewNote {
            calendar_event_id: None,
            recording_details: None,
            title: request.title,
            content: request.content,
            note_type: request.note_type,
            folder_id: request.folder_id,
            transcript: request.transcript,
            participants: request.participants,
            audio_duration_seconds: request.audio_duration_seconds,
            // Not the caller's to say: only the app's own saves know where a
            // transcript was made (KNEG-368).
            transcribed_by: None,
        },
    )
    .await
    .map_err(|e| fail("could not create the note", e))
}

/// Apply a partial update. Returns whether the note existed; a note in Trash
/// is refused in plain words (KNEG-401).
#[tauri::command]
pub async fn notes_update(
    state: State<'_, AppState>,
    id: i64,
    request: NoteUpdateRequest,
) -> Result<bool, WriteError> {
    update_note(&state, id, request)
        .await
        .inspect_err(|error| state.incidents.write(error))
}

/// `notes_update`'s work, apart from Tauri's `State` so a test can run it.
pub(super) async fn update_note(
    state: &AppState,
    id: i64,
    request: NoteUpdateRequest,
) -> Result<bool, WriteError> {
    let change = request.validate().map_err(WriteError::rejected)?;
    let expected = notes::Expected {
        title: request.expected_title,
        content: request.expected_content,
    };
    let pool = state.db().pool();
    let outcome = notes::update_if_unchanged(pool, id, &change, &expected)
        .await
        .map_err(|_| {
            WriteError::unknown(
                "The note save could not be confirmed. Retry to check what was saved.",
            )
        })?;
    match outcome {
        notes::Guarded::Updated => Ok(true),
        notes::Guarded::Changed => Err(WriteError::conflict(CHANGED_ELSEWHERE)),
        notes::Guarded::Missing => match trash::is_trashed(pool, id).await {
            Ok(true) => Err(WriteError::trashed()),
            Ok(false) => Err(WriteError::missing()),
            Err(_) => Err(WriteError::rejected(
                "Could not check Trash. Copy the draft or try again.",
            )),
        },
    }
}

/* -------------------------------------------------------------- trash */

/// Move a note to Trash (KNEG-401). Returns whether it moved: `false` for a
/// note that isn't there or is already in Trash. Nothing is deleted, its
/// recording included; Restore brings it back, and only a person empties
/// Trash. This is what Delete does, on the screen and through the local API.
#[tauri::command]
pub async fn notes_trash(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    trash::trash(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not move the note to Trash", e))
}

/// Bring a note back from Trash. Returns whether it came back: `false` for a
/// note that isn't there or isn't in Trash.
#[tauri::command]
pub async fn notes_restore(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    trash::restore(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not restore the note", e))
}

/// Delete a note in Trash forever, with its recording. Returns whether it
/// went: `false` for a note that isn't there or isn't in Trash -- a live note
/// is never deleted forever. The original of an imported recording is never
/// the app's, so it is never touched.
#[tauri::command]
pub async fn notes_delete_forever(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    note_recordings::delete_forever(state.db().pool(), id, state.recording_directory())
        .await
        .map_err(|e| purge_failed("could not delete the note", e))
}

/// A deletion forever that didn't happen, as the screen shows it: why, in
/// plain words, when the person can act on it -- Trash not yet on disk, a
/// recording that won't go, notes left in Trash without theirs -- and a
/// storage failure with its context otherwise.
fn purge_failed(context: &str, error: note_recordings::PurgeError) -> String {
    match error {
        note_recordings::PurgeError::Storage(e) => fail(context, e),
        said @ (note_recordings::PurgeError::NotOnDisk
        | note_recordings::PurgeError::RecordingKept
        | note_recordings::PurgeError::NotesKept
        | note_recordings::PurgeError::Partial { .. }) => said.to_string(),
    }
}

/// Everything in Trash, most recently trashed first, with what their
/// recordings take on this computer.
#[tauri::command]
pub async fn notes_trash_list(state: State<'_, AppState>) -> CmdResult<trash::TrashSummary> {
    trash::list(state.db().pool(), state.recording_directory())
        .await
        .map_err(|e| fail("could not list Trash", e))
}

/// Delete forever, with their recordings, the notes `ids` that are still in
/// Trash: the ones Empty trash asked about. A note moved to Trash while the
/// question was open -- through the local API, say -- isn't among them and
/// stays. Returns how many notes went.
#[tauri::command]
pub async fn notes_empty_trash(state: State<'_, AppState>, ids: Vec<i64>) -> CmdResult<u64> {
    note_recordings::empty_trash(state.db().pool(), &ids, state.recording_directory())
        .await
        .map_err(|e| purge_failed("could not empty Trash", e))
}

/// Move a note into a folder, or out of every folder with `folderId: null`.
///
/// `notes_update` cannot express "no folder": its `folderId` is absent or
/// set, as a partial update's should be. This is the one call that unfiles.
/// A note in Trash is refused in plain words (KNEG-401).
#[tauri::command]
pub async fn notes_set_folder(
    state: State<'_, AppState>,
    id: i64,
    folder_id: Option<i64>,
) -> CmdResult<bool> {
    let moved = notes::set_folder(state.db().pool(), id, folder_id)
        .await
        .map_err(|e| fail("could not move the note", e))?;
    unless_in_trash(&state, id, moved).await
}

/// A note's speaker name is one edit for every segment with that raw label.
#[tauri::command]
pub async fn note_speaker_rename(
    state: State<'_, AppState>,
    id: i64,
    speaker_id: String,
    name: String,
) -> CmdResult<()> {
    if speaker_id.trim().is_empty() {
        return Err("a speaker id cannot be blank".to_owned());
    }
    let renamed = speakers::rename(state.db().pool(), id, &speaker_id, &name)
        .await
        .map_err(|e| fail("could not rename the speaker", e))?;
    unless_in_trash(&state, id, renamed)
        .await?
        .then_some(())
        .ok_or_else(|| "there is no note with that id".to_owned())
}

/// Give some of a note's lines to another speaker, or put them back (KNEG-578).
#[tauri::command]
pub async fn note_lines_set_speaker(
    state: State<'_, AppState>,
    id: i64,
    lines: Vec<MovedLine>,
    target: MoveTarget,
) -> Result<(), WriteError> {
    speaker_moves::move_lines(state.db().pool(), id, &lines, &target)
        .await
        .map_err(Into::into)
}

/// Offer note participants and previously used names while naming a speaker.
#[tauri::command]
pub async fn note_speaker_suggestions(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Vec<String>> {
    speakers::suggestions(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not suggest speaker names", e))
}

/// Durable local recording disposition, independent of editable note text.
#[tauri::command]
pub async fn note_recording_state(
    state: State<'_, AppState>,
    id: i64,
) -> Result<
    Option<kw_notes_core::recording_state::NoteRecordingState>,
    kw_notes_core::note_error::NoteReadError,
> {
    kw_notes_core::recording_state::get(state.db().pool(), id, state.recording_directory())
        .await
        .map_err(Into::into)
}

/// Explicitly retry the deletion requested for this specific recording.
#[tauri::command]
pub async fn note_recording_retry_deletion(
    state: State<'_, AppState>,
    id: i64,
) -> Result<
    kw_notes_core::recording_state::NoteRecordingState,
    kw_notes_core::write_error::WriteError,
> {
    kw_notes_core::recording_state::retry(state.db().pool(), id, state.recording_directory())
        .await
        .map_err(Into::into)
}

/// The recording attached to a note, if it has one.
#[tauri::command]
pub async fn note_recording_get(
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<Option<NoteRecording>> {
    note_recordings::get(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note's recording", e))
}

/// Pick and attach in Rust: no filesystem path crosses this IPC boundary.
#[tauri::command]
pub async fn note_recording_attach_from_dialog(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<NoteRecording>, WriteError> {
    use tauri_plugin_dialog::DialogExt as _;
    crate::recording_attach::ensure_available(state.db(), id).await?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Attach original recording")
        .add_filter("WAV recording", &["wav"])
        .pick_file(move |chosen| {
            let _ = tx.send(chosen);
        });
    let selected = rx
        .await
        .map_err(|_| WriteError::rejected("The file picker closed. Choose a recording again."))?
        .map(|chosen| {
            chosen.into_path().map_err(|_| {
                WriteError::rejected("The recording could not be opened. Choose a local WAV file.")
            })
        })
        .transpose()?;
    crate::recording_attach::from_selection(
        state.db().clone(),
        id,
        selected,
        state.recording_directory().to_owned(),
    )
    .await
}

/// Folders in display order.
#[tauri::command]
pub async fn folders_list(state: State<'_, AppState>) -> CmdResult<Vec<notes::Folder>> {
    notes::folders(state.db().pool())
        .await
        .map_err(|e| fail("could not list folders", e))
}

/// Create a folder, returning its id.
#[tauri::command]
pub async fn folder_create(state: State<'_, AppState>, name: String) -> CmdResult<i64> {
    if name.trim().is_empty() {
        return Err("a folder needs a name".to_owned());
    }

    notes::create_folder(state.db().pool(), &name)
        .await
        .map_err(|e| fail("could not create the folder", e))
}

/// Delete a folder. Its notes survive, with no folder.
#[tauri::command]
pub async fn folder_delete(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    notes::delete_folder(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not delete the folder", e))
}
