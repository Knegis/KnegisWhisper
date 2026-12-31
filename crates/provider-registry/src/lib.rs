//! Provider and model registry.
//!
//! `config/provider-registry.json` is the single source of truth for provider
//! and model identity. This crate reads it; the TypeScript frontend reads the
//! same file through generated types. No provider id is written twice.
//!
//! That matters because upstream duplicated its provider list across four
//! places — `secretKeys.js`, the `BYOK_KEY_BRIDGES` array inlined in
//! `preload.js`, `PROVIDER_REGISTRY`, and `CLOUD_CHAT_PROVIDERS` — and kept them
//! in sync with a test. A missed entry there was a real bug: Berget fell through
//! `CLOUD_CHAT_PROVIDERS` and got silently classified as a local model.
//!
//! See `docs/ARCHITECTURE.md` and `docs/INTEGRATION_PARITY.md`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use kw_security::KeyRef;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The registry data, embedded at compile time.
const REGISTRY_JSON: &str = include_str!("../../../config/provider-registry.json");

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("the embedded provider registry is malformed: {0}")]
    Malformed(String),

    #[error("no provider with id {0:?}")]
    UnknownProvider(String),

    #[error("provider {provider:?} has no model {model:?}")]
    UnknownModel { provider: String, model: String },
}

