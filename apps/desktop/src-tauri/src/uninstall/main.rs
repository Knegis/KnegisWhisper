#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[cfg(windows)]
mod machine_path;
#[cfg(windows)]
mod webview;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
fn main() {
    match windows::run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            if !std::env::args().any(|a| {
                matches!(
                    a.as_str(),
                    "--quiet"
                        | "--broker"
                        | "--check-install-root"
                        | "--check-installed-root"
                        | "--install-webview2"
                        | "--update-webview2"
                )
            }) {
                windows::show_error(&error.to_string());
            }
            std::process::exit(1);
        }
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("The Windows uninstall helper is not supported on this platform.");
}
