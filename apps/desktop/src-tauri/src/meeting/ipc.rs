//! Adapt webview requests to the session, recovery and preferences interfaces.

use super::*;

/// Every meeting provider, with whether it can be used.
///
/// Credential-aware: a provider whose client exists but whose key is not stored
/// comes back as `NeedsCredential` rather than `Available`, so the screen offers
/// exactly what [`MeetingRuntime::start`] would accept. `contains` is asked, not
/// `get` -- knowing whether a key is there does not require reading it.
#[tauri::command]
pub async fn meeting_providers(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<Vec<kw_meeting_core::MeetingProviderSummary>, String> {
    let credentials = Arc::clone(&runtime.credentials);
    Ok(kw_meeting_core::listing_with_credentials(&|slot| {
        kw_security::KeyRef::new(slot).is_some_and(|key| credentials.contains(&key))
    }))
}

#[tauri::command]
pub async fn meeting_status(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<MeetingStatus, String> {
    Ok(runtime.status().await)
}

#[tauri::command]
pub async fn meeting_recoverable_recordings(
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<Vec<recovery::RecoverableRecording>, String> {
    runtime.recoverable_recordings().await
}

#[tauri::command]
pub async fn meeting_recover_recording(
    runtime: State<'_, Arc<MeetingRuntime>>,
    storage_key: String,
) -> Result<MeetingOutcome, String> {
    runtime.recover_recording(&storage_key).await
}

/// Confirm deletion of a single recoverable recording or the entire current list.
/// Older desktop callers can still supply one bare `storage_key`.
#[tauri::command]
pub async fn meeting_delete_recording(
    window: tauri::WebviewWindow,
    runtime: State<'_, Arc<MeetingRuntime>>,
    storage_key: Option<String>,
    storage_keys: Option<Vec<String>>,
) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};
    static CONFIRMATION: Mutex<()> = Mutex::const_new(());
    let _pending = CONFIRMATION
        .try_lock()
        .map_err(|_| "A recording deletion confirmation is already open.")?;
    let keys = match (storage_key, storage_keys) {
        (Some(key), None) => vec![key],
        (None, Some(keys)) => keys,
        _ => return Err("Choose a recording to delete.".into()),
    };
    recovery::delete_confirmed(
        &runtime.lifecycle,
        &runtime.db,
        &crate::recordings::recording_dir(),
        &keys,
        |question| async move {
            let (send, received) = oneshot::channel();
            window
                .dialog()
                .message(question)
                .parent(&window)
                .title("Delete recoverable recordings")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Delete".into(),
                    "Cancel".into(),
                ))
                .show(move |approved| {
                    let _ = send.send(approved);
                });
            received.await.unwrap_or(false)
        },
    )
    .await
}

/// Start recording a meeting, saved under `title` in `folder_id` (KNEG-365).
/// Both are optional: absent a typed title, a locally linked event can name
/// the meeting. The offer and local API share the same automatic resolution.
/// Whether its recording is deleted once saved is not the caller's to say:
/// `start` reads it from the setting (KNEG-409).
#[tauri::command]
pub async fn meeting_start(
    runtime: State<'_, Arc<MeetingRuntime>>,
    provider: String,
    system_audio: bool,
    title: Option<String>,
    folder_id: Option<i64>,
    calendar: Option<CalendarLinkChoice>,
) -> Result<Sources, String> {
    runtime
        .start(
            &provider,
            system_audio,
            MeetingPlan {
                title,
                folder_id,
                ..MeetingPlan::default()
            },
            calendar.unwrap_or_default(),
        )
        .await
}

/// Both meeting windows use the same command and re-read status on the emitted
/// event. Only a successfully written sidecar can become the visible live plan.
#[tauri::command]
pub async fn meeting_set_calendar(
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: String,
    choice: CalendarSetChoice,
) -> Result<(), String> {
    runtime.set_calendar(&session_id, choice).await
}

