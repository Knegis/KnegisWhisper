//! Construct the selected live provider and bind its local or remote resources.

use super::*;

impl MeetingRuntime {
    /// Build the provider for an already-resolved `client`.
    ///
    /// An exhaustive match on [`Client`], which is the point of it being data: a
    /// new client stops this compiling until it says how to build one, and a
    /// provider with no client cannot reach here at all. Resolving the id to a
    /// `Client` is the caller's job now, because `start` also needs it to look
    /// up the credential slot before this is called.
    pub(super) async fn provider(
        &self,
        client: Client,
        events: mpsc::UnboundedSender<TranscriptEvent>,
    ) -> Result<ProviderBuild, String> {
        match client {
            Client::LocalWindow => {
                // Before the port is read: a model change that is running is
                // waited for, so the windows go to the new model's server, and
                // none can begin while they go to it (KNEG-414). With a model
                // chosen for meetings, that model is loaded first.
                let model_loan = chosen_meeting_model(&self.db)
                    .await
                    .map(|model| self.meeting_server.loan(model));
                let using = match &model_loan {
                    Some(loan) => self.meeting_server.begin_on(loan.model_id()).await?,
                    None => {
                        self.local
                            .users
                            .begin(crate::local_model::ServerUser::Meeting)
                            .await
                    }
                };
                let recorded =
                    *self.local.port.read().map_err(|_| {
                        "the local model server's state could not be read".to_owned()
                    })?;
                // Started here when it is not running, as dictation and media
                // import already do (KNEG-387). Until this, Start failed with
                // "the local model server is not running" while the page said
                // Ready, because the provider needs no key and so was listed as
                // available.
                let port = crate::local_model::ensure_whisper(
                    &self.policy,
                    recorded,
                    self.local_revive.as_ref(),
                )
                .await
                .map_err(|err| format!("the local model server could not be started: {err}"))?;
                let model = self
                    .local
                    .model
                    .read()
                    .map_err(|_| "the local model could not be read".to_owned())?
                    .clone();

                let server = kw_transcription_core::local::WhisperServer::new(
                    self.policy.clone(),
                    port,
                    model,
                );
                Ok(ProviderBuild {
                    server_use: Some(using),
                    model_loan,
                    ..ProviderBuild::without_stream_lease(Box::new(local_window_provider(
                        server,
                        events,
                        self.local
                            .speech
                            .finder(kw_audio_core::vad::Context::Meeting),
                    )))
                })
            }
            Client::LocalStreaming => {
                // Started here rather than at launch: the model is 630 MB in
                // memory and a user who never records a meeting should never
                // pay for it. `start` is a no-op when the same model is
                // already up, which is what makes calling it per meeting
                // cheap.
                let model_id = kw_storage::settings::get_or(
                    self.db.pool(),
                    crate::sherpa_stream::STREAM_MODEL_KEY,
                    String::new(),
                )
                .await
                .unwrap_or_default();
                if model_id.is_empty() {
                    return Err("no streaming model is chosen. Pick one under Settings > \
                                Transcription > Local."
                        .to_owned());
                }

                let (port, stream_lease) = self.stream.start(&model_id).await?;
                Ok(ProviderBuild {
                    provider: Box::new(
                        kw_meeting_core::nemotron_socket::LocalStreaming::new(
                            self.policy.clone(),
                            port,
                        )
                        .with_live_events(events),
                    ),
                    stream_lease: Some(stream_lease),
                    server_use: None,
                    model_loan: None,
                })
            }
            Client::OpenAiRealtime => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::openai_socket::OpenAiRealtime::new(Arc::clone(&self.credentials))
                    .with_live_events(events),
            ))),
            Client::AssemblyAi => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::assemblyai_socket::AssemblyAiRealtime::new(Arc::clone(
                    &self.credentials,
                ))
                .with_live_events(events),
            ))),
            Client::DeepgramRealtime => Ok(ProviderBuild::without_stream_lease(Box::new(
                kw_meeting_core::deepgram_socket::DeepgramRealtime::new(Arc::clone(
                    &self.credentials,
                ))
                .with_live_events(events),
            ))),
        }
    }
}
