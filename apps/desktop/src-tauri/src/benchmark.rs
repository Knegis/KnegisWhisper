//! Isolated first launch with real SQLite migrations, desktop runtimes,
//! commands and the production frontend. Only compiled in debug tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use tauri::{
    utils::assets::{AssetKey, AssetsIter, CspHash},
    Assets, Manager, Wry,
};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
    Threading::{GetCurrentProcess, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
};

struct Bundle(BTreeMap<String, Vec<u8>>);

impl Bundle {
    fn load() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist");
        let mut files = BTreeMap::new();
        files.insert(
            "/index.html".into(),
            std::fs::read(root.join("index.html")).expect("build the release frontend first"),
        );
        for entry in std::fs::read_dir(root.join("assets")).unwrap() {
            let entry = entry.unwrap();
            assert!(entry.file_type().unwrap().is_file());
            files.insert(
                format!("/assets/{}", entry.file_name().to_str().unwrap()),
                std::fs::read(entry.path()).unwrap(),
            );
        }
        Self(files)
    }
}
impl Assets<Wry> for Bundle {
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        self.0
            .get(key.as_ref())
            .map(|bytes| Cow::Borrowed(bytes.as_slice()))
    }
    fn iter(&self) -> Box<AssetsIter<'_>> {
        Box::new(std::iter::empty())
    }
    fn csp_hashes(&self, _: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> {
        Box::new(std::iter::empty())
    }
}

pub(super) fn peak_working_set(child: Option<u32>) -> usize {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = u32::try_from(std::mem::size_of_val(&counters)).unwrap();
    // SAFETY: this is either the pseudo handle to this process or a handle
    // we open for the test's own running sidecar and close exactly once.
    unsafe {
        let handle = match child {
            Some(pid) => {
                OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid).unwrap()
            }
            None => GetCurrentProcess(),
        };
        let result = GetProcessMemoryInfo(handle, &mut counters, size);
        if child.is_some() {
            windows::Win32::Foundation::CloseHandle(handle).unwrap();
        }
        result.unwrap();
    }
    counters.PeakWorkingSetSize
}

struct Watch {
    start: Instant,
    ready: AtomicU64,
}

pub(super) fn title_changed(window: tauri::WebviewWindow, title: String) {
    if title != "kw-benchmark-ready" {
        return;
    }
    let watch = window.state::<std::sync::Arc<Watch>>();
    let us = u64::try_from(watch.start.elapsed().as_micros()).unwrap();
    if watch
        .ready
        .compare_exchange(0, us, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        window.app_handle().exit(0);
    }
}

#[test]
#[ignore = "Runs an isolated desktop with a freshly built bundle via tools/ci/performance.mjs"]
fn cold_launch() {
    let start = Instant::now();
    let mut context = tauri::generate_context!();
    let profile = kw_storage::paths::debug_profile().expect("requires a fresh automation profile");
    assert_eq!(profile.file_name().unwrap(), "cold-launch");
    assert!(!profile.exists());
    let _guard = crate::development_profile::prepare(&context.config().identifier)
        .unwrap()
        .unwrap();
    assert!(!kw_storage::paths::database_path().exists());
    kw_storage::paths::prepare_model_cache().unwrap();
    context.config_mut().build.dev_url = None;
    context.set_assets(Box::new(Bundle::load()));
    let main = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|w| w.label == "main")
        .unwrap();
    main.visible = false;
    main.focus = false;
    main.skip_taskbar = true;
    let watch = std::sync::Arc::new(Watch {
        start,
        ready: AtomicU64::new(0),
    });
    let builder = tauri::Builder::default().any_thread()
        .manage(watch.clone())
        .on_page_load(|window, payload| {
            if window.label() == "main" && matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                window.eval(r#"(() => {
                    const observe = new MutationObserver(ready);
                    function ready() {
                      const action = document.querySelector('.setup-local button.action-iris');
                      if (!action || action.disabled || !document.querySelector('#dictation-title')) return;
                      observe.disconnect();
                      document.title = 'kw-benchmark-ready';
                    }
                    observe.observe(document, { childList: true, subtree: true, attributes: true });
                    ready();
                })()"#).unwrap();
            }
        });
    let app = crate::desktop(builder, context, crate::Launch::Isolated).unwrap();
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        handle.exit(1);
    });
    app.run_return(|app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            app.state::<crate::sharing::SharingRuntime>().close();
        }
    });
    let us = watch.ready.load(Ordering::SeqCst);
    assert!(us > 0, "fresh Dictation setup was not interactive");
    assert!(kw_storage::paths::database_path().is_file());
    println!(
        "KW_BENCH {}",
        serde_json::json!({"launchUs":us,"desktopPeakBytes":peak_working_set(None),
        "webview":tauri::webview_version().unwrap()})
    );
}