/// Auxiliary content may request confirmation for a real, still-pending offer.
/// It cannot choose a different provider or authorize capture on the user's behalf.
#[tauri::command]
pub async fn meeting_accept_offer(
    app: AppHandle,
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};
    static CONFIRMATION: Mutex<()> = Mutex::const_new(());
    let _pending = CONFIRMATION
        .try_lock()
        .map_err(|_| "A recording confirmation is already open.")?;
    let generation = {
        let watch = runtime.watch.lock().await;
        watch
            .watcher
            .offer_generation()
            .ok_or("There is no current meeting offer.")?
    };
    let provider = kw_storage::settings::get::<String>(runtime.db.pool(), PROVIDER_KEY)
        .await
        .map_err(|e| format!("Could not read the meeting provider: {e}"))?
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| "local".into());
    let (send, received) = oneshot::channel();
    app.dialog()
        .message(format!(
            "Record microphone and available system audio using {provider}?"
        ))
        .title("Start meeting recording")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Record".into(),
            "Cancel".into(),
        ))
        .show(move |answer| {
            let _ = send.send(answer);
        });
    if received.await.unwrap_or(false) {
        runtime
            .start_authorized(
                &provider,
                true,
                MeetingPlan::default(),
                CalendarLinkChoice::default(),
                Some(generation),
                None,
            )
            .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn meeting_stop(
    window: tauri::WebviewWindow,
    runtime: State<'_, Arc<MeetingRuntime>>,
    panel: State<'_, indicator::Panel>,
    document_id: Option<String>,
    session_id: Option<String>,
    last_edit: Option<(u64, String)>,
) -> Result<MeetingOutcome, String> {
    if window.label() == crate::meeting_window::LABEL {
        panel.check(window.label(), document_id.as_deref().unwrap_or_default())?;
    }
    let edit = last_edit.filter(|_| window.label() == crate::meeting_window::LABEL);
    runtime.inner().stop_session(session_id, edit).await
}

/// Whether there are meeting notes to open: only while a meeting is being
/// recorded, when the meeting window is the recording indicator and holds the
/// notes editor. Not while it finishes, when the notes have been handed to the
/// note being made.
const fn notes_can_open(state: MeetingState) -> bool {
    matches!(
        state,
        MeetingState::Recording | MeetingState::RecordingWithoutTranscript | MeetingState::Stalled
    )
}

/// Take notes, from the main window (KNEG-369): bring the meeting window
/// forward on its notes.
///
/// Notes stay typed in one place, the meeting window, so no second editor
/// races the first over one draft. Of the two designs KNEG-369 named, this is
/// the smaller, chosen on 2026-12-05 when the owner asked for it to be built.
#[tauri::command]
pub async fn meeting_notes_focus(
    app: AppHandle,
    runtime: State<'_, Arc<MeetingRuntime>>,
) -> Result<(), String> {
    if !notes_can_open(runtime.state().await) {
        return Err("No meeting is being recorded, so there are no meeting notes to open.".into());
    }
    crate::meeting_window::focus_notes(&app)
}

#[tauri::command]
pub async fn meeting_cancel(
    runtime: State<'_, Arc<MeetingRuntime>>,
    session_id: String,
) -> Result<(), String> {
    runtime.inner().cancel_session(Some(session_id)).await
}

#[cfg(test)]
mod notes_focus_tests {
    use super::*;

    #[test]
    fn notes_open_only_while_a_meeting_is_recorded() {
        assert!(notes_can_open(MeetingState::Recording));
        assert!(notes_can_open(MeetingState::RecordingWithoutTranscript));
        assert!(notes_can_open(MeetingState::Stalled));
        assert!(!notes_can_open(MeetingState::Idle));
        assert!(!notes_can_open(MeetingState::Finishing));
    }
}

/// Turn away an offer to record, without recording.
#[tauri::command]
pub async fn meeting_dismiss(runtime: State<'_, Arc<MeetingRuntime>>) -> Result<(), String> {
    runtime.dismiss().await;
    Ok(())
}

/// Whether a detected meeting offers to record.
#[tauri::command]
pub async fn meeting_set_prompt(
    state: State<'_, crate::state::AppState>,
    enabled: bool,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), PROMPT_KEY, &enabled)
        .await
        .map_err(|e| format!("could not save the setting: {e}"))
}

/// The user's own process names, for `meeting-detect:generic`.
#[tauri::command]
pub async fn meeting_detect_lists(
    state: State<'_, crate::state::AppState>,
) -> Result<Lists, String> {
    kw_storage::settings::get_or(state.db().pool(), LISTS_KEY, Lists::default())
        .await
        .map_err(|e| format!("could not read the detection lists: {e}"))
}

#[tauri::command]
pub async fn meeting_set_detect_lists(
    state: State<'_, crate::state::AppState>,
    lists: Lists,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), LISTS_KEY, &lists)
        .await
        .map_err(|e| format!("could not save the detection lists: {e}"))
}

/// The language to give the provider, or the empty string for automatic
/// detection where the provider supports it.
#[tauri::command]
pub async fn meeting_language(state: State<'_, crate::state::AppState>) -> Result<String, String> {
    kw_storage::settings::get_or(state.db().pool(), LANGUAGE_KEY, String::new())
        .await
        .map_err(|e| format!("could not read the language setting: {e}"))
}

#[tauri::command]
pub async fn meeting_set_language(
    state: State<'_, crate::state::AppState>,
    language: String,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), LANGUAGE_KEY, &language)
        .await
        .map_err(|e| format!("could not save the language setting: {e}"))
}

