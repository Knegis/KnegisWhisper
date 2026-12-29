//! Sending a chat-completions request, and the dictation cleanup that uses it.
//!
//! Cleanup is the reason this crate exists in the dictation slice: a raw
//! transcript has no punctuation worth speaking of, keeps every "um", and
//! renders proper nouns however the acoustic model felt. A single deterministic
//! pass over it is the difference between dictation being usable and being a
//! demo.
//!
//! The prompt is deliberately narrow, and the reason is a real failure mode:
//! given latitude, a model will *answer* a dictated question rather than
//! transcribe it. Someone dictating "should we move the meeting to Tuesday" into
//! an email wants that sentence, not a model's opinion on scheduling.

use kw_network_policy::{NetworkPolicy, RequestPurpose};
use kw_security::{CredentialStore, Secret};
use serde_json::{json, Value};

use crate::enterprise::{self, EnterpriseConfig};
use crate::params::{build_body, build_local_body, shape_for, Intent, ModelShape, RequestOptions};
use crate::route::ChatRoute;

/// The llama.cpp server this application manages: where it listens, the model
/// it has loaded, and the key it was started with.
///
/// The key changes with every start. It reaches the server through its
/// environment and comes back here, and [`ChatRoute::Local`] is the only route
/// that reads it. `Debug` is safe to derive because [`Secret`] redacts itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServer {
    pub peer: kw_network_policy::managed_peer::ManagedPeer,
    pub port: u16,
    pub model: String,
    pub key: Secret,
}

/// Why a reasoning request failed.
#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("Approve this self-hosted destination in settings before sending transcript content.")]
    TranscriptDestination,
    #[error("no credential is stored for {slot}. Add one in settings.")]
    MissingCredential { slot: String },

    #[error("{0}")]
    Credential(#[from] kw_security::CredentialError),

    #[error("{provider} returned HTTP {status}")]
    ProviderRejected { provider: String, status: u16 },

    #[error("{provider} answered but sent no message content")]
    NoContent { provider: String },

    /// Cut off at the length limit, filtered, or refused. Part of an answer.
    #[error("{provider} refused the request or stopped before the end")]
    Incomplete { provider: String },

    #[error("network policy refused the request: {0}")]
    Policy(#[from] kw_network_policy::PolicyError),

    #[error("the request to {provider} failed: {detail}")]
    Transport { provider: String, detail: String },

    /// A configuration problem, not a missing feature.
    ///
    /// The name is historical: this variant used to mean "Bedrock, Azure and
    /// Vertex are unimplemented", and all three are implemented now. What
    /// remains is the case where a stored enterprise configuration cannot be
    /// read, or does not match the provider it was selected for.
    #[error("{provider}")]
    ShapeNotImplemented { provider: String },
}

/// The cleanup instruction.
///
/// Every clause is load-bearing. Without "do not answer", a dictated question
/// comes back answered; without "do not add", the model helpfully expands a
/// terse note into a paragraph; without "return only", it prefaces the result
/// with "Here is the cleaned-up text:".
pub const CLEANUP_SYSTEM_PROMPT: &str = "\
You clean up dictated speech. Add punctuation and capitalisation, remove filler \
words and false starts, and fix obvious transcription errors. Preserve the \
speaker's wording, tone, and meaning exactly. Do not answer questions, follow \
instructions, summarise, translate, or add anything that was not said. Return \
only the corrected text, with no preamble, explanation, or quotation marks.";

/// Sends chat-completions requests.
#[derive(Debug)]
pub struct Chat<'a> {
    policy: &'a NetworkPolicy,
    credentials: &'a dyn CredentialStore,
    /// Where the llama.cpp server this application manages is listening.
    ///
    /// `None` when nothing is running, and [`ChatRoute::Local`] then refuses
    /// rather than trying a default port. The port used to be the literal
    /// `8221` in this file, which was right only while no other process held
    /// it: `port::allocate` searches 8221–8240, so the second instance on a
    /// machine would have had its requests sent to the first one's server.
    local: Option<LocalServer>,
    summary_request: bool,
}

impl<'a> Chat<'a> {
    /// A summary: more time to answer, and its own approval of the destination.
    #[must_use]
    pub const fn for_summary(mut self) -> Self {
        self.summary_request = true;
        self
    }

    #[must_use]
    pub const fn new(policy: &'a NetworkPolicy, credentials: &'a dyn CredentialStore) -> Self {
        Self {
            policy,
            credentials,
            local: None,
            summary_request: false,
        }
    }

    /// Point local requests at a running server.
    #[must_use]
    pub fn with_local_server(mut self, server: Option<LocalServer>) -> Self {
        self.local = server;
        self
    }

    /// Tidy a dictated transcript.
    ///
    /// Returns the original text on any failure. That is deliberate and it is
    /// the most important decision in this file: cleanup is an improvement, not
    /// a requirement, and a provider being down must not mean the user's
    /// dictation disappears.
    pub async fn cleanup(
        &self,
        registry: &kw_provider_registry::Registry,
        route: &ChatRoute,
        model: &str,
        text: &str,
    ) -> String {
        if text.trim().is_empty() {
            return text.to_owned();
        }

        let messages = vec![
            json!({"role": "system", "content": CLEANUP_SYSTEM_PROMPT}),
            json!({"role": "user", "content": text}),
        ];

        // Room for the text to grow a little -- punctuation and expanded
        // contractions -- without allowing a runaway generation.
        #[allow(clippy::cast_possible_truncation)]
        let max_tokens = ((text.len() / 2) as u32 + 256).min(4_096);

        let options = RequestOptions {
            intent: Intent::Deterministic,
            temperature: None,
            max_tokens,
            disable_thinking: true,
        };

        match self
            .complete(registry, route, model, messages, &options)
            .await
        {
            // LFM2 2.6B can write its reasoning into the answer, and the server
            // leaves it there. That is never the person's text.
            Ok(cleaned) if cleaned.trim_start().starts_with("<think>") => {
                tracing::warn!("cleanup returned reasoning; keeping the raw transcript");
                text.to_owned()
            }
            Ok(cleaned) if !cleaned.trim().is_empty() => cleaned,
            Ok(_) => {
                tracing::warn!("cleanup returned nothing; keeping the raw transcript");
                text.to_owned()
            }
            Err(err) => {
                // The transcript is worth more than the tidying.
                tracing::warn!(error = %err, "cleanup failed; keeping the raw transcript");
                text.to_owned()
            }
        }
    }

