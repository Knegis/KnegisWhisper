//! Dedicated test executable. The test only runs on a private, noninteractive
//! window station with its own clipboard. Never send input to a user's desktop.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use clipboard_win::{formats::CF_DIB, raw, Clipboard};
use kw_platform::insertion::{ClipboardRestore, PasteKeystroke, SystemClipboard, TextInserter};
use kw_platform::PlatformError;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, SetProcessWindowStation,
    SetThreadDesktop, DESKTOP_CONTROL_FLAGS,
};

const CHILD: &str = "KW_CLIPBOARD_RECEIVER";
const STATION_ACCESS: u32 = 0x37;
const DESKTOP_ACCESS: u32 = 0x83;

fn private_station_name() -> String {
    use windows::Win32::{
        Foundation::HANDLE,
        System::StationsAndDesktops::{
            GetUserObjectInformationW, UOI_FLAGS, UOI_NAME, USEROBJECTFLAGS,
        },
    };
    let mut name = [0u16; 256];
    let mut flags = USEROBJECTFLAGS::default();
    // SAFETY: the current station remains open through process exit.
    // The byte counts match the writable stack buffers exactly.
    unsafe {
        let station = HANDLE(GetProcessWindowStation().unwrap().0);
        GetUserObjectInformationW(
            station,
            UOI_FLAGS,
            Some(std::ptr::addr_of_mut!(flags).cast()),
            u32::try_from(std::mem::size_of_val(&flags)).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(flags.dwFlags & 1, 0, "never use an interactive clipboard"); // WSF_VISIBLE
        GetUserObjectInformationW(
            station,
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            u32::try_from(std::mem::size_of_val(&name)).unwrap(),
            None,
        )
        .unwrap();
    }
    let n = name.iter().position(|v| *v == 0).unwrap();
    assert!(n > 0);
    String::from_utf16(name.get(..n).unwrap()).unwrap()
}

/// A second process owns its own hidden Unicode edit control. Both processes
/// use the same private station. No foreground window or system input.
fn paste_in_child(parent: &str) {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::StationsAndDesktops::{OpenDesktopW, OpenWindowStationW},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowTextW, SendMessageW, WM_PASTE, WS_POPUP,
        },
    };
    // SAFETY: this test runs alone in a child that exits after destroying
    // the control. The desktop and station remain open until process exit.
    // The only message target is the control created just below.
    unsafe {
        let handle =
            OpenWindowStationW(&windows::core::HSTRING::from(parent), false, STATION_ACCESS)
                .unwrap();
        SetProcessWindowStation(handle).unwrap();
        assert_eq!(GetProcessWindowStation().unwrap(), handle);
        assert_eq!(private_station_name(), parent);
        let desktop = OpenDesktopW(
            windows::core::w!("Test"),
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS,
        )
        .unwrap();
        SetThreadDesktop(desktop).unwrap();
        let edit = CreateWindowExW(
            Default::default(),
            windows::core::w!("EDIT"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            300,
            50,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut buffer = [0u16; 64];
        assert_eq!(GetWindowTextW(edit, &mut buffer), 0);
        SendMessageW(edit, WM_PASTE, WPARAM(0), LPARAM(0));
        let n = usize::try_from(GetWindowTextW(edit, &mut buffer)).unwrap();
        DestroyWindow(edit).unwrap();
        assert_eq!(String::from_utf16(buffer.get(..n).unwrap()).unwrap(), "Åäö");
    }
    println!("NATIVE_EDIT_RECEIVED");
}

fn verify_receiver() {
    use std::{os::windows::process::CommandExt, process::Command};
    let result = Command::new(std::env::current_exe().unwrap())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .env(CHILD, private_station_name())
        .args([
            "--ignored",
            "--nocapture",
            "--exact",
            "private_station_image_and_text_round_trip",
        ])
        .output()
        .unwrap();
    let output = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && output.contains("NATIVE_EDIT_RECEIVED"),
        "{output}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[derive(Debug)]
struct Receiver<'a> {
    count: &'a AtomicUsize,
    replace: bool,
}

impl PasteKeystroke for Receiver<'_> {
    fn send(&self) -> Result<(), PlatformError> {
        assert_eq!(clipboard_win::get_clipboard_string().unwrap(), "Åäö");
        verify_receiver();
        self.count.fetch_add(1, Ordering::SeqCst);
        if self.replace {
            clipboard_win::set_clipboard_string("new copy").unwrap();
        }
        Ok(())
    }

    fn describe(&self) -> &'static str {
        "paste into a hidden native editor on the private window station"
    }
}

