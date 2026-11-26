//! macOS desktop helper for an engine that must end when its launcher exits.
//! Its only signal target is the unreaped child it directly started. Control
//! traffic and the engine PID travel through anonymous pipes.
use std::{
    io,
    path::PathBuf,
    process::{Child, Command, ExitCode, Stdio},
    sync::{mpsc, OnceLock},
    time::Duration,
};

pub const ARGUMENT: &str = "--managed-model-worker";
static WORKER: OnceLock<PathBuf> = OnceLock::new();

/// Opt in from the desktop executable that implements the worker entry point.
pub fn enable() -> io::Result<()> {
    let _ = WORKER.set(std::env::current_exe()?);
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn executable() -> Option<&'static PathBuf> {
    WORKER.get()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Spec {
    executable: PathBuf,
    args: Vec<String>,
}

#[cfg(target_os = "macos")]
pub(crate) async fn launch(
    worker: &std::path::Path,
    engine: &crate::process::Launch,
    environment: &[(&str, &str)],
) -> io::Result<(tokio::process::Child, u32)> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let config = serde_json::to_vec(&Spec {
        executable: engine.executable.clone(),
        args: engine.args.clone(),
    })?;
    if config.len() > MAX_CONFIG {
        return Err(io::Error::other(
            "engine launch configuration exceeds limit",
        ));
    }
    let mut child = tokio::process::Command::new(worker)
        .arg(ARGUMENT)
        .envs(environment.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let init = async {
        let input = child
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("missing worker control"))?;
        input.write_u32(config.len() as u32).await?;
        input.write_all(&config).await?;
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing worker identity"))?;
        output.read_u32().await
    };
    let pid = tokio::time::timeout(Duration::from_secs(10), init).await??;
    Ok((child, pid))
}

const MAX_CONFIG: usize = 128 * 1024;

struct OwnedEngine(Child);
impl Drop for OwnedEngine {
    fn drop(&mut self) {
        // Child remembers a reaped exit status. It never signals a reused PID.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

/// Called before the application initializes its database or renderer.
pub fn worker_main(sidecars: &std::path::Path) -> ExitCode {
    #[cfg(target_os = "macos")]
    if !launched_by_this_application() {
        return ExitCode::FAILURE;
    }
    match serve(io::stdin(), io::stdout(), |path| {
        installed_engine(sidecars, path)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(_) => ExitCode::FAILURE,
    }
}

fn installed_engine(root: &std::path::Path, path: &std::path::Path) -> bool {
    let (Ok(root), Ok(path), Ok(catalog)) = (
        root.canonicalize(),
        path.canonicalize(),
        crate::Catalog::shipped(),
    ) else {
        return false;
    };
    // The streaming server is a companion binary in the Sherpa archive. The
    // standalone engines use the filenames declared by the shipped catalogue.
    if path
        == root
            .join("sherpa")
            .join("sherpa-onnx-online-websocket-server")
    {
        return true;
    }
    ["whisper", "llama"].into_iter().any(|name| {
        catalog.resolve(name).is_ok_and(|(spec, asset)| {
            path == spec.install_dir(&root).join(asset.executable_name())
        })
    })
}

/// The private worker protocol is available only to another instance of the
/// same installed executable. Resolve the kernel's parent image, independently
/// of the process arguments, environment and pipe contents.
#[cfg(target_os = "macos")]
fn launched_by_this_application() -> bool {
    use std::ffi::{c_void, CStr, OsStr};
    use std::os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _};
    #[link(name = "proc")]
    unsafe extern "C" {
        fn getppid() -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32;
    }
    let mut image = [0_u8; 4096];
    // SAFETY: proc_pidpath writes at most the supplied size to the live buffer.
    if unsafe { proc_pidpath(getppid(), image.as_mut_ptr().cast(), image.len() as u32) } <= 0 {
        return false;
    }
    let parent = CStr::from_bytes_until_nul(&image)
        .ok()
        .and_then(|name| std::fs::metadata(OsStr::from_bytes(name.to_bytes())).ok());
    let own = std::env::current_exe().and_then(std::fs::metadata).ok();
    matches!((parent, own), (Some(a), Some(b)) if a.dev() == b.dev() && a.ino() == b.ino())
}

fn serve(
    mut control: impl io::Read + Send + 'static,
    mut output: impl io::Write,
    allowed: impl FnOnce(&std::path::Path) -> bool,
) -> io::Result<u8> {
    let mut size = [0; 4];
    control.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_CONFIG {
        return Err(io::Error::other("invalid worker input"));
    }
    let mut config = vec![0; size];
    control.read_exact(&mut config)?;
    let spec: Spec = serde_json::from_slice(&config)?;
    if !allowed(&spec.executable) {
        return Err(io::Error::other("unknown managed engine"));
    }
    let mut command = Command::new(&spec.executable);
    command
        .args(spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    if let Some(dir) = spec.executable.parent().filter(|dir| dir.is_dir()) {
        command.current_dir(dir);
    }
    let mut engine = OwnedEngine(command.spawn()?);
    output.write_all(&engine.0.id().to_be_bytes())?;
    output.flush()?;
    drop(output);
    // Keep the direct child unreaped until the launcher confirms it captured
    // the kernel identity. EOF at either stage cleans up through OwnedEngine.
    let mut ack = [0];
    control.read_exact(&mut ack)?;
    if ack != [1] {
        return Err(io::Error::other("invalid worker acknowledgement"));
    }
    let (closed, shutdown) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = control.read(&mut [0]);
        let _ = closed.send(());
    });
    loop {
        if let Some(status) = engine.0.try_wait()? {
            return Ok(status
                .code()
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(1));
        }
        match shutdown.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            _ => return Ok(0),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    #[test]
    fn losing_the_launcher_reaps_only_the_child_owned_by_the_worker() {
        for acknowledge in [false, true] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut launcher = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (control, _) = listener.accept().unwrap();
            let worker =
                std::thread::spawn(move || serve(control.try_clone().unwrap(), control, |_| true));
            let spec = if cfg!(windows) {
                Spec {
                    executable: "ping.exe".into(),
                    args: vec!["-n".into(), "20".into(), "127.0.0.1".into()],
                }
            } else {
                Spec {
                    executable: "/bin/sleep".into(),
                    args: vec!["20".into()],
                }
            };
            let config = serde_json::to_vec(&spec).unwrap();
            launcher
                .write_all(&(config.len() as u32).to_be_bytes())
                .unwrap();
            launcher.write_all(&config).unwrap();
            let mut pid = [0; 4];
            launcher.read_exact(&mut pid).unwrap();
            if acknowledge {
                launcher.write_all(&[1]).unwrap();
            }
            drop(launcher);
            assert_eq!(worker.join().unwrap().is_ok(), acknowledge);
            let id = sysinfo::Pid::from_u32(u32::from_be_bytes(pid));
            let mut processes = sysinfo::System::new();
            processes.refresh_processes_specifics(
                sysinfo::ProcessesToUpdate::Some(&[id]),
                true,
                sysinfo::ProcessRefreshKind::new(),
            );
            assert!(
                processes.process(id).is_none(),
                "worker returned before reaping its model"
            );
        }
    }
}
