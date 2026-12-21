//! Real, hidden WebView2 windows using packaged-origin fixture assets and memory-only state.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::{Assets, Manager, Wry};

pub(crate) struct Page;
impl Assets<Wry> for Page {
    fn get(&self, _: &AssetKey) -> Option<Cow<'_, [u8]>> {
        Some(Cow::Borrowed(
            b"<!doctype html><html><head><title>fixture</title></head><body></body></html>",
        ))
    }
    fn iter(&self) -> Box<AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }
    fn csp_hashes(&self, _: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

#[test]
#[ignore = "Runs five hidden native Windows WebView2 windows"]
fn window_ipc_native_commands_private_events_and_playback() {
    const WINDOWS: [&str; 5] = [
        "main",
        "meeting",
        "overlay",
        "update",
        "dictation-languages",
    ];
    let temp = tempfile::tempdir().unwrap();
    let mut context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    let _profile_guard = {
        const CHILD: &str = "KW_TEST_NATIVE_WINDOW_PROFILE";
        if std::env::var_os(CHILD).is_none() {
            let browser = temp.path().join("webview");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "window_ipc_native_test::window_ipc_native_commands_private_events_and_playback", "--ignored"])
                .env(CHILD, "1")
                .env("KW_AUTOMATION_PROFILE", temp.path().join("data"))
                .env("WEBVIEW2_USER_DATA_FOLDER", &browser)
                .env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--remote-debugging-address=127.0.0.1 --remote-debugging-port=0")
                .env_remove("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER")
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                browser.join("EBWebView/Default").is_dir(),
                "WebView2 used the protected launcher override"
            );
            return;
        }
        crate::development_profile::prepare(&context.config().identifier)
            .unwrap()
            .expect("hold the real native profile guard during WebView2 use")
    };
    // A separate fixture fallback keeps the ordinary browser profile out of the test
    // even if a future WebView2 runtime ignores the launcher's override.
    let profile = temp.path().join("fallback");
    let state = tauri::async_runtime::block_on(crate::AppState::in_memory())
        .unwrap()
        .with_recording_directory(temp.path().to_owned());
    let note = tauri::async_runtime::block_on(async {
        let pool = state.db().pool();
        let note = kw_notes_core::notes::create(pool, &kw_notes_core::NewNote::default())
            .await
            .unwrap();
        kw_notes_core::recordings::attach(pool, note, "synthetic.wav", Some(1.0), None)
            .await
            .unwrap();
        note
    });
    std::fs::write(
        temp.path().join("synthetic.wav"),
        kw_audio_core::wav::encode_wav(&vec![0.; 16000], 16000),
    )
    .unwrap();
    context.config_mut().build.dev_url = None;
    context.config_mut().app.windows.clear();
    context.set_assets(Box::new(Page));
    let (send, receive) = mpsc::channel();
    let result = Arc::new(Mutex::new(None));
    let observed = result.clone();
    let app = tauri::Builder::default().any_thread()
        .manage(state)
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![crate::commands::settings_get]))
        .register_asynchronous_uri_scheme_protocol(crate::recordings::SCHEME, crate::recordings::serve)
        .setup(move |app| {
            for builder in [
                tauri::WebviewWindowBuilder::new(app, "main", Default::default()),
                tauri::WebviewWindowBuilder::new(app, "meeting", Default::default()),
                tauri::WebviewWindowBuilder::new(app, "overlay", Default::default()),
                tauri::WebviewWindowBuilder::new(app, "update", Default::default()),
                tauri::WebviewWindowBuilder::new(app, "dictation-languages", Default::default()),
            ] {
                let send = send.clone();
                builder.disable_drag_drop_handler()
                    .visible(false)
                    .data_directory(profile.clone())
                    .on_document_title_changed(move |window, title| {
                        if title.starts_with("fixture-") { let _ = send.send((window.label().to_owned(), title)); }
                    })
                    .on_page_load(move |window, payload| {
                        if !matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) { return; }
                        let label = window.label();
                        let script = format!(r#"(async () => {{
                            window.privateMessages = [];
                            window.addEventListener('fixture-private', event => window.privateMessages.push(event.detail));
                            const ipc = window.__TAURI_INTERNALS__;
                            const permits = async (command, args) => {{
                                try {{ await ipc.invoke(command, args); return true; }} catch {{ return false; }}
                            }};
                            const allowed = await permits('settings_get', {{key:'appearance.theme'}});
                            const canReadWindow = await permits('plugin:window|is_visible', {{label:'{label}'}});
                            const canListen = await permits('plugin:event|listen', {{
                                event:'fixture-private', target:{{kind:'Any'}},
                                handler:ipc.transformCallback(() => window.privateMessages.push('bus')),
                            }});
                            const audio = document.createElement('audio');
                            document.body.append(audio);
                            const readable = await new Promise(resolve => {{
                                audio.onloadedmetadata = () => resolve(true);
                                audio.onerror = () => resolve(false);
                                audio.preload = 'metadata';
                                audio.src = 'http://recording.localhost/{note}';
                            }});
                            document.title = `fixture-ready-${{allowed}}-${{readable}}-${{canReadWindow}}-${{canListen}}`;
                        }})()"#);
                        window.eval(script).unwrap();
                    })
                    .build()?;
            }
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let collect = || -> Result<BTreeMap<String, String>, String> {
                    let mut seen = BTreeMap::new();
                    while seen.len() < WINDOWS.len() {
                        let (label, title) = receive.recv_timeout(Duration::from_secs(15)).map_err(|e| format!("{e}, received {seen:?}"))?;
                        seen.insert(label, title);
                    }
                    Ok(seen)
                };
                let proof = (|| -> Result<(), String> {
                    let initial = collect()?;
                    #[cfg(debug_assertions)]
                    {
                        let data = std::path::PathBuf::from(std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").unwrap());
                        // DIAGNOSTIC, throwaway branch only.
                        {
                            let port_path = data.join("EBWebView/DevToolsActivePort");
                            let started = std::time::Instant::now();
                            let mut appeared = None;
                            while started.elapsed() < Duration::from_secs(10) {
                                if port_path.exists() {
                                    appeared = Some(started.elapsed());
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(100));
                            }
                            eprintln!("DIAG env WEBVIEW2_USER_DATA_FOLDER = {data:?}");
                            eprintln!("DIAG env WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = {:?}", std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"));
                            eprintln!("DIAG port file appeared after {appeared:?}");
                            for dir in [data.clone(), data.join("EBWebView"), profile.clone(), profile.join("EBWebView")] {
                                let names: Vec<String> = match std::fs::read_dir(&dir) {
                                    Ok(entries) => entries.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
                                    Err(e) => vec![format!("<{e}>")],
                                };
                                eprintln!("DIAG listing {dir:?}: {names:?}");
                            }
                            let listing = std::process::Command::new("powershell")
                                .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -notmatch '--type=' } | ForEach-Object { $_.ProcessId.ToString() + ' ' + $_.CommandLine }"])
                                .output();
                            match listing {
                                Ok(out) => eprintln!("DIAG browser processes:\n{}", String::from_utf8_lossy(&out.stdout)),
                                Err(e) => eprintln!("DIAG process listing failed: {e}"),
                            }
                        }
                        let port_file = std::fs::read_to_string(data.join("EBWebView/DevToolsActivePort")).map_err(|e| e.to_string())?;
                        if port_file.lines().next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(0) == 0 {
                            return Err("the hidden development browser did not allocate its debugger port".into());
                        }
                    }
                    for label in WINDOWS {
                        let expected = match label {
                            "main" => "fixture-ready-true-true-true-true",
                            "overlay" => "fixture-ready-false-false-true-true",
                            _ => "fixture-ready-false-false-false-true",
                        };
                        if initial.get(label).map(String::as_str) != Some(expected) { return Err(format!("{label}: {initial:?}")); }
                    }
                    for label in ["main", "meeting"] {
                        crate::window_ipc::deliver(&handle, label, "fixture-private", &"synthetic").map_err(|e| e.to_string())?;
                    }
                    for label in WINDOWS {
                        handle.get_webview_window(label).unwrap().eval("document.title='fixture-received-'+window.privateMessages.join('')").map_err(|e| e.to_string())?;
                    }
                    let events = collect()?;
                    for label in WINDOWS {
                        let expected = if matches!(label, "main" | "meeting") { "fixture-received-synthetic" } else { "fixture-received-" };
                        if events.get(label).map(String::as_str) != Some(expected) { return Err(format!("{label}: {events:?}")); }
                    }
                    Ok(())
                })();
                *observed.lock().unwrap() = Some(proof);
                handle.exit(0);
            });
            Ok(())
        })
        .build(context).unwrap();
    app.run_return(|_, _| {});
    assert_eq!(result.lock().unwrap().take(), Some(Ok(())));
}
