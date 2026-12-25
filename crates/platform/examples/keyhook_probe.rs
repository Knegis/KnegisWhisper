//! Whether the keyboard hook really fires.
//!
//! An example rather than a test: it installs a global low-level hook and
//! injects keystrokes into the machine, neither of which belongs in `cargo test`
//! on somebody's desktop. It is here because `keys.rs` can prove the chord logic
//! and nothing but a real hook can prove the Win32 half.
//!
//! `RightControl+RightShift` is used rather than the real `Control+Super`
//! default: injecting Super puts a Start-menu keystroke into whatever the user is
//! doing, and a probe should not do that.
//!
//! Since push-to-talk landed it counts **both edges**, because press-and-release
//! is what a held chord is and a hook that reported only the press would look
//! exactly as correct as one that reported both.
//!
//! Run with `cargo run -p kw-platform --example keyhook_probe`.
#![allow(clippy::expect_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kw_platform::keyhook::Edge;

fn main() {
    let support = kw_platform::keyhook::support();
    println!("support: {support:?}");
    if !support.is_available() {
        return;
    }

    // Reproduce a settings update: the previous registration must not poison
    // the replacement, and its callback must never receive replacement events.
    let previous = match kw_platform::keyhook::KeyHook::install(
        &["RightControl+RightShift".to_owned()],
        |_, _| {},
    ) {
        Ok(hook) => hook,
        Err(err) => {
            eprintln!("initial hook failed: {err}");
            std::process::exit(1);
        }
    };
    drop(previous);

    let presses = Arc::new(AtomicUsize::new(0));
    let releases = Arc::new(AtomicUsize::new(0));
    let activations = Arc::new(AtomicUsize::new(0));
    let activated = Arc::clone(&activations);
    let down = Arc::clone(&presses);
    let up = Arc::clone(&releases);

    let hook = match kw_platform::keyhook::KeyHook::install(
        &["RightControl+RightShift".to_owned()],
        move |index, edge| {
            match edge {
                Edge::Press => down.fetch_add(1, Ordering::SeqCst),
                Edge::Release => up.fetch_add(1, Ordering::SeqCst),
                Edge::Activated => activated.fetch_add(1, Ordering::SeqCst),
            };
            println!("  chord {index} {edge:?}");
        },
    ) {
        Ok(hook) => hook,
        Err(err) => {
            println!("could not install: {err}");
            return;
        }
    };
    println!("installed, watching {:?}", hook.watching());

    // Let the hook thread reach its message loop before anything is injected.
    std::thread::sleep(Duration::from_millis(300));

    println!("\ninjecting RightControl+RightShift twice...");
    for _ in 0..2 {
        inject::chord_press();
        std::thread::sleep(Duration::from_millis(150));
    }
    std::thread::sleep(Duration::from_millis(300));

    let count = presses.load(Ordering::SeqCst);
    let ups = releases.load(Ordering::SeqCst);
    println!("\nfired {count} press(es) and {ups} release(s) for two presses");
    if count == 2 {
        println!("the hook works, and fires once per press.");
    } else if count == 0 {
        println!("the hook never fired.");
    } else {
        println!("the hook fired {count} times, which is not once per press.");
    }
    if ups == 2 {
        println!("and once per release, which is what push-to-talk needs.");
    } else {
        println!("but reported {ups} release(s), so push-to-talk would not stop cleanly.");
    }

    let toggles = activations.load(Ordering::SeqCst);
    println!("qualified release activations: {toggles}");
    assert_eq!(
        toggles, 2,
        "each clean chord must qualify once on full release"
    );

    // The lock screen and administrator prompts take the keyboard without
    // telling the hook, so releases go missing (KNEG-705). A second hook that
    // does not pass an event on hides it from this one while Windows still sees
    // it, which is the same thing without locking anybody's screen.
    println!("\nlosing the release of F24, then of the chord itself...");
    let before = (
        presses.load(Ordering::SeqCst),
        releases.load(Ordering::SeqCst),
    );
    inject::with_releases_hidden(inject::f24_press);
    inject::chord_press();
    std::thread::sleep(Duration::from_millis(200));
    let after_f24 = presses.load(Ordering::SeqCst) - before.0;
    println!("after a lost F24 release the chord fired {after_f24} time(s)");
    inject::with_releases_hidden(inject::chord_press);
    inject::chord_press();
    std::thread::sleep(Duration::from_millis(200));
    let after = (
        presses.load(Ordering::SeqCst) - before.0,
        releases.load(Ordering::SeqCst) - before.1,
    );
    println!("in all: {} press(es) and {} release(s)", after.0, after.1);
    assert_eq!(after_f24, 1, "a lost release must not disable the chord");
    assert_eq!(after, (3, 3), "every press is reported, and released once");

    drop(hook);
    println!("uninstalled.");
}

#[cfg(target_os = "windows")]
mod inject {
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        VIRTUAL_KEY, VK_F24, VK_RCONTROL, VK_RSHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
        MSG, WH_KEYBOARD_LL, WM_KEYUP, WM_QUIT, WM_SYSKEYUP,
    };

    fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn send(inputs: &[INPUT]) {
        // SAFETY: a well-formed INPUT array and the matching size.
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            println!("  SendInput accepted {sent} of {}", inputs.len());
        }
    }

    /// Press both keys, then release both. The chord should fire on the second
    /// key going down, and exactly once.
    pub fn chord_press() {
        send(&[key(VK_RCONTROL, KEYBD_EVENT_FLAGS(0))]);
        std::thread::sleep(Duration::from_millis(30));
        send(&[key(VK_RSHIFT, KEYBD_EVENT_FLAGS(0))]);
        std::thread::sleep(Duration::from_millis(30));
        send(&[
            key(VK_RSHIFT, KEYEVENTF_KEYUP),
            key(VK_RCONTROL, KEYEVENTF_KEYUP),
        ]);
    }

    /// F24: a key no keyboard has and nothing listens to.
    pub fn f24_press() {
        send(&[key(VK_F24, KEYBD_EVENT_FLAGS(0))]);
        std::thread::sleep(Duration::from_millis(30));
        send(&[key(VK_F24, KEYEVENTF_KEYUP)]);
    }

    /// Returning without calling the next hook hides the event from hooks
    /// installed earlier. Returning zero still lets Windows have it.
    unsafe extern "system" fn hide_releases(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
            return LRESULT(0);
        }
        // SAFETY: the next hook in the chain, with our arguments unchanged.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    pub fn with_releases_hidden(action: fn()) {
        let (ready, started) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // SAFETY: a global low-level hook, removed below on the same thread.
            let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hide_releases), None, 0) }
                .expect("the second hook");
            // SAFETY: no arguments.
            ready.send(unsafe { GetCurrentThreadId() }).expect("ready");
            let mut message = MSG::default();
            // SAFETY: a standard message loop, ended by the WM_QUIT below.
            unsafe {
                while GetMessageW(&mut message, None, 0, 0).as_bool() {}
                let _ = UnhookWindowsHookEx(hook);
            }
        });
        let id = started.recv().expect("the second hook thread");
        std::thread::sleep(Duration::from_millis(100));
        action();
        std::thread::sleep(Duration::from_millis(100));
        // SAFETY: posting to a thread this function started.
        unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) }.expect("quit");
        thread.join().expect("the second hook thread");
    }
}

#[cfg(not(target_os = "windows"))]
mod inject {
    pub fn chord_press() {}
    pub fn f24_press() {}
    pub fn with_releases_hidden(_: fn()) {}
}
