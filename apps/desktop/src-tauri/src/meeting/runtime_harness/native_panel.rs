//! Windows window/permit integration. The real recorder, watchdog, IPC and
//! save paths run against a test webview, scripted audio and a fake provider.
use super::*;
use crate::{meeting::indicator, meeting_window};
use tauri::Manager as _;

const CASE: &str =
    "meeting::runtime_harness::native_panel::movement_and_minimize_preserve_the_recording";

// WebView2 can suspend animation frames while minimized. The page only
// acknowledges after a frame, and uses the same IPC as the React button.
const PAGE: &str = r#"
  document.body.innerHTML = '<strong>Recording test · synthetic audio</strong> <button>Minimize</button>';
  const call = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args);
  window.addEventListener("meeting-indicator-request", e => {
    const { documentId, sessionId } = e.detail;
    document.querySelector("button").onclick = () => call("meeting_panel_minimize", { documentId, sessionId })
      .catch(error => document.title = "Minimize failed " + error);
    requestAnimationFrame(() => requestAnimationFrame(() =>
      call("meeting_indicator_ack", e.detail).catch(() => {})));
  });
"#;

#[test]
#[ignore = "Opens one temporary Windows WebView2 meeting window with synthetic audio"]
fn movement_and_minimize_preserve_the_recording() {
    const CHILD: &str = "KW_PANEL_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempfile::tempdir().unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CASE, "--ignored", "--nocapture"])
            .env(CHILD, "1")
            .env("KW_AUTOMATION_PROFILE", temp.path().join("data"))
            .env("WEBVIEW2_USER_DATA_FOLDER", temp.path().join("webview"))
            .env_remove("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
            .env_remove("WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let mut context = tauri::generate_context!();
    let _guard = crate::development_profile::prepare(&context.config().identifier)
        .unwrap()
        .expect("disposable test profile");
    context.config_mut().build.dev_url = None;
    context.config_mut().app.windows.clear();
    context.set_assets(Box::new(crate::window_ipc_native_test::Page));
    let state = tauri::async_runtime::block_on(crate::AppState::in_memory()).unwrap();
    let (send, receive) = sync_mpsc::channel();
    let app = tauri::Builder::default()
        .any_thread()
        .manage(state)
        .manage(indicator::Panel::default())
        .invoke_handler(crate::window_ipc::authorize(tauri::generate_handler![
            indicator::meeting_indicator_ack,
            indicator::meeting_panel_minimize
        ]))
        .on_window_event(indicator::on_window_event)
        .on_page_load(|window, event| {
            if matches!(event.event(), tauri::webview::PageLoadEvent::Finished) {
                window.eval(PAGE).unwrap();
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            meeting_window::initialize(&handle);
            let window = meeting_window::create(&handle)?;
            meeting_window::show(&handle, meeting_window::Mode::Panel);
            meeting_window::set_activatable(&handle, true);
            std::thread::spawn(move || {
                let proof = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    tauri::async_runtime::block_on(async {
                        tokio::time::timeout(Duration::from_secs(30), run(&handle, &window))
                            .await
                            .expect("driver timeout");
                    });
                }));
                let _ = send.send(proof);
                handle.exit(0);
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    app.run_return(|_, event| {
        // The case ends by closing its only window. Only the driver ends the app.
        if let tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
        }
    });
    if let Err(panic) = receive.recv().unwrap() {
        std::panic::resume_unwind(panic);
    }
}

/// What Windows sends a window when Alt+F4 is pressed in it.
fn press_alt_f4(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_CLOSE, WM_SYSCOMMAND};
    let handle = HWND(window.hwnd().unwrap().0);
    // SAFETY: a message to a live window this test owns, with no pointers in it.
    unsafe { PostMessageW(handle, WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)) }.unwrap();
}

async fn run(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    let h = Harness::new().await;
    h.rig.native_panel.set(app.clone()).unwrap();
    h.rig.edit(|script| {
        script.finals = vec![
            (1, "before"),
            (2, "moved"),
            (3, "minimized"),
            (4, "restored"),
        ]
    });
    h.start(false).await.unwrap();
    h.type_notes("Native fixture notes").await;
    h.drain(1).await;

    // A meeting keeps its window (KNEG-641). The same message closes it at the
    // end of this case, so its being ignored here is the refusal.
    press_alt_f4(window);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        app.get_webview_window(meeting_window::LABEL).is_some(),
        "Alt+F4 closed the meeting window while recording"
    );
    assert!(window.is_visible().unwrap());
    assert_eq!(h.runtime.state().await, MeetingState::Recording);

    // Move the header past the top of the desktop and wait through a pulse.
    let mut at = window.outer_position().unwrap();
    let top = window
        .available_monitors()
        .unwrap()
        .iter()
        .map(|m| m.position().y)
        .min()
        .unwrap();
    at.y = top - 24;
    window.set_position(at).unwrap();
    tokio::time::sleep(Duration::from_millis(1400)).await;
    assert!(
        window.outer_position().unwrap().y >= top,
        "off-screen header was not recovered"
    );
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    // Keep changing position across multiple challenges, including the
    // gap between a request and the renderer's two animation frames.
    for step in 0..120 {
        at.y = top - 15 - step % 10;
        window.set_position(at).unwrap();
        tokio::time::sleep(Duration::from_millis(16)).await;
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(
        h.runtime.state().await,
        MeetingState::Recording,
        "moving across a watchdog pulse stopped capture"
    );
    assert!(window.outer_position().unwrap().y >= top);
    h.drain(1).await;

    window
        .eval("document.querySelector('button').click()")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(950)).await;
    assert!(
        window.is_minimized().unwrap(),
        "{}",
        window.title().unwrap()
    );
    h.rig.edit(|script| script.mic_level = -0.5);
    h.drain(1).await;
    h.rig
        .until("live text while minimized", |steps| {
            steps.contains(&Step::Transcript("minimized".into()))
        })
        .await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(window.is_minimized().unwrap());
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    meeting_window::focus_notes(app).unwrap();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(!window.is_minimized().unwrap());
    h.rig.edit(|script| script.mic_level = 0.25);
    h.drain(1).await;
    window.minimize().unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert!(window.is_minimized().unwrap());
    // A replacement page cannot inherit the prior document's permission
    // to stay minimized or its native recording badge.
    window.reload().unwrap();
    tokio::time::sleep(Duration::from_millis(1400)).await;
    assert!(
        !window.is_minimized().unwrap(),
        "replacement panel was hidden"
    );
    assert!(
        !window.title().unwrap().contains("Recording"),
        "stale recording title"
    );
    assert_eq!(h.runtime.state().await, MeetingState::Recording);
    let outcome = within(h.runtime.stop()).await.unwrap();
    assert!(
        matches!(
            outcome,
            MeetingOutcome::Saved {
                recording_attached: true,
                gaps: 0,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(!h.rig.steps().contains(&Step::IndicatorLost));
    let rows = h.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "Native fixture notes");
    let mut wav = hound::WavReader::open(h.root.join(h.recording())).unwrap();
    assert_eq!(wav.spec().sample_rate, 16_000);
    let samples: Vec<_> = wav.samples::<i16>().map(Result::unwrap).collect();
    // Four one-second drains and Finish. The negative second was captured
    // while minimized, between positive samples from before and after.
    assert_eq!(samples.len(), 5 * SECOND);
    assert!(samples[..2 * SECOND].iter().all(|s| *s > 0));
    assert!(samples[2 * SECOND..3 * SECOND].iter().all(|s| *s < 0));
    assert!(samples[3 * SECOND..].iter().all(|s| *s > 0));
    assert!(!app.state::<indicator::Panel>().protected());
    assert!(!window.title().unwrap().contains("Recording"));

    // A provider can fail before the audio thread. Only the latter should
    // restore the panel and clear the native recording badge.
    let stalled = Harness::new().await;
    stalled.rig.native_panel.set(app.clone()).unwrap();
    stalled.rig.edit(|s| s.fail_on_send = Some(1));
    stalled.start(false).await.unwrap();
    window
        .eval("document.querySelector('button').click()")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(950)).await;
    assert!(window.is_minimized().unwrap());
    stalled.drain(1).await;
    stalled
        .rig
        .until("transcription ended", |steps| {
            steps.contains(&Step::State(MeetingState::RecordingWithoutTranscript))
        })
        .await;
    assert!(window.is_minimized().unwrap());
    assert!(window.title().unwrap().starts_with("Recording"));
    stalled.rig.edit(|s| s.fail_during_capture = true);
    stalled.rig.tick(1);
    stalled
        .rig
        .until("recorder failed", |steps| {
            steps.contains(&Step::State(MeetingState::Stalled))
        })
        .await;
    assert!(!window.is_minimized().unwrap());
    assert!(!window.title().unwrap().contains("Recording"));
    assert!(app.state::<indicator::Panel>().protected());
    assert!(matches!(
        within(stalled.runtime.stop()).await.unwrap(),
        MeetingOutcome::Failed { .. }
    ));
    meeting_window::hide(app);

    press_alt_f4(window);
    within(async {
        while app.get_webview_window(meeting_window::LABEL).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}
