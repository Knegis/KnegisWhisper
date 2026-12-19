//! Real shortcut recorder and native capture lease, with synthetic DOM
//! input and an empty binding list. Never claim or send OS shortcuts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::sync::{Arc, Mutex};
use tauri::State;

#[derive(Clone, Default)]
struct ResultSlot(Arc<Mutex<Option<String>>>);

#[tauri::command]
fn shortcut_result(app: tauri::AppHandle, result: State<'_, ResultSlot>, value: String) {
    let value = if crate::shortcuts::capture_active(&app) {
        "Capture remained paused".to_owned()
    } else {
        value
    };
    *result.0.lock().unwrap() = Some(value);
    app.exit(0);
}

#[test]
#[ignore = "Runs the offscreen Windows shortcut recorder with tools/ci/native-windows.mjs"]
fn native_shortcut_recorder() {
    let directory = tempfile::tempdir().unwrap();
    let state = tauri::async_runtime::block_on(async {
        let state = crate::AppState::in_memory().await.unwrap();
        for action in kw_platform::hotkey::ALL_ACTIONS {
            kw_storage::settings::set(state.db().pool(), &action.settings_key(), &"")
                .await
                .unwrap();
        }
        let bindings = crate::commands::load_bindings(&state).await.unwrap();
        assert!(bindings
            .iter()
            .all(|binding| binding.accelerators.is_empty()));
        state
    });
    let mut context = tauri::generate_context!();
    let url = std::env::var("KW_PROGRESS_NATIVE_URL")
        .unwrap()
        .parse::<tauri::Url>()
        .unwrap();
    assert_eq!(url.scheme(), "http");
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    context.config_mut().build.dev_url = Some(url);
    let main = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|w| w.label == "main")
        .unwrap();
    // Capture requires a visible settings window. Keep this one outside the
    // desktop and non-activating so real user input cannot go to the fixture.
    main.create = true;
    main.center = false;
    main.x = Some(-32000.);
    main.y = Some(-32000.);
    main.focus = false;
    main.focusable = false;
    main.skip_taskbar = true;
    main.visible = true;
    main.data_directory = Some(directory.path().join("browser"));
    let result = ResultSlot::default();
    let app = tauri::Builder::default()
        .any_thread()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(state)
        .manage(result.clone())
        .manage(Arc::new(crate::shortcuts::Hooks::new(false)))
        .invoke_handler(tauri::generate_handler![
            shortcut_result,
            crate::shortcuts::hotkey_capture_start,
            crate::shortcuts::hotkey_capture_end,
        ])
        .on_page_load(|window, payload| {
            if window.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
            {
                window
                    .eval(
                        r#"
                    import('/src/lib/ipc.ts').then(module => module.recordShortcut())
                      .catch(error => String(error))
                      .then(value => window.__TAURI_INTERNALS__.invoke('shortcut_result', {value}));
                "#,
                    )
                    .unwrap();
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(30));
                handle.exit(1);
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    app.run_return(|_, _| {});
    assert_eq!(result.0.lock().unwrap().as_deref(), Some("Control+Shift+K"));
}