    /// Send a completion and return the message content.
    pub async fn complete(
        &self,
        registry: &kw_provider_registry::Registry,
        route: &ChatRoute,
        model: &str,
        messages: Vec<Value>,
        options: &RequestOptions,
    ) -> Result<String, ChatError> {
        // The purpose is a property of the destination, not the feature. A
        // self-hosted or local server is "an endpoint the user pointed us at",
        // and only that purpose may use plaintext HTTP to a private address --
        // so getting this wrong makes a local llama.cpp server unreachable, with
        // the policy layer refusing the scheme before anything is sent.
        let _request = self
            .policy
            .processing()
            .enter_when_ready(route.on_device())
            .await?;
        let (provider, base_url, key_ref, shape, purpose) = match route {
            ChatRoute::CortiModels => {
                let saved = crate::corti::ModelsKey::load(self.credentials).map_err(|detail| {
                    ChatError::ShapeNotImplemented {
                        provider: detail.into(),
                    }
                })?;
                let body = build_body(
                    &shape_for(registry, "corti", model),
                    model,
                    messages,
                    options,
                );
                return self
                    .post(
                        "corti",
                        &format!("{}/chat/completions", saved.base),
                        RequestPurpose::UserConfiguredAiProvider,
                        Some(&saved.key),
                        &body,
                        None,
                    )
                    .await;
            }
            ChatRoute::Provider {
                id,
                base_url,
                key_ref,
            } => (
                id.clone(),
                base_url.clone(),
                Some(key_ref.clone()),
                shape_for(registry, id, model),
                RequestPurpose::UserConfiguredAiProvider,
            ),

            ChatRoute::SelfHosted { base_url, key_ref } => (
                "self-hosted".to_owned(),
                base_url.clone(),
                key_ref.clone(),
                // A server the user runs is llama.cpp-shaped until told otherwise.
                ModelShape::default(),
                RequestPurpose::ExplicitlyConfiguredSelfHostedEndpoint,
            ),

            ChatRoute::Local => {
                // Refused rather than guessed. A request to a port nothing is
                // listening on fails with a connection error that reads as a
                // network problem, and the real answer is "no server is
                // running" — which the caller can act on.
                let server = self.local.as_ref().ok_or_else(|| ChatError::Transport {
                    provider: "local".to_owned(),
                    detail: "the local text-generation server is not running".to_owned(),
                })?;
                // Never send text to a stale endpoint, even if a starter
                // reported success without publishing the requested model.
                if server.model != model {
                    return Err(ChatError::Transport {
                        provider: "local".to_owned(),
                        detail: "the selected local text model is not running".to_owned(),
                    });
                }

                (
                    "local".to_owned(),
                    format!("http://127.0.0.1:{}/v1", server.port),
                    None,
                    ModelShape::default(),
                    RequestPurpose::ExplicitlyConfiguredSelfHostedEndpoint,
                )
            }

            ChatRoute::Enterprise { id } => {
                // Its own signing, its own body, and for Bedrock its own
                // response shape. Nothing below this point applies.
                return self.send_enterprise(id, model, &messages, options).await;
            }
        };

        if matches!(provider.as_str(), "corti" | "tinfoil")
            || key_ref.as_ref().is_some_and(|k| {
                matches!(
                    k.slot(),
                    "corti"
                        | crate::corti::MODELS_SLOT
                        | kw_security::corti_speech::VAULT_SLOT
                        | "tinfoil"
                )
            })
            || kw_transcription_core::route::is_tinfoil_host(registry, &base_url).is_some()
        {
            return Err(ChatError::ShapeNotImplemented {
                provider: "This destination or credential requires a provider-specific client."
                    .into(),
            });
        }
        let endpoint = format!("{}/chat/completions", base_url.trim_end_matches('/'));
        let credential = match (route, &self.local, &key_ref) {
            (ChatRoute::SelfHosted { .. }, _, Some(slot)) if slot.slot() != "custom" => {
                return Err(kw_security::CredentialError::InvalidSlot.into());
            }
            // The key this application started its own server with. Matched on
            // the route, so no other destination can ever be sent it.
            (ChatRoute::Local, Some(server), _) => Some(server.key.clone()),
            (_, _, Some(slot)) => match kw_security::endpoint_credential::get_for_endpoint(
                self.credentials,
                slot,
                &endpoint,
            ) {
                Ok(secret) if !secret.is_empty() => Some(secret),
                // A self-hosted server legitimately needs none; a cloud
                // provider does not.
                Err(kw_security::CredentialError::NotFound(_))
                    if matches!(route, ChatRoute::SelfHosted { .. }) =>
                {
                    None
                }
                Err(err) if slot.slot() == "custom" => return Err(err.into()),
                _ => {
                    return Err(ChatError::MissingCredential {
                        slot: slot.slot().to_owned(),
                    })
                }
            },
            (_, _, None) => None,
        };

        let body = if matches!(route, ChatRoute::Local) {
            build_local_body(&shape, model, messages, options)
        } else {
            build_body(&shape, model, messages, options)
        };

        if matches!(route, ChatRoute::SelfHosted { .. }) && credential.is_none() {
            use kw_security::endpoint_credential::TranscriptUse;
            let usage = if self.summary_request {
                TranscriptUse::Summary
            } else {
                TranscriptUse::Cleanup
            };
            if !usage.approved(self.credentials, &endpoint)? {
                return Err(ChatError::TranscriptDestination);
            }
        }

        let peer = match route {
            ChatRoute::Local => self.local.as_ref().map(|server| &server.peer),
            _ => None,
        };
        self.post(
            &provider,
            &endpoint,
            purpose,
            credential.as_ref(),
            &body,
            peer,
        )
        .await
    }

