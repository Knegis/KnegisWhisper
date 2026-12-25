//! Microphone thread, device selection and request/reply ownership.

use super::*;

/// What the microphone thread is asked to do.
enum MicCommand {
    /// Answered with the new capture's level, for the meter (KNEG-371).
    Start {
        device: Option<String>,
        reply: tokio::sync::oneshot::Sender<Result<kw_audio_core::LevelReader, String>>,
    },
    Finish {
        reply: tokio::sync::oneshot::Sender<Result<kw_audio_core::Recording, String>>,
    },
    Cancel {
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
}

/// Hands a started recording's level to whatever shows it.
type OnLevel = Box<dyn Fn(kw_audio_core::LevelReader) + Send + Sync>;

/// Records from the microphone on a dedicated thread.
pub struct MicRecorder {
    commands: mpsc::Sender<MicCommand>,
    /// The input device the user chose, or `None` for the system default.
    device: RwLock<Option<String>>,
    /// Given each recording's level as it starts (KNEG-371). `build` points
    /// it at the Dictation page's meter and the overlay's.
    on_level: Option<OnLevel>,
}

impl std::fmt::Debug for MicRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicRecorder").finish_non_exhaustive()
    }
}

impl MicRecorder {
    /// Start the microphone thread. It lives as long as the application.
    #[must_use]
    pub fn spawn() -> Self {
        Self::spawn_with(
            crate::capture_interlock::CaptureInterlock::shared(),
            |device| kw_audio_core::Capture::start(device).map_err(|error| error.to_string()),
        )
    }

    pub(super) fn spawn_with(
        gate: Arc<crate::capture_interlock::CaptureInterlock>,
        start: impl FnMut(Option<&str>) -> Result<kw_audio_core::Capture, String> + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<MicCommand>();

        std::thread::Builder::new()
            .name("kw-microphone".to_owned())
            .spawn(move || Self::serve(rx, gate, start))
            // A thread we cannot start means dictation cannot work, but it must
            // not stop the application launching: the settings screen is how the
            // user would find out why.
            .map_or_else(
                |err| tracing::error!(error = %err, "could not start the microphone thread"),
                |_| (),
            );

        Self {
            commands: tx,
            device: RwLock::new(None),
            on_level: None,
        }
    }

    /// Give each recording's level to `on_level` as it starts.
    ///
    /// The reader answers `None` once that recording is finished or
    /// cancelled, so whatever it is handed to needs no stop of its own.
    #[must_use]
    pub fn with_on_level(
        mut self,
        on_level: impl Fn(kw_audio_core::LevelReader) + Send + Sync + 'static,
    ) -> Self {
        self.on_level = Some(Box::new(on_level));
        self
    }

    /// Choose the input device. Takes effect on the next recording.
    pub fn set_device(&self, device: Option<String>) {
        if let Ok(mut held) = self.device.write() {
            *held = device;
        }
    }

    pub(crate) fn preferred_device(&self) -> Option<String> {
        self.device.read().ok().and_then(|held| held.clone())
    }

    /// The thread body. Owns the `cpal::Stream` for its whole life.
    fn serve(
        rx: mpsc::Receiver<MicCommand>,
        gate: Arc<crate::capture_interlock::CaptureInterlock>,
        mut start: impl FnMut(Option<&str>) -> Result<kw_audio_core::Capture, String>,
    ) {
        let mut active: Option<kw_audio_core::Capture> = None;
        let mut _microphone_use = None;

        while let Ok(command) = rx.recv() {
            match command {
                MicCommand::Start { device, reply } => {
                    // Dropping any previous capture stops that stream first, so
                    // two starts in a row cannot leave the microphone open.
                    active = None;
                    _microphone_use = None;
                    let lease = match gate.recording() {
                        Ok(lease) => lease,
                        Err(error) => {
                            let _ = reply.send(Err(error));
                            continue;
                        }
                    };
                    let started = start(device.as_deref());
                    let answer = match started {
                        Ok(capture) => {
                            let level = capture.level();
                            active = Some(capture);
                            _microphone_use = Some(lease);
                            Ok(level)
                        }
                        Err(err) => Err(err.to_string()),
                    };
                    if reply.send(answer).is_err() {
                        active = None;
                        _microphone_use = None;
                    }
                }

                MicCommand::Finish { reply } => {
                    let answer = active.take().map_or_else(
                        || Err("the microphone was not open".to_owned()),
                        |capture| Ok(capture.finish()),
                    );
                    _microphone_use = None;
                    let _ = reply.send(answer);
                }

                MicCommand::Cancel { reply } => {
                    // Drop stops the stream, which is what closes the operating
                    // system's own recording indicator.
                    active = None;
                    _microphone_use = None;
                    let _ = reply.send(Ok(()));
                }
            }
        }
    }

    async fn ask<T>(
        &self,
        make: impl FnOnce(tokio::sync::oneshot::Sender<Result<T, String>>) -> MicCommand,
    ) -> Result<T, String> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.commands
            .send(make(reply_tx))
            .map_err(|_| "the microphone thread is not running".to_owned())?;
        reply_rx
            .await
            .map_err(|_| "the microphone thread stopped without answering".to_owned())?
    }
}

#[async_trait::async_trait]
impl Recorder for MicRecorder {
    async fn start(&self) -> Result<(), DictationError> {
        let device = self.preferred_device();
        let level = self
            .ask(|reply| MicCommand::Start { device, reply })
            .await
            .map_err(DictationError::Microphone)?;
        if let Some(on_level) = &self.on_level {
            on_level(level);
        }
        Ok(())
    }

    async fn finish(&self) -> Result<Capture, DictationError> {
        let recording = self
            .ask(|reply| MicCommand::Finish { reply })
            .await
            .map_err(DictationError::Microphone)?;

        // `Recording` already carries the encoded WAV, the gate decision, and
        // the truncation flag, so this is a field copy rather than a conversion.
        Ok(Capture {
            wav: recording.wav,
            duration_ms: recording.duration_ms,
            gate: recording.gate,
            truncated: recording.truncated,
            microphone_lost: recording.device_lost,
        })
    }

    async fn cancel(&self) {
        let _ = self.ask(|reply| MicCommand::Cancel { reply }).await;
    }
}
