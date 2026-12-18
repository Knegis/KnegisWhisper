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

#[derive(Debug)]
struct Receiver<'a> {
    count: &'a AtomicUsize,
    replace: bool,
}

impl PasteKeystroke for Receiver<'_> {
    fn send(&self) -> Result<(), PlatformError> {
        assert_eq!(clipboard_win::get_clipboard_string().unwrap(), "Åäö");
        self.count.fetch_add(1, Ordering::SeqCst);
        if self.replace {
            clipboard_win::set_clipboard_string("new copy").unwrap();
        }
        Ok(())
    }

    fn describe(&self) -> &'static str {
        "read clipboard without sending keys"
    }
}

#[tokio::test]
#[ignore = "requires permission to create a disposable Windows window station"]
async fn private_station_image_and_text_round_trip() {
    // SAFETY: CWF_CREATE_ONLY refuses any existing station. The OS chooses a
    // session-derived name. Handles stay open for this dedicated test
    // process. No clipboard access until we have switched both station and desktop.
    unsafe {
        let prior = GetProcessWindowStation().unwrap();
        let private = CreateWindowStationW(PCWSTR::null(), 1, 0x37, None).unwrap();
        assert_ne!(prior, private);
        SetProcessWindowStation(private).unwrap();
        let desktop = CreateDesktopW(
            windows::core::w!("Test"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            0x83,
            None,
        )
        .unwrap();
        SetThreadDesktop(desktop).unwrap();
        assert_eq!(GetProcessWindowStation().unwrap(), private);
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
}