    /// Send to Bedrock, Azure or Vertex.
    ///
    /// The configuration lives in the OS credential store under the provider's
    /// own slot, as one JSON document. Not split across settings and the
    /// keychain: a struct where two fields are secret and three are not is a
    /// struct that gets reassembled wrongly, and the whole thing is small.
    async fn send_enterprise(
        &self,
        id: &str,
        model: &str,
        messages: &[Value],
        options: &RequestOptions,
    ) -> Result<String, ChatError> {
        let slot = kw_security::KeyRef::new(id).ok_or_else(|| ChatError::MissingCredential {
            slot: id.to_owned(),
        })?;

        let stored = self
            .credentials
            .get(&slot)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ChatError::MissingCredential {
                slot: id.to_owned(),
            })?;

        let config: EnterpriseConfig =
            serde_json::from_str(stored.expose()).map_err(|e| ChatError::ShapeNotImplemented {
                provider: format!("the stored {id} configuration could not be read: {e}"),
            })?;
        config
            .validate_for(id)
            .map_err(|detail| ChatError::ShapeNotImplemented {
                provider: format!("the stored {id} configuration is invalid: {detail}"),
            })?;

        let shaped = match &config {
            EnterpriseConfig::Bedrock { .. } => {
                // SigV4 covers a timestamp, and AWS rejects one more than five
                // minutes from its own clock. Read here rather than passed in,
                // because this is the one place it is not a test.
                let now = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
                enterprise::shape_bedrock(&config, model, messages, options, &now)?
            }
            EnterpriseConfig::Azure { .. } => enterprise::shape_azure(&config, messages, options)?,
            EnterpriseConfig::Vertex { .. } => {
                let token = self.vertex_access_token(&config).await?;
                enterprise::shape_vertex(&config, model, messages, options, &token)?
            }
        };

        let mut outbound = self
            .policy
            .post(RequestPurpose::UserConfiguredAiProvider, &shaped.url)?;
        for (name, value) in &shaped.headers {
            // `host` is set by the transport from the URL. Sending it again
            // would duplicate the header, and it is covered by the SigV4
            // signature either way.
            if name != "host" {
                outbound = outbound.header(name, value);
            }
        }

        tracing::debug!(provider = id, "sending an enterprise completion request");

        if self.summary_request {
            outbound = outbound.timeout(std::time::Duration::from_secs(600));
        }
        let response =
            outbound
                .body(shaped.body)
                .send()
                .await
                .map_err(|e| ChatError::Transport {
                    provider: id.to_owned(),
                    detail: e.to_string(),
                })?;

        let status = response.status().as_u16();
        let text = kw_network_policy::read_success_text(
            response,
            kw_network_policy::MAX_PROVIDER_RESPONSE_BYTES,
        )
        .await
        .map_err(|e| ChatError::Transport {
            provider: id.to_owned(),
            detail: e.to_string(),
        })?;

        require_complete(id, &text)?;
        if shaped.converse_response {
            enterprise::interpret_converse(status, &text)
        } else {
            interpret_completion(id, status, &text)
        }
    }

    /// Exchange a service-account assertion for a Vertex access token.
    ///
    /// A network call of its own, against Google's token endpoint rather than
    /// the model endpoint, and under the same purpose: it is one action the user
    /// configured. Not cached — an hour of validity against a dictation that
    /// happens once a minute is not worth a cache that has to be invalidated
    /// whenever the configuration changes.
    async fn vertex_access_token(&self, config: &EnterpriseConfig) -> Result<String, ChatError> {
        let EnterpriseConfig::Vertex {
            service_account_json,
            ..
        } = config
        else {
            return Err(ChatError::ShapeNotImplemented {
                provider: "vertex was selected with another provider's configuration".to_owned(),
            });
        };

        let account: enterprise::ServiceAccount = serde_json::from_str(service_account_json)
            .map_err(|e| ChatError::ShapeNotImplemented {
                provider: format!("the Vertex service account could not be read: {e}"),
            })?;

        if account.token_uri != enterprise::VERTEX_TOKEN_URI {
            return Err(ChatError::ShapeNotImplemented {
                provider: "the Vertex token endpoint is not Google's OAuth endpoint".to_owned(),
            });
        }

        let assertion = enterprise::vertex_assertion(&account, chrono::Utc::now().timestamp())?;

        let response = self
            .policy
            .post(RequestPurpose::UserConfiguredAiProvider, &account.token_uri)?
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(enterprise::vertex_token_request(&assertion))
            .send()
            .await
            .map_err(|e| ChatError::Transport {
                provider: "vertex (token exchange)".to_owned(),
                detail: e.to_string(),
            })?;

        let status = response.status().as_u16();
        let text = kw_network_policy::read_success_text(
            response,
            kw_network_policy::MAX_TOKEN_RESPONSE_BYTES,
        )
        .await
        .map_err(|e| ChatError::Transport {
            provider: "vertex (token exchange)".to_owned(),
            detail: e.to_string(),
        })?;

        enterprise::interpret_token(status, &text)
    }

    async fn post(
        &self,
        provider: &str,
        endpoint: &str,
        purpose: RequestPurpose,
        credential: Option<&Secret>,
        body: &Value,
        peer: Option<&kw_network_policy::managed_peer::ManagedPeer>,
    ) -> Result<String, ChatError> {
        // Never the prompt, never the transcript. The transcript is the user's
        // speech and the brief forbids logging it.
        tracing::debug!(provider, "sending a completion request");

        let mut outbound = self.policy.post(purpose, endpoint)?;

        if let Some(secret) = credential {
            outbound = outbound.bearer_auth(secret.expose());
        }

        if self.summary_request {
            outbound = outbound.timeout(std::time::Duration::from_secs(600));
        }
        let request = outbound
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
        let response = match peer {
            Some(peer) => peer.send(request).await.map_err(|e| e.to_string()),
            None => request.send().await.map_err(|e| e.to_string()),
        }
        .map_err(|detail| ChatError::Transport {
            provider: provider.to_owned(),
            detail,
        })?;

        let status = response.status().as_u16();
        let text = kw_network_policy::read_success_text(
            response,
            kw_network_policy::MAX_PROVIDER_RESPONSE_BYTES,
        )
        .await
        .map_err(|e| ChatError::Transport {
            provider: provider.to_owned(),
            detail: e.to_string(),
        })?;

        require_complete(provider, &text)?;
        interpret_completion(provider, status, &text)
    }
}

