//! The providers that need their own request shape, not a generic POST.
//!
//! Mistral and xAI use their respective provider request formats.
//! Corti and Tinfoil require integrations beyond a generic multipart upload.

use kw_network_policy::RequestPurpose;

use crate::executor::TranscriptionError;
use crate::route::{CortiConfig, ProviderClientKind};

/// A request one of these clients wants made.
///
/// Built without touching the network so every shaping rule is a unit test.
/// `multipart` carries the form fields; the audio part is added by the sender,
/// which is the only place that holds the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapedRequest {
    pub provider: &'static str,
    pub endpoint: String,
    /// Form fields besides `file`, in a stable order so a fixture can pin them.
    pub fields: Vec<(String, String)>,
    /// Headers besides authorization.
    pub headers: Vec<(String, String)>,
    pub purpose: RequestPurpose,
}

// There is deliberately no language list in this file. `route::resolve` drops a
// language outside xAI's twenty-five, or outside the thirteen Mistral documents,
// before the request reaches here, so by this point `language` is already
// known-good — and a second copy of either list would be one more thing to keep
// in step with the first.

/// Why Tinfoil is still refused, in one place so the message cannot drift.
///
/// Tinfoil's whole proposition is an *attested* enclave: the client fetches an
/// attestation document, verifies it against a hardware root of trust and a
/// published measurement, and only then sends the audio. A plain HTTPS POST to
/// the same host would transcribe correctly and provide **none** of that — and
/// would appear in the UI as "Tinfoil", which is a claim about confidentiality
/// the request did not earn.
///
/// `route.rs` already refuses a Tinfoil host configured as a plain custom
/// endpoint, with `RouteError::TinfoilClientRequired`, for exactly this reason.
/// Implementing the client here as an unattested POST would defeat that refusal
/// from the inside.
///
/// So: still `ClientNotImplemented`, and this is the reason rather than an
/// absence of effort. What it needs is enclave attestation verification —
/// certificate-chain and measurement checks against a hardware root — which is
/// a security-critical component that cannot be written against fixtures alone.
#[must_use]
pub const fn why_tinfoil_is_refused() -> &'static str {
    "Tinfoil requires verifying an enclave attestation before any audio is sent. A plain HTTPS \
     request would transcribe and would provide none of the confidentiality the name implies, so \
     it is refused rather than approximated."
}

/// Why Mistral cannot be shaped without a model.
const MISTRAL_NEEDS_A_MODEL: &str =
    "a model id is required and the route did not resolve one. There is no default worth \
     inventing: sending a guess produces a 422 that reads as a broken integration.";

pub const CORTI_BATCH_UNAVAILABLE: &str =
    "Corti file transcription requires a stored interaction and recording. This app does not create those records. Audio was not sent.";

/// Shape the request for one provider, or say why it cannot be shaped.
pub fn shape(
    provider: ProviderClientKind,
    model: Option<&str>,
    language: Option<&str>,
    _corti: Option<&CortiConfig>,
) -> Result<ShapedRequest, TranscriptionError> {
    match provider {
        ProviderClientKind::Tinfoil => Err(TranscriptionError::ClientNotImplemented {
            provider: "tinfoil".to_owned(),
            reason: why_tinfoil_is_refused().to_owned(),
        }),

        ProviderClientKind::Mistral => {
            // A model is required and there is no default worth inventing: the
            // registry lists Mistral's own ids, and sending a guess produces a
            // 422 that reads as a broken integration.
            let model = model.filter(|m| !m.trim().is_empty()).ok_or_else(|| {
                TranscriptionError::ClientNotImplemented {
                    provider: "mistral".to_owned(),
                    reason: MISTRAL_NEEDS_A_MODEL.to_owned(),
                }
            })?;

            let mut fields = vec![("model".to_owned(), model.to_owned())];
            if let Some(language) = language {
                fields.push(("language".to_owned(), language.to_owned()));
            }

            Ok(ShapedRequest {
                provider: "mistral",
                endpoint: "https://api.mistral.ai/v1/audio/transcriptions".to_owned(),
                fields,
                headers: Vec::new(),
                purpose: RequestPurpose::UserConfiguredTranscriptionProvider,
            })
        }

        ProviderClientKind::Xai => {
            // From <https://docs.x.ai/developers/model-capabilities/audio/speech-to-text>
            // and a request without a key, both on 2026-12-25: `/v1/stt`
            // answers 401 and the address OpenAI uses answers 404 (KNEG-715).
            //
            // **No `model` field.** It is optional and accepts one value,
            // xAI's own default. `grok-stt`, which the route sets for its own
            // bookkeeping, is not that value.
            let mut fields = Vec::new();

            if let Some(language) = language {
                // Inverse text normalisation. Only valid for a language xAI
                // knows, and `route::resolve` has already dropped anything
                // outside its 25 — so a language present here is a language
                // `format=true` is safe with.
                fields.push(("language".to_owned(), language.to_owned()));
                fields.push(("format".to_owned(), "true".to_owned()));
            }

            Ok(ShapedRequest {
                provider: "xai",
                endpoint: "https://api.x.ai/v1/stt".to_owned(),
                fields,
                headers: Vec::new(),
                purpose: RequestPurpose::UserConfiguredTranscriptionProvider,
            })
        }

        ProviderClientKind::Corti => Err(TranscriptionError::ClientNotImplemented {
            provider: "corti".to_owned(),
            reason: CORTI_BATCH_UNAVAILABLE.to_owned(),
        }),
    }
}

