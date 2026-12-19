//! Prepare an import route and hold the selected local model through recognition.

use super::*;

impl MediaImportRuntime {
    /// The whisper server to send an import to, starting a new one if the
    /// recorded server has gone.
    ///
    /// The same rule dictation follows, and for a stronger reason: an import is
    /// often the only copy of a recording, so failing it against a dead port
    /// spends something that cannot be spent twice.
    ///
    /// With the import's use of the server (KNEG-414), taken before the port
    /// is read: a model change that is running is waited for, and none can
    /// begin until the import lets go of it.
    pub(super) async fn whisper_server(
        &self,
    ) -> Result<(WhisperServer, crate::local_model::ServerUse), MediaImportError> {
        let using = self
            .local_users
            .begin(crate::local_model::ServerUser::Import)
            .await;
        let recorded = self.local_port.read().ok().and_then(|held| *held);
        let port =
            crate::local_model::ensure_whisper(&self.policy, recorded, self.local_revive.as_ref())
                .await
                .map_err(|detail| MediaImportError::Transcription { detail })?;

        let model = self.local_model.read().ok().and_then(|held| held.clone());
        Ok((
            whisper_for_import(
                self.policy.clone(),
                port,
                model,
                self.local_speech
                    .finder(kw_audio_core::vad::Context::NoteRecording),
            ),
            using,
        ))
    }

    /// The local engine for an import: the same one dictation would use, and
    /// the import's use of the whisper server when that is the engine.
    pub(super) async fn local_engine(&self) -> Result<LocalEngine, MediaImportError> {
        match crate::local_asr::resolve(&self.local_sherpa) {
            Some(Ok(offline)) => Ok((Some(Box::new(offline)), None)),
            Some(Err(detail)) => Err(MediaImportError::RouteUnresolved { detail }),
            None => {
                let (server, using) = self.whisper_server().await?;
                Ok((
                    Some(
                        Box::new(server) as Box<dyn kw_transcription_core::local::LocalTranscriber>
                    ),
                    Some(using),
                ))
            }
        }
    }

    /// Resolve where a transcription would go right now -- the same setting
    /// and the same resolver dictation uses. Not cached: settings can change
    /// between imports.
    pub(super) async fn route_transport(&self) -> Result<Transport, MediaImportError> {
        crate::dictation::resolve_saved_route(&self.db)
            .await
            .map_err(|detail| MediaImportError::RouteUnresolved { detail })
    }

    /// Send `wav` down the existing transcription route. Not a second path to
    /// a provider: the same [`Executor`] and the same resolved [`Transport`]
    /// a dictation would use.
    pub(super) async fn prepare(&self) -> Result<PreparedImport, MediaImportError> {
        let transport = self.route_transport().await?;
        let (local, server_use) = if matches!(transport, Transport::Local { .. }) {
            self.local_engine().await?
        } else {
            (None, None)
        };
        Ok(PreparedImport {
            transport,
            local,
            server_use,
            upload_name: None,
        })
    }

    pub(super) async fn transcribe(
        &self,
        wav: Vec<u8>,
        prepared: PreparedImport,
    ) -> Result<kw_transcription_core::Transcript, MediaImportError> {
        // `_using` lives to the end of this function, so the import holds the
        // server until its request is answered (KNEG-414).
        let PreparedImport {
            transport,
            local,
            server_use: _using,
            ..
        } = prepared;
        let executor = Executor::new(&self.policy, self.credentials.as_ref());
        let executor = match &local {
            Some(engine) => executor.with_local(engine.as_ref()),
            None => executor,
        };

        // Byte count only -- see `Executor::post_multipart`'s own logging,
        // which this inherits. Never the audio, never the transcript.
        tracing::info!(bytes = wav.len(), "importing media for transcription");

        executor
            .transcribe(&transport, wav)
            .await
            .map_err(|err| MediaImportError::Transcription {
                detail: err.to_string(),
            })
    }
}