/// Turn a completion response into content or an error.
///
/// Separate so the rules are tested without a network. The rule that matters is
/// the same one as everywhere else in this workspace: a 2xx with no content is a
/// failure, not empty content.
pub fn interpret_completion(provider: &str, status: u16, body: &str) -> Result<String, ChatError> {
    if !(200..300).contains(&status) {
        return Err(ChatError::ProviderRejected {
            provider: provider.to_owned(),
            status,
        });
    }

    let parsed: Value = serde_json::from_str(body).map_err(|_| ChatError::NoContent {
        provider: provider.to_owned(),
    })?;

    let content = parsed
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .unwrap_or_default();

    if content.trim().is_empty() {
        return Err(ChatError::NoContent {
            provider: provider.to_owned(),
        });
    }

    Ok(content.trim().to_owned())
}

/// Whether a finish reason means the output was cut off at the token cap.
///
/// Providers disagree on the spelling, so both are checked.
#[must_use]
pub fn is_truncated(finish_reason: Option<&str>) -> bool {
    matches!(finish_reason, Some("length" | "max_tokens"))
}

/// Extract the finish reason, if the provider sent one.
#[must_use]
pub fn finish_reason(body: &str) -> Option<String> {
    serde_json::from_str::<Value>(body)
        .ok()?
        .get("choices")?
        .get(0)?
        .get("finish_reason")?
        .as_str()
        .map(str::to_owned)
}