#[tokio::test]
#[ignore = "requires permission to create a disposable Windows window station"]
async fn private_station_image_and_text_round_trip() {
    if let Ok(name) = std::env::var(CHILD) {
        paste_in_child(&name);
        return;
    }
    // SAFETY: CWF_CREATE_ONLY refuses any existing station. The OS chooses a
    // session-derived name. Handles stay open for this dedicated test
    // process. No clipboard access until we have switched both station and desktop.
    unsafe {
        let prior = GetProcessWindowStation().unwrap();
        let private = CreateWindowStationW(PCWSTR::null(), 1, STATION_ACCESS, None)
            .expect("this session has a hidden station already, which a running browser can hold");
        assert_ne!(prior, private);
        SetProcessWindowStation(private).unwrap();
        let desktop = CreateDesktopW(
            windows::core::w!("Test"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            DESKTOP_ACCESS,
            None,
        )
        .unwrap();
        SetThreadDesktop(desktop).unwrap();
        assert_eq!(GetProcessWindowStation().unwrap(), private);
        private_station_name();
    }

    // BITMAPINFOHEADER, 1×1 BGRA with one distinctive pixel.
    let mut dib = vec![40, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 32, 0];
    dib.resize(40, 0);
    dib.extend_from_slice(&[21, 52, 93, 255]);
    for (mixed, replace) in [(false, false), (true, false), (false, true)] {
        {
            let _guard = Clipboard::new().unwrap();
            raw::set(CF_DIB, &dib).unwrap();
            if mixed {
                raw::set_without_clear(clipboard_win::formats::CF_UNICODETEXT, &[65, 0, 0, 0])
                    .unwrap();
            }
        }
        let count = AtomicUsize::new(0);
        let inserter = TextInserter::new(
            SystemClipboard,
            Receiver {
                count: &count,
                replace,
            },
            Duration::ZERO,
        );
        let result = inserter.insert("Åäö").await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
        if replace {
            assert_eq!(result.clipboard, ClipboardRestore::SkippedUserChangedIt);
            assert_eq!(clipboard_win::get_clipboard_string().unwrap(), "new copy");
        } else {
            assert_eq!(result.clipboard, ClipboardRestore::Restored);
            let _guard = Clipboard::new().unwrap();
            let mut stored = vec![0; dib.len()];
            assert_eq!(raw::get(CF_DIB, &mut stored).unwrap(), dib.len());
            assert_eq!(stored, dib);
            if mixed {
                let mut text = vec![];
                raw::get_string(&mut text).unwrap();
                assert_eq!(text, b"A");
            }
        }
    }
    // An image beside opaque owner data, a file as Explorer copies it and opaque
    // data alone can't be represented by the clipboard snapshot. Verify that
    // only direct input is attempted, once, and that the private station still
    // contains every original format even on error.
    #[derive(Debug)]
    struct Direct<'a>(&'a AtomicUsize, bool);
    impl PasteKeystroke for Direct<'_> {
        fn destination(&self) -> Option<usize> {
            Some(12)
        }
        fn direct(&self, text: &str, focus: Option<usize>) -> Result<(), PlatformError> {
            assert_eq!(text, "Åäö 🦊");
            assert_eq!(focus, Some(12));
            self.0.fetch_add(1, Ordering::SeqCst);
            if self.1 {
                Err(PlatformError::DirectInputUnavailable)
            } else {
                Ok(())
            }
        }
        fn send(&self) -> Result<(), PlatformError> {
            unreachable!("cannot retry a direct send")
        }
        fn describe(&self) -> &'static str {
            "direct input probe"
        }
    }
    let custom = raw::register_format("KnegisWhisper.MixedFixture")
        .unwrap()
        .get();
    let opaque = (custom, b"opaque".to_vec());
    // DROPFILES: the list of files starts after these 20 bytes. Explorer adds
    // formats of its own, which the opaque data stands for.
    let mut files = vec![20];
    files.resize(20, 0);
    files.extend_from_slice(b"C:\\report.pdf\0\0");
    let fixtures = [
        vec![(CF_DIB, dib), opaque.clone()],
        vec![(clipboard_win::formats::CF_HDROP, files), opaque.clone()],
        vec![opaque],
    ];
    for (fixture, reject) in fixtures.iter().flat_map(|f| [(f, false), (f, true)]) {
        {
            let _guard = Clipboard::new().unwrap();
            raw::empty().unwrap();
            for (format, bytes) in fixture {
                raw::set_without_clear(*format, bytes).unwrap();
            }
        }
        let count = AtomicUsize::new(0);
        let inserter = TextInserter::new(SystemClipboard, Direct(&count, reject), Duration::ZERO);
        let result = inserter.insert("Åäö 🦊").await;
        assert_eq!(result.is_err(), reject);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _guard = Clipboard::new().unwrap();
        for (format, bytes) in fixture {
            let mut stored = vec![0; bytes.len()];
            assert_eq!(raw::get(*format, &mut stored).unwrap(), bytes.len());
            assert_eq!(stored, *bytes);
        }
    }
    // An empty clipboard can be given back, so the text is still pasted.
    {
        let _guard = Clipboard::new().unwrap();
        raw::empty().unwrap();
    }
    let count = AtomicUsize::new(0);
    let inserter = TextInserter::new(
        SystemClipboard,
        Receiver {
            count: &count,
            replace: false,
        },
        Duration::ZERO,
    );
    let result = inserter.insert("Åäö").await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(result.clipboard, ClipboardRestore::Restored);
    {
        let _guard = Clipboard::new().unwrap();
        assert_eq!(raw::EnumFormats::new().next(), None);
    }
    // Text that its owner announces but doesn't hand over when asked for it.
    // The hidden control ignores that request.
    let owner = {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::DataExchange::SetClipboardData;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};
        // SAFETY: the control belongs to this thread and stays open through
        // process exit. The null handle announces text without passing any data.
        unsafe {
            let owner = CreateWindowExW(
                Default::default(),
                windows::core::w!("STATIC"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _guard = Clipboard::new_for(owner.0).unwrap();
            raw::empty().unwrap();
            // Returns null, which the binding reads as an error, on success too.
            let _ = SetClipboardData(clipboard_win::formats::CF_UNICODETEXT, HANDLE::default());
            owner
        }
    };
    let count = AtomicUsize::new(0);
    let inserter = TextInserter::new(SystemClipboard, Direct(&count, false), Duration::ZERO);
    inserter.insert("Åäö 🦊").await.unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(raw::get_owner().map(|o| o.as_ptr()), Some(owner.0));
    let _guard = Clipboard::new().unwrap();
    raw::empty().unwrap();
}
