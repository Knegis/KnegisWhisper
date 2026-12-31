//! Keep a one-recording CLI loaded while the person speaks.
//!
//! Measured on Windows with pinned v1.13.4: model loading takes 1.9–2.4 s,
//! recognition of 6 s of speech about 0.4 s. The program loads the model
//! before touching the audio path, opens it once to check existence (reading
//! nothing), then again to read. A plain 44-byte PCM WAV header is read without
//! seeking, followed by exactly its declared data length. A short write fails
//! rather than producing a wrong transcript. Windows uses a named pipe.
//!
//! On Linux and macOS v1.13.4 requires a regular audio file, rejecting pipes.
//! `KeepReady` therefore holds nothing there; every recording gets a fresh run.

#[cfg(windows)]
pub use platform::KeepReady;
#[cfg(windows)]
pub(super) use platform::Waiting;

#[cfg(not(windows))]
/// Keeps the same interface where the CLI requires a regular audio file.
#[derive(Debug, Clone)]
pub struct KeepReady;

#[cfg(not(windows))]
impl KeepReady {
    #[must_use]
    pub fn new(_idle: std::time::Duration) -> Self {
        Self
    }

    /// The CLI requires a regular file on this platform, so nothing is started.
    pub fn prepare(&self, _engine: &super::SherpaOffline) {}

    /// Stop the waiting program, if any.
    pub fn release(&self) {}

    pub(super) fn take(&self, _engine: &super::SherpaOffline) -> (Option<Waiting>, u64) {
        (None, 0)
    }

    pub(super) fn replenish(&self, engine: super::SherpaOffline, _generation: u64) {
        drop(engine);
    }
}

#[cfg(not(windows))]
pub(super) enum Waiting {}

#[cfg(not(windows))]
impl Waiting {
    pub(super) fn run(
        self,
        _wav: &[u8],
    ) -> std::future::Ready<Result<Option<super::Inference>, String>> {
        match self {}
    }
}

#[cfg(windows)]
mod platform {
    use std::process::Output;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use super::super::{
        build_args, interpret, run_timeout, start, Inference, SherpaOffline, TransducerFiles,
        RUN_LIMIT,
    };

    /// Keeps one program loaded and waiting. Cloning shares it.
    #[derive(Debug, Clone)]
    pub struct KeepReady {
        state: Arc<Mutex<State>>,
        idle: Duration,
    }

    #[derive(Debug, Default)]
    struct State {
        waiting: Option<Waiting>,
        generation: u64,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Key {
        executable: std::path::PathBuf,
        files: TransducerFiles,
        threads: Option<u32>,
    }

    impl From<&SherpaOffline> for Key {
        fn from(engine: &SherpaOffline) -> Self {
            Self {
                executable: engine.executable.clone(),
                files: engine.files.clone(),
                threads: engine.num_threads,
            }
        }
    }

    impl KeepReady {
        #[must_use]
        pub fn new(idle: Duration) -> Self {
            Self {
                state: Arc::default(),
                idle,
            }
        }

        /// Have a program loading or loaded. A matching program only restarts its
        /// idle time. Startup failures are logged; recording still gets a fresh run.
        pub fn prepare(&self, engine: &SherpaOffline) {
            self.prepare_current(engine, None);
        }

        fn prepare_current(&self, engine: &SherpaOffline, expected: Option<u64>) {
            let generation = {
                let mut held = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if expected.is_some_and(|generation| generation != held.generation) {
                    return;
                }
                held.generation = held.generation.wrapping_add(1);
                let key = Key::from(engine);
                if !held
                    .waiting
                    .as_ref()
                    .is_some_and(|waiting| waiting.key == key && !waiting.output.is_finished())
                {
                    held.waiting = None;
                    match Waiting::start(engine, key) {
                        Ok(waiting) => held.waiting = Some(waiting),
                        Err(_) => tracing::warn!(
                            "could not prepare the speech program; recording will use a fresh run"
                        ),
                    }
                }
                held.generation
            };
            let state = Arc::downgrade(&self.state);
            let idle = self.idle;
            tokio::spawn(async move {
                tokio::time::sleep(idle).await;
                if let Some(state) = state.upgrade() {
                    let mut held = state.lock().unwrap_or_else(PoisonError::into_inner);
                    if held.generation == generation {
                        held.waiting = None;
                    }
                }
            });
        }

        /// Stop the waiting program, if any.
        pub fn release(&self) {
            let mut held = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            held.generation = held.generation.wrapping_add(1);
            held.waiting = None;
        }

        pub(in super::super) fn take(&self, engine: &SherpaOffline) -> (Option<Waiting>, u64) {
            let mut held = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            held.generation = held.generation.wrapping_add(1);
            let waiting = held
                .waiting
                .take()
                .filter(|waiting| waiting.key == Key::from(engine));
            (waiting, held.generation)
        }

        pub(in super::super) fn replenish(&self, engine: SherpaOffline, generation: u64) {
            let ready = self.clone();
            tokio::task::spawn_blocking(move || ready.prepare_current(&engine, Some(generation)));
        }
    }

    #[derive(Debug)]
    pub(in super::super) struct Waiting {
        key: Key,
        feed: kw_sidecar::feed::FileFeed,
        pid: u32,
        output: tokio::task::JoinHandle<std::io::Result<Output>>,
    }

    impl Drop for Waiting {
        fn drop(&mut self) {
            // Aborting drops the child even if the caller cancelled transcription.
            self.output.abort();
        }
    }

    impl Waiting {
        fn start(engine: &SherpaOffline, key: Key) -> Result<Self, String> {
            let feed = kw_sidecar::feed::FileFeed::create().map_err(|error| error.to_string())?;
            let mut command = tokio::process::Command::new(&engine.executable);
            command.args(build_args(
                &engine.files,
                std::path::Path::new(feed.path()),
                engine.num_threads,
            ));
            let child = start(command)?;
            let pid = child
                .id()
                .ok_or("the speech program ended before it could wait")?;
            // Drains both pipes during model loading as well as recognition.
            let output = tokio::spawn(child.wait_with_output());
            Ok(Self {
                key,
                feed,
                pid,
                output,
            })
        }

        pub(in super::super) async fn run(
            mut self,
            wav: &[u8],
        ) -> Result<Option<Inference>, String> {
            let result = tokio::time::timeout(RUN_LIMIT, async {
                tokio::select! {
                    output = &mut self.output => output,
                    () = self.feed.send(self.pid, wav) => (&mut self.output).await,
                }
            })
            .await
            .map_err(|_| run_timeout(RUN_LIMIT))?;
            match result {
                Ok(Ok(output)) if output.status.success() => Ok(Some(interpret(
                    output.status.code(),
                    &output.stdout,
                    &String::from_utf8_lossy(&output.stderr),
                ))),
                _ => {
                    tracing::warn!("waiting speech program failed; recording will use a fresh run");
                    Ok(None)
                }
            }
        }
    }
}