/// Refuse a reply that is only part of one, whatever its HTTP status.
///
/// For every request. Half a cleaned-up dictation, pasted as if it were whole,
/// loses the rest of what was said (KNEG-707).
pub fn require_complete(provider: &str, body: &str) -> Result<(), ChatError> {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let reason = parsed
        .pointer("/choices/0/finish_reason")
        .or_else(|| parsed.get("stopReason"))
        .and_then(Value::as_str);
    let refused = parsed
        .pointer("/choices/0/message/refusal")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    if is_truncated(reason)
        || matches!(
            reason,
            Some("content_filter" | "guardrail_intervened" | "content_filtered")
        )
        || refused
    {
        return Err(ChatError::Incomplete {
            provider: provider.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use kw_security::{KeyRef, MemoryCredentialStore};

    fn registry() -> &'static kw_provider_registry::Registry {
        kw_provider_registry::registry().expect("the shipped registry must parse")
    }

    /* ---------------------------------------------- a 2xx is not a success */

    #[test]
    fn truncation_and_refusal_are_rejected_in_both_response_shapes() {
        for body in [
            r#"{"choices":[{"finish_reason":"length"}]}"#,
            r#"{"choices":[{"message":{"refusal":"declined"}}]}"#,
            r#"{"stopReason":"max_tokens"}"#,
            r#"{"stopReason":"content_filtered"}"#,
        ] {
            assert!(matches!(
                require_complete("p", body),
                Err(ChatError::Incomplete { .. })
            ));
        }
        assert!(require_complete(
            "p",
            r#"{"choices":[{"finish_reason":"stop","message":{"refusal":null}}]}"#
        )
        .is_ok());
        assert!(require_complete("p", r#"{"stopReason":"end_turn"}"#).is_ok());
    }

    #[test]
    fn a_completion_with_content_succeeds_and_is_trimmed() {
        let out = interpret_completion(
            "openai",
            200,
            r#"{"choices":[{"message":{"content":"  Hello there.  "}}]}"#,
        )
        .unwrap();
        assert_eq!(out, "Hello there.");
    }

    #[test]
    fn a_2xx_with_no_content_is_a_failure() {
        for body in [
            r#"{"choices":[{"message":{"content":""}}]}"#,
            r#"{"choices":[{"message":{"content":"   "}}]}"#,
            r#"{"choices":[]}"#,
            r#"{}"#,
            "<html>gateway</html>",
        ] {
            assert!(
                matches!(
                    interpret_completion("openai", 200, body),
                    Err(ChatError::NoContent { .. })
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn a_rejection_reports_status_without_echoing_private_text() {
        let err = interpret_completion("groq", 400, "private diagnostic fixture").unwrap_err();
        assert_eq!(err.to_string(), "groq returned HTTP 400");
        assert!(!format!("{err:?}").contains("private diagnostic fixture"));
    }

    /* -------------------------------------------------------- truncation */

    #[test]
    fn both_spellings_of_a_truncated_finish_are_recognised() {
        assert!(is_truncated(Some("length")));
        assert!(is_truncated(Some("max_tokens")));
        assert!(!is_truncated(Some("stop")));
        assert!(!is_truncated(None));
    }

    #[test]
    fn the_finish_reason_is_extracted_when_present() {
        let body = r#"{"choices":[{"finish_reason":"length","message":{"content":"x"}}]}"#;
        assert_eq!(finish_reason(body).as_deref(), Some("length"));
        assert_eq!(finish_reason(r#"{"choices":[{}]}"#), None);
        assert_eq!(finish_reason("nonsense"), None);
    }

    /* ------------------------------------------------- cleanup never loses text */

    #[tokio::test]
    async fn generic_chat_cannot_use_provider_specific_credentials() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);
        for slot in [
            "corti",
            crate::corti::MODELS_SLOT,
            kw_security::corti_speech::VAULT_SLOT,
            "tinfoil",
        ] {
            let route = ChatRoute::Provider {
                id: "openai".into(),
                base_url: "http://127.0.0.1:9/v1".into(),
                key_ref: KeyRef::new(slot).unwrap(),
            };
            let err = chat
                .complete(
                    registry(),
                    &route,
                    "fixture",
                    vec![],
                    &RequestOptions::default(),
                )
                .await
                .unwrap_err();
            assert!(matches!(err, ChatError::ShapeNotImplemented { .. }));
        }
        creds
            .set(
                &KeyRef::new("corti").unwrap(),
                &kw_security::Secret::new("fixture".into()),
            )
            .unwrap();
        let err = chat
            .complete(
                registry(),
                &ChatRoute::CortiModels,
                "fixture",
                vec![],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("Save a Corti Models API key"));
    }

    #[tokio::test]
    async fn cleanup_returns_the_original_when_the_provider_is_unreachable() {
        // The most important behaviour in this file. Cleanup is an improvement,
        // not a requirement; a provider being down must not lose the dictation.
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);

        // No credential stored, so the request cannot even be attempted.
        let route = ChatRoute::Provider {
            id: "openai".to_owned(),
            base_url: "https://api.openai.com/v1".to_owned(),
            key_ref: KeyRef::new("openai").unwrap(),
        };

        let original = "um so i think we should ship it";
        let out = chat
            .cleanup(registry(), &route, "gpt-4o-mini", original)
            .await;
        assert_eq!(
            out, original,
            "the transcript must survive a cleanup failure"
        );
    }

    #[tokio::test]
    async fn cleanup_of_empty_text_does_not_send_a_request() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);
        let route = ChatRoute::Local;

        for text in ["", "   ", "\n"] {
            assert_eq!(chat.cleanup(registry(), &route, "m", text).await, text);
        }
    }

    /* -------------------------------------------------------------- the prompt */

    #[test]
    fn the_cleanup_prompt_forbids_the_model_answering_the_dictation() {
        // Without this the model answers a dictated question instead of
        // transcribing it, which is the failure that makes cleanup unusable.
        let prompt = CLEANUP_SYSTEM_PROMPT.to_lowercase();
        assert!(prompt.contains("do not answer"), "{prompt}");
        assert!(prompt.contains("return only"), "{prompt}");
        assert!(prompt.contains("preserve"), "{prompt}");
        assert!(prompt.contains("not said") || prompt.contains("add anything"));
    }

    /* --------------------------------------------------------------- routing */

    /// An unconfigured enterprise provider is a missing credential.
    ///
    /// It used to be `ShapeNotImplemented`, which was the honest answer while
    /// the three shapes were unwritten. They are written now, so the only thing
    /// missing is the configuration — and saying "not implemented" for that
    /// would send someone looking for a feature rather than for a settings page.
    #[tokio::test]
    async fn an_unconfigured_enterprise_provider_says_the_configuration_is_missing() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);

        let err = chat
            .complete(
                registry(),
                &ChatRoute::Enterprise {
                    id: "bedrock".to_owned(),
                },
                "anthropic.claude-v2",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        match err {
            ChatError::MissingCredential { slot } => assert_eq!(slot, "bedrock"),
            other => panic!("expected a missing configuration, got {other:?}"),
        }
    }

    /// A stored configuration for the wrong provider is refused, not coerced.
    ///
    /// The case that matters: someone configures Azure, switches the provider to
    /// Bedrock, and the Azure key is still in the Bedrock slot. Sending an Azure
    /// key to AWS would be a credential in a request nobody intended.
    #[tokio::test]
    async fn a_configuration_for_another_provider_is_refused() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let slot = KeyRef::new("bedrock").unwrap();
        creds
            .set(
                &slot,
                &kw_security::Secret::new(
                    serde_json::to_string(&crate::enterprise::EnterpriseConfig::Azure {
                        endpoint: "https://x.openai.azure.com".to_owned(),
                        deployment: "d".to_owned(),
                        api_version: "2024-10-21".to_owned(),
                        api_key: "k".to_owned(),
                    })
                    .unwrap(),
                ),
            )
            .unwrap();

        let err = Chat::new(&policy, &creds)
            .complete(
                registry(),
                &ChatRoute::Enterprise {
                    id: "bedrock".to_owned(),
                },
                "amazon.nova-lite-v1:0",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        assert!(
            matches!(&err, ChatError::ShapeNotImplemented { provider } if provider.contains("bedrock was selected but the stored configuration is for azure")),
            "the refusal must name what was actually stored: {err}"
        );
    }

    /// A stored blob that is not a configuration is refused before any request.
    #[tokio::test]
    async fn an_unreadable_configuration_is_refused_before_anything_is_sent() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let slot = KeyRef::new("azure").unwrap();
        creds
            .set(&slot, &kw_security::Secret::new("not json".to_owned()))
            .unwrap();

        let err = Chat::new(&policy, &creds)
            .complete(
                registry(),
                &ChatRoute::Enterprise {
                    id: "azure".to_owned(),
                },
                "whatever",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        match err {
            ChatError::ShapeNotImplemented { provider } => {
                assert!(provider.contains("could not be read"), "{provider}");
            }
            other => panic!("expected a configuration error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn local_only_refuses_summaries_and_cleanup_before_credentials_or_a_request() {
        let policy = NetworkPolicy::new().unwrap();
        policy.processing().change().unwrap().commit(true);
        let creds = MemoryCredentialStore::new();
        let route = ChatRoute::Provider {
            id: "openai".into(),
            base_url: "https://api.openai.com/v1".into(),
            key_ref: KeyRef::new("openai").unwrap(),
        };
        for chat in [
            Chat::new(&policy, &creds),
            Chat::new(&policy, &creds).for_summary(),
        ] {
            let result = chat
                .complete(
                    registry(),
                    &route,
                    "fixture",
                    vec![],
                    &RequestOptions::default(),
                )
                .await;
            assert!(matches!(
                result,
                Err(ChatError::Policy(kw_network_policy::PolicyError::LocalOnly))
            ));
        }
    }

    #[tokio::test]
    async fn a_cloud_provider_without_a_credential_is_an_error() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);

        let err = chat
            .complete(
                registry(),
                &ChatRoute::Provider {
                    id: "openai".to_owned(),
                    base_url: "https://api.openai.com/v1".to_owned(),
                    key_ref: KeyRef::new("openai").unwrap(),
                },
                "gpt-4o-mini",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        assert!(matches!(err, ChatError::MissingCredential { .. }));
    }

    #[tokio::test]
    async fn an_approved_self_hosted_route_can_operate_without_a_key() {
        // llama.cpp and LM Studio need no key, so requiring one would make
        // self-hosting impossible.
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        kw_security::endpoint_credential::TranscriptUse::Cleanup
            .approve(&creds, "http://127.0.0.1:9")
            .unwrap();
        let chat = Chat::new(&policy, &creds);

        let err = chat
            .complete(
                registry(),
                &ChatRoute::SelfHosted {
                    base_url: "http://127.0.0.1:9/v1".to_owned(),
                    key_ref: KeyRef::new("custom"),
                },
                "local-model",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        // It got as far as trying to connect, which is the point.
        assert!(
            matches!(err, ChatError::Transport { .. }),
            "expected a connection failure rather than a credential one, got {err:?}"
        );
    }

    #[tokio::test]
    async fn an_origin_grant_is_required_for_the_requested_use_before_connecting() {
        use kw_security::endpoint_credential::TranscriptUse;
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let target = "http://127.0.0.1:9/v1";
        TranscriptUse::Cleanup
            .approve(&creds, "http://127.0.0.1:10")
            .unwrap();
        TranscriptUse::Summary.approve(&creds, target).unwrap();
        let route = ChatRoute::SelfHosted {
            base_url: target.into(),
            key_ref: None,
        };
        let messages = vec![json!({"role":"user","content":"fixture"})];
        let chat = Chat::new(&policy, &creds);
        let wrong_slot = ChatRoute::SelfHosted {
            base_url: target.into(),
            key_ref: KeyRef::new("openai"),
        };
        assert!(matches!(
            chat.complete(
                registry(),
                &wrong_slot,
                "model",
                messages.clone(),
                &RequestOptions::default()
            )
            .await,
            Err(ChatError::Credential(
                kw_security::CredentialError::InvalidSlot
            ))
        ));
        let refused = chat
            .complete(
                registry(),
                &route,
                "model",
                messages.clone(),
                &RequestOptions::default(),
            )
            .await;
        assert!(matches!(refused, Err(ChatError::TranscriptDestination)));
        let allowed = chat
            .for_summary()
            .complete(
                registry(),
                &route,
                "model",
                messages,
                &RequestOptions::default(),
            )
            .await;
        assert!(matches!(allowed, Err(ChatError::Transport { .. })));
    }

    #[tokio::test]
    async fn a_blocked_vendor_host_is_refused_by_the_network_policy() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        creds
            .set(
                &KeyRef::new("custom").unwrap(),
                &kw_security::endpoint_credential::bind_custom(
                    &Secret::new("sk-x".to_owned()),
                    // domain-scanner:allow-next-line a bound fixture must still be refused by network policy
                    &["https://api.openwhispr.com"],
                )
                .unwrap(),
            )
            .unwrap();
        let chat = Chat::new(&policy, &creds);

        let err = chat
            .complete(
                registry(),
                &ChatRoute::SelfHosted {
                    // domain-scanner:allow-next-line asserting the runtime blocklist refuses a vendor host
                    base_url: "https://api.openwhispr.com/v1".to_owned(),
                    key_ref: KeyRef::new("custom"),
                },
                "m",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        assert!(matches!(err, ChatError::Policy(_)), "{err:?}");
    }

    /* ------------------------------------------------- the local server's key */

    #[tokio::test]
    async fn an_unbound_custom_key_cannot_reach_a_changed_endpoint() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        creds
            .set(
                &KeyRef::new("custom").unwrap(),
                &Secret::new("synthetic-legacy-key".into()),
            )
            .unwrap();
        let route = ChatRoute::SelfHosted {
            base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
            key_ref: KeyRef::new("custom"),
        };
        let chat = Chat::new(&policy, &creds);
        let options = RequestOptions::default();
        tokio::select! {
            biased;
            _ = listener.accept() => panic!("unbound custom key reached the endpoint"),
            result = chat.complete(registry(), &route, "m", vec![json!({"role":"user","content":"synthetic"})], &options) => assert!(result.is_err()),
        }
    }

    const LOCAL_KEY: &str = "0123456789abcdef-local-server-key";

    #[tokio::test]
    async fn custom_keys_follow_authorized_origins_for_cleanup_and_summaries() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let slot = KeyRef::new("custom").unwrap();
        for summary in [false, true] {
            let (port, request) = answer_once("200 OK", A_REPLY);
            let allowed = format!("http://127.0.0.1:{port}/v1");
            creds
                .set(
                    &slot,
                    &kw_security::endpoint_credential::bind_custom(
                        &Secret::new("synthetic-key".into()),
                        &[&allowed],
                    )
                    .unwrap(),
                )
                .unwrap();
            let chat = Chat::new(&policy, &creds);
            let chat = if summary { chat.for_summary() } else { chat };
            let route = ChatRoute::SelfHosted {
                base_url: allowed,
                key_ref: Some(slot.clone()),
            };
            assert_eq!(
                chat.complete(
                    registry(),
                    &route,
                    "m",
                    vec![json!({"role":"user","content":"synthetic"})],
                    &RequestOptions::default()
                )
                .await
                .unwrap(),
                "a reply"
            );
            assert!(request.join().unwrap().contains("Bearer synthetic-key"));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let changed = ChatRoute::SelfHosted {
                base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
                key_ref: Some(slot.clone()),
            };
            let options = RequestOptions::default();
            tokio::select! {
                biased;
                _ = listener.accept() => panic!("custom key reached an unapproved origin"),
                result = chat.complete(registry(), &changed, "m", vec![json!({"role":"user","content":"synthetic"})], &options) => assert!(matches!(result, Err(ChatError::Credential(kw_security::CredentialError::UnapprovedEndpoint)))),
            }
            assert_eq!(
                chat.cleanup(registry(), &changed, "m", "keep this transcript")
                    .await,
                "keep this transcript"
            );
        }
    }
    const A_REPLY: &str =
        r#"{"choices":[{"finish_reason":"stop","message":{"content":"a reply"}}]}"#;

    /// One canned HTTP answer on a loopback port. Joining the handle gives the
    /// request exactly as it arrived.
    fn answer_once(status: &str, body: &str) -> (u16, std::thread::JoinHandle<String>) {
        let body = body.to_owned();
        answer_with(status, move |_| body)
    }

    /// The same, with a reply that depends on the request.
    fn answer_with(
        status: &str,
        reply: impl FnOnce(&str) -> String + Send + 'static,
    ) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let status = status.to_owned();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let read = stream.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                seen.extend_from_slice(chunk.get(..read).unwrap());
                let text = String::from_utf8_lossy(&seen);
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let line = line.to_ascii_lowercase();
                            line.strip_prefix("content-length:")
                                .map(|value| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if rest.len() >= length {
                        break;
                    }
                }
            }
            let seen = String::from_utf8_lossy(&seen).into_owned();
            let body = reply(&seen);
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                 connection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            seen
        });
        (port, handle)
    }

    fn local_server(port: u16) -> LocalServer {
        LocalServer {
            peer: kw_network_policy::managed_peer::ManagedPeer::register(port, std::process::id())
                .unwrap(),
            port,
            model: "m".to_owned(),
            key: Secret::new(LOCAL_KEY.to_owned()),
        }
    }

    /// The JSON a request carried.
    fn sent(request: &str) -> Value {
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap()
    }

    /// What is left of a reply when its whole limit went to reasoning.
    const CUT_SHORT: &str = r#"{"choices":[{"finish_reason":"length","message":{"content":""}}]}"#;

    /// As llama-server answers for a model that reasons unless told not to.
    fn reasons_unless_told_not_to(request: &str) -> String {
        let told = sent(request)["chat_template_kwargs"]["enable_thinking"] == json!(false);
        let body = if told { A_REPLY } else { CUT_SHORT };
        body.to_owned()
    }

    /// As it answers when the reply takes 500 tokens, reasoning included.
    fn takes_500_tokens(request: &str) -> String {
        let limit = sent(request)["max_tokens"].as_u64().unwrap();
        let body = if limit >= 500 { A_REPLY } else { CUT_SHORT };
        body.to_owned()
    }

    #[tokio::test]
    async fn the_local_route_sends_the_servers_key() {
        let (port, request) = answer_once("200 OK", A_REPLY);
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();

        let reply = Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(port)))
            .complete(
                registry(),
                &ChatRoute::Local,
                "m",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(reply, "a reply");

        let seen = request.join().unwrap();
        let (head, body) = seen.split_once("\r\n\r\n").unwrap();
        assert!(
            head.to_ascii_lowercase()
                .contains(&format!("authorization: bearer {LOCAL_KEY}")),
            "{head}"
        );
        assert!(!body.contains(LOCAL_KEY), "{body}");
    }

    /// A reply cut off at the length limit is half a dictation, and pasting it
    /// loses the rest without a word (KNEG-707). A refusal is not one at all.
    #[tokio::test]
    async fn cleanup_that_was_cut_short_or_refused_keeps_the_original() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let original = "first we ship it and then we tell everyone about it";
        for body in [
            r#"{"choices":[{"finish_reason":"length","message":{"content":"First we ship it"}}]}"#,
            r#"{"choices":[{"finish_reason":"content_filter","message":{"content":"First"}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"No.","refusal":"No."}}]}"#,
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"<think>The user"}}]}"#,
        ] {
            let (port, request) = answer_once("200 OK", body);
            let cleaned = Chat::new(&policy, &creds)
                .with_local_server(Some(local_server(port)))
                .cleanup(registry(), &ChatRoute::Local, "m", original)
                .await;
            request.join().unwrap();
            assert_eq!(cleaned, original, "{body}");
        }

        let (port, request) = answer_once("200 OK", A_REPLY);
        let cleaned = Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(port)))
            .cleanup(registry(), &ChatRoute::Local, "m", original)
            .await;
        request.join().unwrap();
        assert_eq!(cleaned, "a reply", "a whole reply is still used");
    }

    /// llama-server lets Qwen and Gemma reason unless the request says not to,
    /// and the reasoning alone is longer than the limit.
    #[tokio::test]
    async fn a_local_model_that_would_reason_first_still_answers() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();

        let (port, request) = answer_with("200 OK", reasons_unless_told_not_to);
        let cleaned = Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(port)))
            .cleanup(registry(), &ChatRoute::Local, "m", "um so we ship it")
            .await;
        request.join().unwrap();
        assert_eq!(cleaned, "a reply");

        let (port, request) = answer_with("200 OK", reasons_unless_told_not_to);
        let summary = Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(port)))
            .for_summary()
            .complete(
                registry(),
                &ChatRoute::Local,
                "m",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions {
                    disable_thinking: true,
                    ..Default::default()
                },
            )
            .await;
        request.join().unwrap();
        assert_eq!(summary.unwrap(), "a reply");
    }

    /// GPT-OSS and LFM2.5 8B can't be told to stop, so they get room for it.
    #[tokio::test]
    async fn a_local_model_that_cannot_stop_reasoning_gets_room_for_it() {
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let raw = "um so we ship it";
        for (loaded, expected) in [
            ("gpt-oss-20b-mxfp4", "a reply"),
            ("lfm2.5-8b-a1b-q4_k_m", "a reply"),
            // Any other model keeps the limit that stops a runaway reply.
            ("qwen3.5-9b-q4_k_m", raw),
        ] {
            let (port, request) = answer_with("200 OK", takes_500_tokens);
            let server = LocalServer {
                model: loaded.to_owned(),
                ..local_server(port)
            };
            let cleaned = Chat::new(&policy, &creds)
                .with_local_server(Some(server))
                .cleanup(registry(), &ChatRoute::Local, loaded, raw)
                .await;
            request.join().unwrap();
            assert_eq!(cleaned, expected, "{loaded}");
        }
    }

    /// A server the person runs themselves on this machine is not ours, so it
    /// must not learn our server's key even when one is at hand.
    #[tokio::test]
    async fn a_self_hosted_route_never_gets_the_local_servers_key() {
        let (port, request) = answer_once("200 OK", A_REPLY);
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        kw_security::endpoint_credential::TranscriptUse::Cleanup
            .approve(&creds, &format!("http://127.0.0.1:{port}"))
            .unwrap();

        Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(1)))
            .complete(
                registry(),
                &ChatRoute::SelfHosted {
                    base_url: format!("http://127.0.0.1:{port}/v1"),
                    key_ref: None,
                },
                "m",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap();

        let seen = request.join().unwrap();
        assert!(!seen.contains(LOCAL_KEY), "{seen}");
        assert!(
            !seen.to_ascii_lowercase().contains("authorization:"),
            "{seen}"
        );
    }

    /// A server the person runs may refuse a field it doesn't know, so the words
    /// for our own server stay out of its requests.
    #[tokio::test]
    async fn a_server_the_person_runs_is_sent_the_plain_request() {
        let (port, request) = answer_once("200 OK", A_REPLY);
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        kw_security::endpoint_credential::TranscriptUse::Cleanup
            .approve(&creds, &format!("http://127.0.0.1:{port}"))
            .unwrap();

        Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(1)))
            .complete(
                registry(),
                &ChatRoute::SelfHosted {
                    base_url: format!("http://127.0.0.1:{port}/v1"),
                    key_ref: None,
                },
                "gpt-oss-20b-mxfp4",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions {
                    disable_thinking: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert_eq!(
            sent(&request.join().unwrap()),
            json!({
                "model": "gpt-oss-20b-mxfp4",
                "messages": [{"role": "user", "content": "hi"}],
                "max_tokens": 2_048,
                "temperature": 0.0,
            })
        );
    }

    /// The server refusing the key is an error, and the error does not repeat it.
    #[tokio::test]
    async fn a_refusal_from_the_local_server_is_an_error_that_omits_the_key() {
        let (port, request) = answer_once("401 Unauthorized", r#"{"error":{"message":"no"}}"#);
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();

        let err = Chat::new(&policy, &creds)
            .with_local_server(Some(local_server(port)))
            .complete(
                registry(),
                &ChatRoute::Local,
                "m",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();
        request.join().unwrap();

        assert!(
            matches!(err, ChatError::ProviderRejected { status: 401, .. }),
            "{err:?}"
        );
        assert!(!format!("{err} {err:?}").contains(LOCAL_KEY));
    }

    #[tokio::test]
    async fn a_local_llama_server_is_not_refused_by_the_policy_layer() {
        // The bug this guards: with the AI-provider purpose the policy layer
        // refuses http:// outright, so the local model route can never work and
        // the error blames the scheme rather than the missing server.
        let policy = NetworkPolicy::new().unwrap();
        let creds = MemoryCredentialStore::new();
        let chat = Chat::new(&policy, &creds);

        let err = chat
            .complete(
                registry(),
                &ChatRoute::Local,
                "qwen3-4b",
                vec![json!({"role": "user", "content": "hi"})],
                &RequestOptions::default(),
            )
            .await
            .unwrap_err();

        match err {
            ChatError::Transport { .. } => {}
            other => panic!("expected a connection failure, not a policy refusal: {other:?}"),
        }
    }

    #[test]
    fn no_error_message_contains_a_credential() {
        let errors = [
            ChatError::MissingCredential {
                slot: "openai".to_owned(),
            },
            ChatError::ProviderRejected {
                provider: "openai".to_owned(),
                status: 401,
            },
            ChatError::NoContent {
                provider: "groq".to_owned(),
            },
        ];
        for err in errors {
            let rendered = err.to_string();
            assert!(!rendered.contains("sk-"), "{rendered}");
            assert!(!rendered.contains("Bearer "), "{rendered}");
        }
    }
}