/// The provider last chosen on Settings > Meetings, or `None` before anybody
/// has.
///
/// The dashboard seeds its selection from this key. An accepted detection
/// offer reads the same saved choice inside the native recording command.
#[tauri::command]
pub async fn meeting_provider(
    state: State<'_, crate::state::AppState>,
) -> Result<Option<String>, String> {
    let saved: Option<String> = kw_storage::settings::get(state.db().pool(), PROVIDER_KEY)
        .await
        .map_err(|e| format!("could not read the provider setting: {e}"))?;
    Ok(saved.filter(|id| !id.trim().is_empty()))
}

/// Remember `provider` as the chosen one.
///
/// Refuses an id this build has no client for, with the same sentence `start`
/// would give, so the setting can never hold a provider that cannot be
/// started. A provider that is unusable right now (no model server running,
/// no key stored) is still accepted: that is a state of the machine, not of
/// the choice, and the screen says so instead of forgetting it.
#[tauri::command]
pub async fn meeting_set_provider(
    state: State<'_, crate::state::AppState>,
    provider: String,
) -> Result<(), String> {
    config::resolve_client(&provider)?;
    let policy = state.policy().processing();
    let _change = policy.change().map_err(|e| e.to_string())?;
    policy
        .ensure(crate::processing::meeting_on_device(&provider))
        .map_err(|e| e.to_string())?;
    kw_storage::settings::set(state.db().pool(), PROVIDER_KEY, &provider)
        .await
        .map_err(|e| format!("could not save the provider setting: {e}"))
}

/// The Whisper model chosen for meetings on the `local` provider, or `None` for
/// Automatic.
#[tauri::command]
pub async fn meeting_local_model(
    state: State<'_, crate::state::AppState>,
) -> Result<Option<String>, String> {
    let saved: Option<String> = kw_storage::settings::get(state.db().pool(), MEETING_MODEL_KEY)
        .await
        .map_err(|e| format!("could not read the meeting model setting: {e}"))?;
    Ok(saved.filter(|id| !id.trim().is_empty()))
}

/// Remember `model` for meetings on the `local` provider, or Automatic for
/// `None`. Takes effect at the next Start.
///
/// Refuses a model this build doesn't know, so the setting can't hold one that
/// could never start. One that isn't installed is accepted, as an unusable
/// provider is: that's a state of the machine, and the Meetings page says so
/// before Start.
#[tauri::command]
pub async fn meeting_set_local_model(
    state: State<'_, crate::state::AppState>,
    model: Option<String>,
) -> Result<(), String> {
    let model = model.unwrap_or_default();
    if !model.is_empty() {
        let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;
        if !registry.local_asr.whisper.iter().any(|m| m.id == model) {
            return Err(format!("{model:?} is not a model this build knows about"));
        }
    }
    kw_storage::settings::set(state.db().pool(), MEETING_MODEL_KEY, &model)
        .await
        .map_err(|e| format!("could not save the meeting model setting: {e}"))
}

/// Whether each meeting's recording is deleted once its transcript is saved
/// (KNEG-409). Off until somebody turns it on.
#[tauri::command]
pub async fn meeting_delete_recordings(
    state: State<'_, crate::state::AppState>,
) -> Result<bool, String> {
    delete_recordings(state.db()).await
}

/// Delete each meeting's recording once its transcript is saved, or stop. A
/// meeting already recording keeps the choice it started with.
#[tauri::command]
pub async fn meeting_set_delete_recordings(
    state: State<'_, crate::state::AppState>,
    enabled: bool,
) -> Result<(), String> {
    kw_storage::settings::set(state.db().pool(), DELETE_RECORDINGS_KEY, &enabled)
        .await
        .map_err(|e| format!("could not save the recordings setting: {e}"))
}

/// Terms to bias recognition towards. How many a provider actually uses
/// depends on its cap -- see [`meeting_review_config`].
#[tauri::command]
pub async fn meeting_keyterms(
    state: State<'_, crate::state::AppState>,
) -> Result<Vec<String>, String> {
    kw_storage::dictionary::words(state.db().pool())
        .await
        .map_err(|e| format!("could not read the keyterms: {e}"))
}

#[tauri::command]
pub async fn meeting_set_keyterms(
    state: State<'_, crate::state::AppState>,
    keyterms: Vec<String>,
) -> Result<(), String> {
    kw_storage::dictionary::replace(state.db().pool(), &keyterms)
        .await
        .map_err(|e| format!("could not save the keyterms: {e}"))
}

/// Preview what `provider` will actually do with `language` and `keyterms`,
/// without saving anything or starting a meeting.
///
/// Takes the draft values directly rather than reading the settings, so the
/// screen can show a warning as someone edits a field, before they save it.
/// [`kw_meeting_core::validate`] does the arithmetic; this only carries its
/// answer across the wire.
#[tauri::command]
pub async fn meeting_review_config(
    provider: String,
    language: String,
    keyterms: Vec<String>,
) -> Result<kw_meeting_core::ConfigReview, String> {
    let config = draft_config(&provider, &language, &keyterms)?;
    kw_meeting_core::validate(&config).map_err(|e| e.to_string())
}
