//! Onboarding state, dictation history and its retention preferences.

use super::*;

/// Whether the setup guide on Dictation is still to be shown (KNEG-329).
///
/// Shown until it is dismissed or finished, and never to a profile where a
/// dictation has worked: somebody with text in their history has found their
/// way, and a guide appearing over a working setup after an update would be
/// noise. A failed or empty first try is a history row too, and it is the
/// moment the guide is most needed, so it does not count. A profile whose
/// history is switched off sees it until it is closed.
#[tauri::command]
pub async fn setup_guide_pending(state: State<'_, AppState>) -> CmdResult<bool> {
    let pool = state.db().pool();
    let dismissed: bool = settings::get_or(pool, "setup.guideDismissed", false)
        .await
        .map_err(|e| fail("could not read the setup guide's state", e))?;
    if dismissed {
        return Ok(false);
    }
    let worked = transcriptions::any_with_text(pool)
        .await
        .map_err(|e| fail("could not read history", e))?;
    Ok(!worked)
}

/// The setup guide was finished or skipped; it is not shown again.
#[tauri::command]
pub async fn setup_guide_dismiss(state: State<'_, AppState>) -> CmdResult<()> {
    settings::set(state.db().pool(), "setup.guideDismissed", &true)
        .await
        .map_err(|e| fail("could not save that the setup guide was closed", e))
}

/// Recent dictation history, newest first.
#[tauri::command]
pub async fn history(
    state: State<'_, AppState>,
    limit: Option<i64>,
    after: Option<i64>,
) -> CmdResult<Vec<transcriptions::Transcription>> {
    transcriptions::recent(state.db().pool(), limit.unwrap_or(50), after)
        .await
        .map_err(|e| fail("could not read history", e))
}

/// Delete one history entry.
#[tauri::command]
pub async fn history_delete(state: State<'_, AppState>, id: i64) -> CmdResult<bool> {
    transcriptions::delete(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not delete the entry", e))
}

/// Delete all history. Returns how many entries were removed.
#[tauri::command]
pub async fn history_clear(state: State<'_, AppState>) -> CmdResult<u64> {
    transcriptions::clear(state.db().pool())
        .await
        .map_err(|e| fail("could not clear history", e))
}

/// Whether dictation history is being written at all.
///
/// Read from settings rather than from the running session, for the same reason
/// as `history_keep_raw_text` below: `DbHistory::enabled` reads it per
/// dictation, so there is no cached copy that could disagree with the stored
/// one. The default here is `true` because the default there is `true` -- two
/// defaults for one key is how a screen comes to report the opposite of what the
/// sink is doing.
#[tauri::command]
pub async fn history_enabled(state: State<'_, AppState>) -> CmdResult<bool> {
    crate::dictation::read_history_enabled(state.db()).await
}

/// Start, or stop, writing dictation history.
///
/// Stopping is not deleting. Rows already written stay exactly where they are;
/// `history_clear` above is the only thing that removes them. The two controls
/// sit next to each other on the Dictation screen and sound alike, so the screen
/// spells the difference out rather than leaving it to be found out.
///
/// Takes effect on the next dictation, not after a relaunch: the sink reads the
/// setting each time it is about to write a row.
#[tauri::command]
pub async fn history_set_enabled(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    kw_storage::settings::set(
        state.db().pool(),
        crate::dictation::HISTORY_ENABLED_KEY,
        &enabled,
    )
    .await
    .map_err(|e| fail("could not save the setting", e))
}

/// Whether the pre-cleanup transcript is kept alongside the cleaned one.
///
/// Read from settings rather than from the running session, because
/// `DbHistory::keep_raw_text` reads it per dictation and there is no cached copy
/// that could disagree with the stored one.
#[tauri::command]
pub async fn history_keep_raw_text(state: State<'_, AppState>) -> CmdResult<bool> {
    Ok(kw_storage::settings::get_or(
        state.db().pool(),
        crate::dictation::KEEP_RAW_TEXT_KEY,
        false,
    )
    .await
    .unwrap_or(false))
}

/// Keep, or stop keeping, the pre-cleanup transcript.
///
/// Takes effect on the next dictation, not after a relaunch: the sink reads the
/// setting each time it writes a row.
#[tauri::command]
pub async fn history_set_keep_raw_text(state: State<'_, AppState>, enabled: bool) -> CmdResult<()> {
    kw_storage::settings::set(
        state.db().pool(),
        crate::dictation::KEEP_RAW_TEXT_KEY,
        &enabled,
    )
    .await
    .map_err(|e| fail("could not save the setting", e))
}
