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
    // Image plus opaque owner data cannot be represented by the clipboard
    // snapshot. Verify that only direct input is attempted, once, and that
    // the private station still contains both original formats even on error.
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
    for reject in [false, true] {
        let custom = raw::register_format("KnegisWhisper.MixedFixture")
            .unwrap()
            .get();
        {
            let _guard = Clipboard::new().unwrap();
            raw::set(CF_DIB, &dib).unwrap();
            raw::set_without_clear(custom, b"opaque").unwrap();
        }
        let count = AtomicUsize::new(0);
        let inserter = TextInserter::new(SystemClipboard, Direct(&count, reject), Duration::ZERO);
        let result = inserter.insert("Åäö 🦊").await;
        assert_eq!(result.is_err(), reject);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let _guard = Clipboard::new().unwrap();
        let mut stored = vec![0; dib.len()];
        assert_eq!(raw::get(CF_DIB, &mut stored).unwrap(), dib.len());
        assert_eq!(stored, dib);
        let mut original = [0; 6];
        raw::get(custom, &mut original).unwrap();
        assert_eq!(&original, b"opaque");
    }
}