/// Parse a response from a supported provider-specific batch upload.
pub fn interpret(
    provider: &'static str,
    model: Option<&str>,
    status: u16,
    body: &str,
) -> Result<crate::executor::Transcript, TranscriptionError> {
    crate::executor::interpret_response(provider, model.unwrap_or_default(), status, body)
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

    fn corti() -> CortiConfig {
        CortiConfig {
            environment: "eu".to_owned(),
            tenant: "my-clinic".to_owned(),
        }
    }

    /* -------------------------------------------------------------- tinfoil */

    /// Tinfoil is refused, and the refusal explains itself.
    ///
    /// The most important test in this file. An unattested POST to a Tinfoil
    /// host would work, and would present as Tinfoil in the UI while providing
    /// none of what the name means. `route.rs` already refuses one configured as
    /// a custom endpoint; implementing it here would defeat that from inside.
    #[test]
    fn tinfoil_is_refused_and_says_why() {
        let err = shape(ProviderClientKind::Tinfoil, None, None, None).expect_err("must refuse");
        let message = format!("{err}");
        assert!(message.contains("attestation"), "{message}");
        assert!(
            !message.contains("not implemented yet") && !message.contains("coming"),
            "the refusal must not read as an unfinished feature: {message}"
        );
    }

    /* -------------------------------------------------------------- mistral */

    #[test]
    fn mistral_sends_its_own_model_and_the_language() {
        let shaped = shape(
            ProviderClientKind::Mistral,
            Some("voxtral-mini-latest"),
            Some("sv"),
            None,
        )
        .unwrap();

        assert_eq!(shaped.provider, "mistral");
        assert_eq!(
            shaped.endpoint,
            "https://api.mistral.ai/v1/audio/transcriptions"
        );
        assert_eq!(
            shaped.fields,
            vec![
                ("model".to_owned(), "voxtral-mini-latest".to_owned()),
                ("language".to_owned(), "sv".to_owned()),
            ]
        );
    }

    /// No model is a refusal, not a guess.
    #[test]
    fn mistral_without_a_model_is_refused_rather_than_defaulted() {
        for model in [None, Some(""), Some("   ")] {
            assert!(
                shape(ProviderClientKind::Mistral, model, None, None).is_err(),
                "{model:?} should not resolve"
            );
        }
    }

    /* ------------------------------------------------------------------ xai */

    /// The documented address, and not the route's own name for the model.
    #[test]
    fn xai_sends_no_model_even_when_the_route_resolved_one() {
        let shaped = shape(ProviderClientKind::Xai, Some("grok-stt"), None, None).unwrap();

        assert_eq!(shaped.endpoint, "https://api.x.ai/v1/stt");
        assert!(
            !shaped.fields.iter().any(|(k, _)| k == "model"),
            "{:?}",
            shaped.fields
        );
    }

    /// `format=true` travels with a language and never without one.
    ///
    /// Inverse text normalisation is only valid for a language xAI knows, and
    /// `route::resolve` drops anything outside its 25 — so an absent language
    /// here means "one was dropped", and sending `format=true` anyway would ask
    /// for normalisation in a language the service cannot do it in.
    #[test]
    fn xai_asks_for_normalisation_only_alongside_a_language() {
        let with = shape(ProviderClientKind::Xai, None, Some("en"), None).unwrap();
        assert_eq!(
            with.fields,
            vec![
                ("language".to_owned(), "en".to_owned()),
                ("format".to_owned(), "true".to_owned()),
            ]
        );

        let without = shape(ProviderClientKind::Xai, None, None, None).unwrap();
        assert!(without.fields.is_empty(), "{:?}", without.fields);
    }

    /* ---------------------------------------------------------------- corti */

    #[test]
    fn a_legacy_corti_route_is_refused_before_a_request_is_built() {
        for config in [None, Some(corti())] {
            assert!(
                matches!(shape(ProviderClientKind::Corti, Some("premier"), Some("sv"), config.as_ref()),
                Err(TranscriptionError::ClientNotImplemented { reason, .. }) if reason == CORTI_BATCH_UNAVAILABLE)
            );
        }
    }

    /// Mistral and xAI go through the shared `text` reader.
    #[test]
    fn the_other_two_use_the_openai_response_rule() {
        let transcript = interpret(
            "mistral",
            Some("voxtral-mini-latest"),
            200,
            r#"{"text":"  hello  ","model":"voxtral-mini-2507"}"#,
        )
        .unwrap();
        assert_eq!(transcript.text, "hello");
        // What the provider says it used beats what we asked for.
        assert_eq!(transcript.model.as_deref(), Some("voxtral-mini-2507"));

        // xAI's documented answer.
        let transcript = interpret(
            "xai",
            None,
            200,
            r#"{"text":"The balance is $167,983.15.","language":"en","duration":3.45,
                "words":[{"text":"The","start":0.24,"end":0.48}]}"#,
        )
        .unwrap();
        assert_eq!(transcript.text, "The balance is $167,983.15.");
        assert!(interpret("xai", None, 200, r#"{"other":1}"#).is_err());
        assert!(interpret("xai", None, 500, "boom").is_err());
    }

    /// Every client that is implemented uses the transcription purpose.
    ///
    /// Not `ExplicitlyConfiguredSelfHostedEndpoint`, which is the only purpose
    /// permitted to use plaintext HTTP to a private address — these are public
    /// hosts over TLS, and mislabelling one would widen the boundary.
    #[test]
    fn every_client_declares_the_transcription_purpose() {
        let shaped = [
            shape(ProviderClientKind::Mistral, Some("m"), None, None).unwrap(),
            shape(ProviderClientKind::Xai, None, None, None).unwrap(),
        ];
        for request in shaped {
            assert_eq!(
                request.purpose,
                RequestPurpose::UserConfiguredTranscriptionProvider,
                "{}",
                request.provider
            );
            assert!(
                request.endpoint.starts_with("https://"),
                "{}",
                request.endpoint
            );
        }
    }
}
