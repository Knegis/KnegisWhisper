//! Application commands, unlike plugin commands, need an explicit caller policy.
use serde::Serialize;
use tauri::{ipc::Invoke, AppHandle, Manager, Runtime};

/// Tauri event targets are listener-selected filters. Private payloads must only
/// enter the named native webview. Check its document origin at delivery time,
/// so a navigation between scheduling and evaluation cannot change the recipient.
pub fn deliver<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
    event: &'static str,
    payload: &impl Serialize,
) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(label) {
        let dev_origin = if cfg!(debug_assertions) {
            app.config()
                .build
                .dev_url
                .as_ref()
                .map(|url| url.origin().ascii_serialization())
        } else {
            None
        };
        let dev = serde_json::to_string(&dev_origin)?;
        let name = serde_json::to_string(event)?;
        let detail = serde_json::to_string(payload)?;
        window.eval(format!(
            "if ((location.protocol === 'tauri:' && location.host === 'localhost') || \
             location.origin === 'http://tauri.localhost' || location.origin === 'https://tauri.localhost' || \
             location.origin === {dev}) window.dispatchEvent(new CustomEvent({name}, {{detail:{detail}}}))"
        ))?;
    }
    Ok(())
}

fn allowed(label: &str, command: &str) -> bool {
    match label {
        "main" => true,
        "update" => matches!(
            command,
            "update_check_last" | "update_dismiss" | "update_open_release"
        ),
        "dictation-languages" => matches!(
            command,
            "dictation_route"
                | "sherpa_status"
                | "dictation_local_language"
                | "dictation_set_local_language"
                | "overlay_message"
        ),
        "overlay" => matches!(
            command,
            "dictation_state"
                | "overlay_toggle"
                | "overlay_preferences"
                | "overlay_drag"
                | "overlay_message"
        ),
        "meeting" => matches!(
            command,
            "meeting_status"
                | "meeting_change_language"
                | "meeting_panel_minimize"
                | "meeting_panel_register"
                | "meeting_indicator_ack"
                | "meeting_notes_flush_ack"
                | "meeting_notes_get"
                | "meeting_notes_stage"
                | "meeting_notes_update"
                | "meeting_notification_placement_save"
                | "meeting_accept_offer"
                | "meeting_stop"
                | "meeting_set_calendar"
                | "meeting_dismiss"
        ),
        _ => false,
    }
}

pub fn authorize<R: Runtime>(
    handler: impl Fn(Invoke<R>) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke<R>) -> bool + Send + Sync + 'static {
    move |invoke| {
        if allowed(
            invoke.message.webview_ref().label(),
            invoke.message.command(),
        ) {
            if let tauri::ipc::InvokeBody::Json(payload) = invoke.message.payload() {
                if !safe_record_ids(payload) {
                    invoke.resolver.reject("This record identifier cannot be represented exactly by the desktop interface.");
                    return true;
                }
            }
            handler(invoke)
        } else {
            invoke
                .resolver
                .reject("This action is unavailable in this window.");
            true
        }
    }
}

// Older imports can contain adjacent SQLite row IDs which become the same
// JavaScript Number. Reject those selectors before calling any record handler.
fn safe_record_ids(payload: &serde_json::Value) -> bool {
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    let Some(args) = payload.as_object() else {
        return true;
    };
    args.iter().all(|(name, value)| {
        let scalar = |v: &serde_json::Value| v.as_f64().is_none_or(|n| n.abs() <= MAX_SAFE);
        if name == "id" || name.ends_with("Id") || name.ends_with("_id") {
            scalar(value)
        } else if name == "ids" || name.ends_with("Ids") || name.ends_with("_ids") {
            value.as_array().is_none_or(|ids| ids.iter().all(scalar))
        } else {
            true
        }
    })
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn rounded_legacy_row_ids_cannot_select_another_record() {
        use serde_json::json;
        for id in [9_007_199_254_740_992i64, 9_007_199_254_740_993, i64::MAX] {
            assert!(!super::safe_record_ids(&json!({"id": id})));
            assert!(!super::safe_record_ids(&json!({"noteId": id})));
            assert!(!super::safe_record_ids(&json!({"noteIds": [1, id]})));
        }
        assert!(super::safe_record_ids(
            &json!({"id": 9_007_199_254_740_991i64})
        ));
        assert!(super::safe_record_ids(&json!({"modelId": "fixture-model"})));
    }

    #[test]
    fn only_the_dashboard_has_general_command_access() {
        for command in [
            "notes_get",
            "history_clear",
            "notes_delete_forever",
            "settings_set",
            "local_api_start",
            "meeting_delete_recording",
            "meeting_recoverable_recordings",
            "meeting_recover_recording",
            "known_voices_status",
            "known_voice_enroll",
            "known_voice_rename",
            "known_voice_delete",
            "local_llm_install",
            "dictation_toggle",
            "meeting_start",
        ] {
            assert!(allowed("main", command));
            for window in [
                "overlay",
                "meeting",
                "dictation-languages",
                "update",
                "other",
            ] {
                assert!(!allowed(window, command), "{window} {command}");
            }
        }
        for (window, command) in [
            ("meeting", "meeting_accept_offer"),
            ("meeting", "meeting_notes_update"),
            ("overlay", "overlay_toggle"),
            ("dictation-languages", "dictation_set_local_language"),
            ("update", "update_check_last"),
        ] {
            assert!(allowed(window, command));
            assert!(!allowed("other", command));
        }
    }
}
