//! Start at sign-in (KNEG-630).
//!
//! `tauri-plugin-autostart` was registered from the first port, and nothing
//! called it, so the application never started at sign-in and could not show or
//! remove an entry made some other way. These two commands are the whole of it.
//!
//! The state is the operating system's, not a setting: on Windows an entry
//! under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, which Task
//! Manager's Startup apps can also turn off. So it is read from there every
//! time, never stored, and the screen shows what the system will do.
//!
//! A development build changes nothing. Turning it on would register the
//! development executable; turning it off would remove the installed
//! application's entry, which has the same name.

use tauri::{AppHandle, Runtime};
use tauri_plugin_autostart::ManagerExt as _;

/// Whether KnegisWhisper starts when the person signs in.
#[tauri::command]
pub fn autostart_get<R: Runtime>(app: AppHandle<R>) -> Result<bool, String> {
    app.autolaunch()
        .is_enabled()
        .map_err(|e| format!("Couldn't read whether KnegisWhisper starts at sign-in: {e}"))
}

/// Start, or stop starting, at sign-in. Returns the state read back afterwards.
#[tauri::command]
pub fn autostart_set<R: Runtime>(app: AppHandle<R>, enabled: bool) -> Result<bool, String> {
    if cfg!(debug_assertions) {
        return Err(DEVELOPMENT_BUILD.to_owned());
    }
    let launcher = app.autolaunch();
    let changed = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    changed.map_err(|e| {
        if enabled {
            format!("Couldn't set KnegisWhisper to start at sign-in: {e}")
        } else {
            format!("Couldn't stop KnegisWhisper starting at sign-in: {e}")
        }
    })?;
    autostart_get(app)
}

const DEVELOPMENT_BUILD: &str =
    "Start at sign-in can only be changed in an installed build, not a development one.";