/// How a provider authenticates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthScheme {
    /// `Authorization: Bearer <key>`.
    Bearer,
    /// Azure's `api-key` header.
    AzureApiKey,
    /// A token minted by an OAuth2 client-credentials exchange.
    Oauth2ClientCredentials,
    /// Reached through an attested enclave client rather than a plain request.
    Attested,
    /// The endpoint requires no credential.
    None,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TranscriptionModel {
    pub id: String,
    pub name: String,
    /// Whether this model supports realtime streaming. Only four upstream models
    /// do, so this must not be assumed from the provider.
    pub streaming: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionProvider {
    pub id: String,
    pub name: String,
    pub base_url: Option<String>,
    pub auth_scheme: AuthScheme,
    pub credential_slot: String,
    pub allow_custom_model_id: bool,
    /// `None` means genuinely uncapped. Explicit on every provider so dispatch
    /// never has to special-case one — which is what upstream did for Berget.
    pub max_upload_bytes: Option<u64>,
    #[serde(default)]
    pub batch_model: Option<String>,
    pub models: Vec<TranscriptionModel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningModel {
    pub id: String,
    pub name: String,
    /// `max_tokens` or `max_completion_tokens`; providers disagree.
    pub token_param: String,
    pub supports_temperature: bool,
    pub supports_thinking: bool,
    pub supports_vision: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningProvider {
    pub id: String,
    pub name: String,
    pub auth_scheme: AuthScheme,
    pub credential_slot: String,
    pub allow_custom_model_id: bool,
    pub models: Vec<ReasoningModel>,
    /// Models this provider has shut down, each with the offered model that
    /// replaces it. A setting saved with one of these ids is moved to its
    /// replacement at startup, because a request to a shut-down model only
    /// fails, and cleanup hides the failure.
    pub retired_models: Vec<RetiredModel>,
}

impl ReasoningProvider {
    /// The model that replaces `model`, if the provider has shut `model` down.
    #[must_use]
    pub fn replacement_for(&self, model: &str) -> Option<&str> {
        self.retired_models
            .iter()
            .find(|retired| retired.id == model)
            .map(|retired| retired.replacement.as_str())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetiredModel {
    pub id: String,
    /// The provider's shutdown date, `YYYY-MM-DD`.
    pub shutdown: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NamedModel {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseProvider {
    pub id: String,
    pub name: String,
    /// Enterprise credentials are multi-field (region/profile/key,
    /// endpoint/deployment/version), so there is no single credential slot.
    pub credential_shape: String,
    pub allow_custom_model_id: bool,
    /// Azure ships no model list; the deployment name selects the model.
    pub deployment_name_driven: bool,
    pub models: Vec<NamedModel>,
}

/// A speculative-decoding drafter downloaded alongside the main GGUF.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftModel {
    pub hf_repo: String,
    /// On the same terms as [`LocalLlmModel::revision`], and from a different
    /// repository: a drafter lives beside the model it speeds up, not inside it,
    /// so it carries its own commit and its own digest.
    pub revision: String,
    pub file_name: String,
    pub size_bytes: Option<u64>,
    /// Whether [`Self::size_bytes`] was measured, on the same terms as
    /// [`LocalLlmModel::size_measured`].
    pub size_measured: bool,
    /// On the same terms as [`LocalLlmModel::sha256`].
    pub sha256: Option<String>,
    pub sha256_measured: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLlmModel {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub hf_repo: String,
    /// The commit the GGUF is downloaded from: a 40-character sha, never a
    /// branch name.
    ///
    /// Not an `Option`, unlike [`Self::sha256`], and the difference is
    /// deliberate. A missing digest degrades to a weaker check that is still a
    /// check; a missing revision would degrade to `main`, which is the defect
    /// KNEG-103 exists to remove -- the bytes would move whenever the publisher
    /// pushed, and the digest committed beside them would then fail an install
    /// for a reason that has nothing to do with the user. The generator refuses
    /// to emit a model without one, so a registry that reaches here without it
    /// was hand-edited and fails to load rather than quietly floating.
    pub revision: String,
    pub size_bytes: Option<u64>,
    /// Whether [`Self::size_bytes`] is a measurement of the published file or
    /// upstream's declaration of it.
    ///
    /// The two are not interchangeable, which is why this is a field rather than
    /// something inferred from the size being present. Upstream declared a size
    /// for every model and was wrong about eighteen of the thirty-five -- it
    /// multiplied a base-10 "GB" label by 2^30 -- so a non-null size proves
    /// nothing on its own. A measured size is checked for exact equality after a
    /// download; a declared one only within 5%.
    pub size_measured: bool,
    /// The object's SHA-256, non-null for all thirty-nine published objects.
    ///
    /// Read it through `local_llm.rs`'s `DigestCheck::of`, which takes this and
    /// [`Self::sha256_measured`] together, rather than reaching for the string:
    /// the two fields are one fact and the flag is not decoration.
    pub sha256: Option<String>,
    /// Whether [`Self::sha256`] is bytes this project hashed or the publisher's
    /// stated `lfs.oid`.
    ///
    /// Both are held to exact equality after a download, so this does not change
    /// what the installer *does*. It changes what may honestly be said about a
    /// model that passed. A stated oid is a real SHA-256 of the object -- git-lfs
    /// is content-addressed on it -- and it catches a corrupted transfer, a
    /// truncation the length survived, and an accidental re-upload. It does not
    /// catch a compromised huggingface.co, because that one host would serve
    /// both the bytes and the digest they are checked against. Seven of the
    /// thirty-nine objects are measured, one per publishing organisation; see
    /// `LOCAL_LLM_PINS` in `tools/integration-audit/generate-provider-registry.mjs`.
    pub sha256_measured: bool,
    pub quantization: Option<String>,
    pub context_length: Option<u32>,
    pub recommended: bool,
    pub supports_thinking: bool,
    pub draft: Option<DraftModel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLlmProvider {
    pub id: String,
    pub name: String,
    pub base_url: Option<String>,
    pub models: Vec<LocalLlmModel>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhisperModel {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub download_url: String,
    /// A display estimate, rounded. What the settings screen shows.
    pub size_mb: Option<f64>,
    /// SHA-256 of the model file, measured from a real download.
    ///
    /// Non-null for all shipped models. `Option` because a model added to
    /// the registry before anybody downloads it has no digest, and
    /// `models::integrity_for` degrades to a size check rather than pretending
    /// otherwise.
    pub sha256: Option<String>,
    /// The model file's expected length.
    ///
    /// Where `sha256` is set, this is the exact count measured in the same
    /// download — the number `kw_sidecar::integrity` is handed, so it has to be
    /// bytes that were actually there. Where `sha256` is `None` it is upstream's
    /// rounded declaration, and `models::integrity_for` holds it to a tolerance
    /// instead. Never the rounded `size_mb` scaled.
    pub expected_size_bytes: Option<u64>,
    pub recommended: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SherpaModel {
    pub id: String,
    pub name: String,
    pub download_url: String,
    #[serde(default)]
    pub files: Vec<ModelFile>,
    pub extract_dir: String,
    pub size_mb: Option<f64>,
    /// SHA-256 of the compressed archive, required before installation.
    pub sha256: Option<String>,
    /// Exact byte count of the compressed archive.
    pub expected_size_bytes: Option<u64>,
    /// Hard ceiling for bytes written while extracting the archive.
    pub max_extracted_size_bytes: Option<u64>,
    pub language: Option<String>,
    pub supported_languages: Option<Vec<String>>,
    /// True for the Nemotron streaming runtimes; the Parakeet models are batch.
    pub streaming: bool,
}

/// One immutable, size- and digest-pinned model file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFile {
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub expected_size_bytes: u64,
}

/// Which half of a diarization run a model does.
///
/// Two files, two jobs, and neither works alone: the segmentation model finds
/// where speech is and where it changes, the embedding model turns each stretch
/// into a voice fingerprint to cluster. The CLI takes one of each and refuses
/// without both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum DiarizationRole {
    Segmentation,
    Embedding,
}

/// One of the two models a speaker-diarization run needs.
///
/// Not a [`SherpaModel`] despite coming from the same publisher: only one of
/// the two is an archive, neither declares a language the way an ASR model
/// does, and neither is `streaming`. Sharing the struct would mean three fields
/// that are always meaningless for one of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiarizationModel {
    pub id: String,
    pub name: String,
    pub download_url: String,
    #[serde(default)]
    pub files: Vec<ModelFile>,
    /// `None` for the embedding model, which is a single `.onnx` file with
    /// nothing to extract.
    pub extract_dir: Option<String>,
    /// `None` for the segmentation model, which is an archive. Exactly one of
    /// this and `extract_dir` is set, which is what decides the install path;
    /// the generator refuses to emit a model declaring both or neither.
    pub file_name: Option<String>,
    pub size_mb: Option<f64>,
    pub role: Option<DiarizationRole>,
    /// SHA-256 of the download, required before installation.
    pub sha256: Option<String>,
    pub expected_size_bytes: Option<u64>,
    /// `None` for the embedding model: a ceiling on extraction would describe a
    /// step that does not happen to it.
    pub max_extracted_size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LocalAsr {
    pub whisper: Vec<WhisperModel>,
    pub sherpa: Vec<SherpaModel>,
    /// The two speaker-diarization models. Empty until 2026-09-01, when both
    /// were pinned -- see `kw_meeting_core::diarization`.
    pub diarization: Vec<DiarizationModel>,
}

/// What a credential slot is for.
///
/// The distinction a UI has to make. A `Provider` key is enough on its own to
/// try that service; a `CustomEndpoint` key configures nothing without the base
/// URL that lives with the feature it belongs to, so a screen that stores one
/// must say so rather than implying the key was all that was needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialKind {
    /// A named service, e.g. OpenAI.
    Provider,
    /// A user-supplied OpenAI-compatible endpoint: one feature's, or `custom`,
    /// your own server's key, which cleanup and summaries share.
    CustomEndpoint,
    /// An enterprise connector whose whole multi-field configuration is stored
    /// as one JSON document. Configured on its own screen, not on Providers.
    Enterprise,
}

/// One slot in the OS credential store.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSlot {
    /// The slot name, which is also the credential-store key.
    pub slot: String,
    /// A label for the settings screen.
    pub name: String,
    pub kind: CredentialKind,
    /// Upstream's environment-variable name.
    ///
    /// Recorded so the OpenWhispr importer can recognise a key stored under the
    /// old name. This application does not read the environment for secrets.
    pub env: String,
    /// Which parts of the application use this key: `transcription`,
    /// `reasoning`, or neither. Derived by the generator from the provider lists
    /// rather than restated, so it cannot fall out of step with them -- and for
    /// `custom` from the self-hosted route that reads it.
    pub used_for: Vec<String>,
    /// For a custom endpoint, which feature it belongs to.
    #[serde(default)]
    pub feature: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registry {
    /// Every credential slot, including the twelve that belong to no cloud
    /// provider list: `openrouter`, the five per-feature custom endpoints,
    /// `custom` (your own server's key, which the self-hosted route reads),
    /// the three enterprise connectors, and `assemblyai`/`deepgram`, which
    /// exist for a meeting client rather than a transcription or reasoning one.
    ///
    /// Derived from upstream's `secretKeys` rather than from the provider lists
    /// below: `openrouter` has no pinned models and the five custom endpoints
    /// have no provider entry at all, so deriving the set from providers gave
    /// nine slots where the integration manifest had always listed fifteen.
    pub credentials: Vec<CredentialSlot>,
    pub transcription: Vec<TranscriptionProvider>,
    pub reasoning: Vec<ReasoningProvider>,
    pub enterprise: Vec<EnterpriseProvider>,
    pub local_llm: Vec<LocalLlmProvider>,
    pub local_asr: LocalAsr,
}

impl Registry {
    /// Look up a transcription provider, failing closed on an unknown id.
    ///
    /// Deliberately not falling back to a default: upstream's terminal fallback
    /// routed any unrecognised provider to OpenAI with the OpenAI credential,
    /// which meant a typo silently sent the user's audio to a provider they did
    /// not choose.
    pub fn transcription_provider(
        &self,
        id: &str,
    ) -> Result<&TranscriptionProvider, RegistryError> {
        self.transcription
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| RegistryError::UnknownProvider(id.to_owned()))
    }

    pub fn reasoning_provider(&self, id: &str) -> Result<&ReasoningProvider, RegistryError> {
        self.reasoning
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| RegistryError::UnknownProvider(id.to_owned()))
    }

    /// Resolve a transcription model, failing closed if it is not offered by
    /// this provider and the provider does not permit custom model ids.
    pub fn resolve_transcription_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<String, RegistryError> {
        let provider = self.transcription_provider(provider_id)?;
        if provider.models.iter().any(|m| m.id == model_id) {
            return Ok(model_id.to_owned());
        }
        if provider.allow_custom_model_id && !model_id.trim().is_empty() {
            return Ok(model_id.to_owned());
        }
        Err(RegistryError::UnknownModel {
            provider: provider_id.to_owned(),
            model: model_id.to_owned(),
        })
    }

    /// The credential slot a transcription provider authenticates with.
    pub fn transcription_key_ref(&self, provider_id: &str) -> Result<KeyRef, RegistryError> {
        let provider = self.transcription_provider(provider_id)?;
        KeyRef::new(&provider.credential_slot).ok_or_else(|| {
            RegistryError::Malformed(format!(
                "provider {provider_id:?} has an invalid credential slot {:?}",
                provider.credential_slot
            ))
        })
    }

    /// Every credential slot the application can store a key for.
    ///
    /// All twenty-one, not just the ones a transcription or reasoning provider
    /// names. It used to be derived from the provider lists, which meant
    /// `openrouter` and the five custom endpoints were declared in the
    /// integration manifest and invisible here, so a settings screen would
    /// have had to write those six ids out by hand.
    #[must_use]
    pub fn credential_slots(&self) -> BTreeSet<&str> {
        self.credentials.iter().map(|c| c.slot.as_str()).collect()
    }

    /// Look up one slot, failing closed on an unknown name.
    pub fn credential_slot(&self, slot: &str) -> Result<&CredentialSlot, RegistryError> {
        self.credentials
            .iter()
            .find(|c| c.slot == slot)
            .ok_or_else(|| RegistryError::UnknownProvider(slot.to_owned()))
    }

    /// Transcription models that support realtime streaming.
    #[must_use]
    pub fn streaming_transcription_models(&self) -> Vec<(&str, &str)> {
        self.transcription
            .iter()
            .flat_map(|p| {
                p.models
                    .iter()
                    .filter(|m| m.streaming)
                    .map(move |m| (p.id.as_str(), m.id.as_str()))
            })
            .collect()
    }
}

/// The embedded registry.
///
/// Returns a `Result` rather than panicking so a malformed registry surfaces as
/// an error the caller can report. A test asserts it parses, so in practice this
/// is `Ok` in any build that passed CI.
pub fn registry() -> Result<&'static Registry, &'static RegistryError> {
    static PARSED: OnceLock<Result<Registry, RegistryError>> = OnceLock::new();
    PARSED
        .get_or_init(|| {
            serde_json::from_str::<Registry>(REGISTRY_JSON)
                .map_err(|e| RegistryError::Malformed(e.to_string()))
        })
        .as_ref()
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

    fn reg() -> &'static Registry {
        registry().expect("the embedded provider registry must parse")
    }

    #[test]
    fn registry_parses() {
        // If this fails, config/provider-registry.json is malformed or the
        // structs have drifted from it. Everything else here depends on it.
        assert!(registry().is_ok());
    }

    #[test]
    fn counts_match_the_phase_0_audit() {
        let r = reg();
        assert_eq!(r.transcription.len(), 7, "transcription providers");
        assert_eq!(r.reasoning.len(), 7, "reasoning providers");
        assert_eq!(r.enterprise.len(), 3, "enterprise providers");
        assert_eq!(r.local_llm.len(), 6, "local llm providers");
        assert_eq!(
            r.local_asr.whisper.len(),
            11,
            "six upstream plus five KB Whisper models"
        );
        assert_eq!(r.local_asr.sherpa.len(), 4, "sherpa models");

        let models: usize = r
            .transcription
            .iter()
            .map(|p| p.models.len())
            .sum::<usize>()
            + r.reasoning.iter().map(|p| p.models.len()).sum::<usize>()
            + r.enterprise.iter().map(|p| p.models.len()).sum::<usize>()
            + r.local_llm.iter().map(|p| p.models.len()).sum::<usize>();
        // 96 at the audit. Seven were withdrawn with no new entry, because
        // their replacements were already offered: gpt-4.1-nano on 2026-12-09,
        // and two each from OpenAI, Anthropic and Groq on 2026-12-31.
        assert_eq!(models, 89, "total provider-array models");
    }

    #[test]
    fn a_retired_model_is_not_offered_and_its_replacement_is() {
        for (provider, old, new) in [
            ("openai", "gpt-5-mini", "gpt-6.1-terra"),
            ("openai", "gpt-5-nano", "gpt-6-luna"),
            ("openai", "gpt-4.1-nano", "gpt-5.6-luna"),
            ("openai", "gpt-4.1", "gpt-6-luna"),
            ("openai", "gpt-4.1-mini", "gpt-6-luna"),
            ("anthropic", "claude-sonnet-4-5", "claude-sonnet-4-6"),
            ("anthropic", "claude-opus-4-5", "claude-opus-4-8"),
            ("groq", "groq/compound", "openai/gpt-oss-120b"),
            ("groq", "groq/compound-mini", "openai/gpt-oss-20b"),
        ] {
            let provider = reg().reasoning_provider(provider).unwrap();
            assert_eq!(provider.replacement_for(old), Some(new), "{old}");
        }
        let openai = reg().reasoning_provider("openai").unwrap();
        assert_eq!(openai.replacement_for("gpt-5.6-sol"), None);

        for provider in &reg().reasoning {
            for retired in &provider.retired_models {
                let offered = |id: &str| provider.models.iter().any(|m| m.id == id);
                assert!(
                    !offered(&retired.id),
                    "{} still offers {}",
                    provider.id,
                    retired.id
                );
                assert!(
                    offered(&retired.replacement),
                    "{} replaces {} with {}, which it does not offer",
                    provider.id,
                    retired.id,
                    retired.replacement
                );
            }
        }
    }

    #[test]
    fn kb_whisper_models_are_pinned_and_have_distinct_cache_files() {
        let r = reg();
        let mut files = std::collections::HashSet::new();
        for model in &r.local_asr.whisper {
            assert!(files.insert(&model.file_name), "duplicate cache filename");
        }
        for (id, size) in [
            ("kb-whisper-tiny", 29_875_738),
            ("kb-whisper-base", 55_295_450),
            ("kb-whisper-small", 175_209_680),
            ("kb-whisper-medium", 539_212_484),
            ("kb-whisper-large", 1_081_140_203),
        ] {
            let model = r
                .local_asr
                .whisper
                .iter()
                .find(|m| m.id == id)
                .expect("KB model present");
            assert!(model.name.contains("Swedish"));
            assert!(model
                .download_url
                .starts_with(&format!("https://huggingface.co/KBLab/{id}/resolve/")));
            assert!(!model.download_url.contains("/main/"));
            assert_eq!(model.sha256.as_ref().map(String::len), Some(64));
            assert_eq!(model.expected_size_bytes, Some(size));
        }
    }

    #[test]
    fn every_provider_the_brief_omitted_is_present() {
        let r = reg();
        for id in ["berget", "xai", "mistral"] {
            assert!(
                r.transcription_provider(id).is_ok(),
                "{id} must be a transcription provider"
            );
        }
        assert!(
            r.local_llm.iter().any(|p| p.id == "liquidai"),
            "liquidai must be a local llm provider"
        );
    }

    #[test]
    fn upload_caps_are_explicit_on_every_provider() {
        // The normalisation this registry exists to enforce: no provider relies
        // on a magic default. Berget is the only uncapped one, and that is data.
        let r = reg();
        let berget = r.transcription_provider("berget").unwrap();
        assert_eq!(berget.max_upload_bytes, None, "berget is uncapped upstream");

        for id in ["openai", "groq", "xai", "mistral", "corti", "tinfoil"] {
            let p = r.transcription_provider(id).unwrap();
            assert_eq!(
                p.max_upload_bytes,
                Some(25 * 1024 * 1024),
                "{id} should carry the 25 MiB BYOK cap"
            );
        }
    }

    #[test]
    fn unknown_provider_fails_closed_rather_than_defaulting_to_openai() {
        let r = reg();
        // Upstream returned provider:"openai" with keyRef:"openai" here, which
        // sent audio to a provider the user never chose.
        assert!(matches!(
            r.transcription_provider("totally-made-up"),
            Err(RegistryError::UnknownProvider(_))
        ));
        assert!(matches!(
            r.reasoning_provider(""),
            Err(RegistryError::UnknownProvider(_))
        ));
    }

    #[test]
    fn model_resolution_fails_closed_unless_custom_ids_are_allowed() {
        let r = reg();

        // A known model resolves.
        assert_eq!(
            r.resolve_transcription_model("openai", "whisper-1")
                .unwrap(),
            "whisper-1"
        );

        // OpenAI does not allow arbitrary model ids.
        assert!(matches!(
            r.resolve_transcription_model("openai", "not-a-real-model"),
            Err(RegistryError::UnknownModel { .. })
        ));

        // Berget does, which is a declared provider capability.
        assert!(
            r.transcription_provider("berget")
                .unwrap()
                .allow_custom_model_id
        );
        assert_eq!(
            r.resolve_transcription_model("berget", "KBLab/some-new-model")
                .unwrap(),
            "KBLab/some-new-model"
        );

        // But an empty id is never a valid custom id.
        assert!(matches!(
            r.resolve_transcription_model("berget", "   "),
            Err(RegistryError::UnknownModel { .. })
        ));
    }

    #[test]
    fn streaming_is_a_model_property_not_a_provider_one() {
        let r = reg();
        let mut streaming: Vec<&str> = r
            .streaming_transcription_models()
            .into_iter()
            .map(|(_, m)| m)
            .collect();
        streaming.sort_unstable();
        assert_eq!(
            streaming,
            [
                "corti-transcribe",
                "gpt-4o-mini-transcribe",
                "gpt-4o-transcribe",
                "voxtral-mini-4b-realtime"
            ],
            "exactly these four upstream models declare streaming"
        );

        // Berget offers three models and none of them stream, so a
        // provider-level assumption would be wrong.
        let berget = r.transcription_provider("berget").unwrap();
        assert_eq!(berget.models.len(), 3);
        assert!(berget.models.iter().all(|m| !m.streaming));
    }

    #[test]
    fn credential_slots_produce_valid_key_refs() {
        let r = reg();
        for p in &r.transcription {
            assert!(
                r.transcription_key_ref(&p.id).is_ok(),
                "provider {} has an unusable credential slot",
                p.id
            );
        }
        assert!(r.credential_slots().contains("berget"));
    }

    /// The mismatch this section exists to close.
    ///
    /// `config/integration-manifest.json` declares fifteen `credential:*`
    /// entries. The registry used to derive its slots from the provider lists
    /// and produce nine, so six slots existed in one source of truth and not
    /// the other — and any screen offering all fifteen would have had to name
    /// those six itself. This asserts the two agree.
    #[test]
    fn every_slot_upstream_had_is_declared_here() {
        let r = reg();
        let slots = r.credential_slots();

        // Fifteen from upstream's secretKeys, plus three this project adds for
        // the enterprise connectors -- upstream kept those in loose settings
        // fields, so there is nothing to inherit -- plus two more for
        // AssemblyAI and Deepgram meeting streaming, which upstream also never
        // needed: it minted a realtime token from a removed vendor service
        // instead of asking the user for a key -- plus `custom`, your own
        // server's key, which the self-hosted route read and nothing declared
        // (KNEG-415), and a region-bound Corti Models key separate from speech.
        let non_enterprise = r
            .credentials
            .iter()
            .filter(|c| c.kind != CredentialKind::Enterprise)
            .count();
        assert_eq!(
            non_enterprise, 19,
            "expected the fifteen slots in the integration manifest plus assemblyai, \
             deepgram, custom and corti-models, got {slots:?}"
        );
        assert_eq!(slots.len(), 22, "{slots:?}");
        assert_eq!(
            r.reasoning_provider("corti").unwrap().credential_slot,
            "corti-models"
        );
        assert_eq!(
            r.transcription_provider("corti").unwrap().credential_slot,
            "corti"
        );

        // The seven that belong to no provider, and would therefore be
        // invisible if the set were derived from the provider lists.
        for orphan in [
            "openrouter",
            "note-formatting-custom",
            "translation-custom",
            "dictation-agent-custom",
            "dictation-agent-vision-custom",
            "chat-agent-custom",
            "custom",
        ] {
            assert!(slots.contains(orphan), "{orphan} is missing");
        }

        // And every slot must be a usable credential-store key.
        for c in &r.credentials {
            assert!(
                KeyRef::new(&c.slot).is_some(),
                "slot {:?} cannot be a credential-store key",
                c.slot
            );
        }
    }

    /// New relative to upstream, for the same reason the three enterprise
    /// slots are: `baseline.secretKeys` has neither, because upstream's
    /// meeting client minted a short-lived realtime token from the vendor's
    /// hosted token-broker rather than asking the user for a key. `usedFor`
    /// is empty rather than `["meeting-stream"]` -- that string is not a value
    /// `generate-provider-registry.mjs` derives, and widening its vocabulary
    /// to fit a label was rejected on purpose. The purpose lives in
    /// `config/integration-manifest.json`'s `credential:assemblyai` and
    /// `credential:deepgram` notes instead. Settings › Providers says it too,
    /// without this file: its "Live meetings" label comes from the meeting
    /// providers, each naming the slot its client reads (`credential_slot` on
    /// `kw_meeting_core::MeetingProviderSummary`, KNEG-373). That decision
    /// stands, and this test with it.
    #[test]
    fn assemblyai_and_deepgram_are_provider_slots_upstream_never_needed() {
        let r = reg();
        for (slot, env, name) in [
            ("assemblyai", "ASSEMBLYAI_API_KEY", "AssemblyAI"),
            ("deepgram", "DEEPGRAM_API_KEY", "Deepgram"),
        ] {
            let c = r
                .credential_slot(slot)
                .unwrap_or_else(|_| panic!("{slot} has no credential slot"));
            assert_eq!(c.kind, CredentialKind::Provider);
            assert_eq!(c.env, env);
            assert_eq!(c.name, name);
            assert!(c.feature.is_none());
            assert!(
                c.used_for.is_empty(),
                "{slot} belongs to no transcription or reasoning provider list"
            );
        }
    }

    /// A custom endpoint's key configures nothing on its own.
    ///
    /// The kind is what lets a screen say so. Without it the five custom slots
    /// look like five more providers, and storing a key for one would appear to
    /// have finished a job that has not started.
    #[test]
    fn a_custom_endpoint_is_distinguishable_from_a_provider() {
        let r = reg();

        let openai = r.credential_slot("openai").unwrap();
        assert_eq!(openai.kind, CredentialKind::Provider);
        assert!(openai.feature.is_none());
        assert_eq!(openai.used_for, ["transcription", "reasoning"]);

        let custom = r.credential_slot("chat-agent-custom").unwrap();
        assert_eq!(custom.kind, CredentialKind::CustomEndpoint);
        assert_eq!(custom.feature.as_deref(), Some("chat-agent"));
        assert!(
            custom.used_for.is_empty(),
            "a custom endpoint belongs to no provider list"
        );

        // Your own server's key is a custom endpoint shared by cleanup and
        // summaries, not one feature's: no `feature`, and `reasoning` from the
        // route that reads it (KNEG-415).
        let own = r.credential_slot("custom").unwrap();
        assert_eq!(own.kind, CredentialKind::CustomEndpoint);
        assert_eq!(own.name, "Your own server");
        assert!(own.feature.is_none());
        assert_eq!(own.used_for, ["reasoning"]);

        // OpenRouter is the awkward case: a real provider with no pinned models,
        // so it needs a key and appears in no provider list.
        let openrouter = r.credential_slot("openrouter").unwrap();
        assert_eq!(openrouter.kind, CredentialKind::Provider);
        assert!(openrouter.used_for.is_empty());
    }

    #[test]
    fn an_unknown_slot_fails_closed() {
        assert!(reg().credential_slot("not-a-slot").is_err());
    }

    /// Each enterprise connector has exactly one slot, named for it.
    ///
    /// The slot name is the provider id because `ChatRoute::Enterprise { id }`
    /// looks it up by that id. A mismatch would be a configuration stored where
    /// nothing reads it, which looks exactly like a configuration that works.
    #[test]
    fn every_enterprise_connector_has_a_slot_named_for_it() {
        let r = reg();
        for p in &r.enterprise {
            let slot = r
                .credential_slot(&p.id)
                .unwrap_or_else(|_| panic!("{} has no credential slot", p.id));
            assert_eq!(slot.kind, CredentialKind::Enterprise);
            assert_eq!(slot.feature.as_deref(), Some(p.id.as_str()));
            assert!(
                KeyRef::new(&slot.slot).is_some(),
                "{} is not a usable credential-store key",
                slot.slot
            );
        }
    }

    #[test]
    fn azure_is_deployment_name_driven_with_no_model_list() {
        let r = reg();
        let azure = r
            .enterprise
            .iter()
            .find(|p| p.id == "azure")
            .expect("azure must be present");
        assert!(azure.deployment_name_driven);
        assert!(azure.models.is_empty());
    }

    #[test]
    fn speculative_decoding_metadata_survived_the_port() {
        let r = reg();
        let drafters: Vec<&str> = r
            .local_llm
            .iter()
            .flat_map(|p| p.models.iter())
            .filter(|m| m.draft.is_some())
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(
            drafters.len(),
            4,
            "exactly four Gemma QAT models have drafters"
        );
        assert!(drafters.iter().all(|id| id.contains("gemma")));
    }

    #[test]
    fn nemotron_models_are_the_streaming_asr_runtimes() {
        let r = reg();
        let streaming: Vec<&str> = r
            .local_asr
            .sherpa
            .iter()
            .filter(|m| m.streaming)
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(streaming.len(), 2);
        assert!(streaming.iter().all(|id| id.contains("nemotron")));
    }
}
