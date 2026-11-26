// Do not open a console window alongside the GUI on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        if std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new(kw_sidecar::supervisor::ARGUMENT))
        {
            return kw_sidecar::supervisor::worker_main(&kw_storage::paths::sidecar_dir().path);
        }
        if kw_sidecar::supervisor::enable().is_err() {
            return std::process::ExitCode::FAILURE;
        }
    }
    if std::env::args().nth(1).as_deref() == Some("--known-voices-worker") {
        return knegiswhisper_lib::voice_worker::worker_main();
    }
    match knegiswhisper_lib::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            knegiswhisper_lib::startup_failure::report(err.as_ref());
            std::process::ExitCode::FAILURE
        }
    }
}
