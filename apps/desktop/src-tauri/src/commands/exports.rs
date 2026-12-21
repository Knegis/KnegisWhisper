//! Render transcript formats and publish through the selected output grant.

use super::*;

/// A rendered transcript, ready to preview or write.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ExportedTranscript {
    pub format: transcript::Format,
    /// A suggested filename, including the extension.
    pub filename: String,
    pub content: String,
    /// How many segments the transcript held. Zero is a legitimate answer for a
    /// note that was typed rather than recorded, and the UI should be able to
    /// say so rather than showing an export that looks empty for no reason.
    pub segment_count: usize,
}

/// Turn a note title into a filename stem.
///
/// Everything outside `[A-Za-z0-9]` becomes a hyphen, because the export is
/// written to a path the user picked on a filesystem we know nothing about, and
/// a title is free text that can hold separators, colons, and newlines.
#[cfg(test)]
pub(super) fn export_filename(title: &str, format: transcript::Format) -> String {
    kw_notes_core::document::filename(title, format.extension())
}

/// The Transcript tab's rename writes these names (KNEG-318). An unnamed
/// speaker still falls through to the segment's placeholder or capture source.
async fn transcript_mappings(
    db: &kw_storage::Db,
    id: i64,
) -> CmdResult<std::collections::BTreeMap<String, String>> {
    speakers::mappings(db.pool(), id)
        .await
        .map_err(|e| fail("could not read the note's speaker names", e))
}

/// Load one note's transcript as playable, unmerged rows.
#[tauri::command]
pub async fn note_transcript_rows(
    state: State<'_, AppState>,
    id: i64,
    continuation: Option<String>,
) -> CmdResult<kw_notes_core::transcript_page::TranscriptPage> {
    state
        .transcript_pages
        .lock()
        .await
        .read(state.db().pool(), id, continuation)
        .await
        .map_err(String::from)
}

/// Load a note and render its transcript.
pub(super) async fn render_export(
    state: &AppState,
    id: i64,
    format: transcript::Format,
) -> CmdResult<ExportedTranscript> {
    let note = notes::get(state.db().pool(), id)
        .await
        .map_err(|e| fail("could not read the note", e))?
        .ok_or_else(|| "there is no note with that id".to_owned())?;

    let mappings = transcript_mappings(state.db(), id).await?;
    let document = kw_notes_core::document::render(&note, format, true, &mappings)
        .map_err(|e| fail("the note's transcript is not a list of segments", e))?;

    Ok(ExportedTranscript {
        format,
        filename: document.filename,
        content: document.content,
        segment_count: document.segment_count,
    })
}

/// Render a note's transcript without writing anything.
#[tauri::command]
pub async fn note_export(
    state: State<'_, AppState>,
    id: i64,
    format: transcript::Format,
) -> CmdResult<ExportedTranscript> {
    render_export(&state, id, format).await
}

/// Render a note's transcript and write it to a file the user picks.
///
/// Returns the path written, or `None` if the user cancelled.
///
/// **The save dialog is opened from Rust, not from the renderer.** The frontend
/// never sees or supplies a path, so there is no path to traverse — which is
/// why this needs no filesystem or dialog capability in
/// `capabilities/default.json`. `docs/SECURITY.md` names path traversal through
/// export as a threat; this is the shape that answers it.
#[tauri::command]
pub async fn note_export_to_file(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    format: transcript::Format,
) -> CmdResult<Option<String>> {
    // Rendered before the dialog opens, so a note that cannot be exported says
    // so instead of asking the user where to put nothing.
    let exported = render_export(&state, id, format).await?;
    save_text_export(
        &app,
        "Export transcript",
        &exported.filename,
        &format.extension().to_uppercase(),
        format.extension(),
        exported.content,
    )
    .await
}

pub(crate) async fn save_text_export(
    app: &AppHandle,
    title: &str,
    filename: &str,
    filter_label: &str,
    extension: &str,
    content: String,
) -> CmdResult<Option<String>> {
    use kw_security::private_export::SelectedDestination;
    use tauri::Manager as _;
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons, MessageDialogKind};
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(title)
        .set_file_name(filename)
        .add_filter(filter_label, &[extension])
        .save_file(move |chosen| {
            let observed = chosen
                .map(|file| {
                    let path = file
                        .into_path()
                        .map_err(|error| fail("could not resolve the chosen path", error))?;
                    SelectedDestination::capture(path).map_err(|error| {
                        fail("could not inspect the chosen export destination", error)
                    })
                })
                .transpose();
            let _ = tx.send(observed);
        });
    let Some(chosen) = rx
        .await
        .map_err(|e| fail("the save dialog closed unexpectedly", e))??
    else {
        return Ok(None);
    };
    publish_selected_export(chosen, content, |path, bytes| async move {
        let (send, received) = tokio::sync::oneshot::channel();
        let mut prompt = app
            .dialog()
            .message(format!(
                "Replace this existing {bytes}-byte file with the export?\n\n{}",
                path.escape_debug()
            ))
            .title("Replace exported file")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Replace".into(),
                "Cancel".into(),
            ));
        if let Some(main) = app.get_webview_window("main") {
            prompt = prompt.parent(&main);
        }
        prompt.show(move |answer| {
            let _ = send.send(answer);
        });
        received.await.unwrap_or(false)
    })
    .await
}

pub(super) async fn publish_selected_export<F: std::future::Future<Output = bool>>(
    chosen: kw_security::private_export::SelectedDestination,
    content: String,
    confirm: impl FnOnce(String, u64) -> F,
) -> CmdResult<Option<String>> {
    let path = chosen.path().display().to_string();
    let mut approved = false;
    if let Some(bytes) = chosen.existing_bytes() {
        approved = confirm(path.clone(), bytes).await;
        if !approved {
            return Ok(None);
        }
    }
    tokio::task::spawn_blocking(move || {
        chosen
            .publish(content.as_bytes(), approved)
            .map_err(|e| fail("could not write the export", e))?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| fail("export task failed", e))?
}
