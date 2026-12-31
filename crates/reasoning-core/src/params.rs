//! Shaping an OpenAI-compatible chat-completions body.
//!
//! This exists because "OpenAI-compatible" is not one API. The token limit is
//! `max_tokens` on some endpoints and `max_completion_tokens` on others; several
//! reasoning models reject `temperature` outright rather than ignoring it. Get
//! either wrong and the provider answers 400, which reads to the user as a
//! broken integration.
//!
//! Upstream centralises this in `chatRequestBody.ts` for a reason worth quoting:
//! so "a family or provider fact changed in the data tables reaches all
//! transports at once instead of one call site at a time". Same principle here —
//! the facts come from the provider registry, and this module is the only place
//! that turns them into parameters.
//!
//! One thing is deliberately *not* ported. Upstream retries with shaped
//! parameters stripped when a provider rejects them by name, logging loudly
//! because "a fallback that fires on every request is a dialect bug to fix, not
//! a rescue". That is a sound safety net, but it is a safety net for a data
//! table that might be wrong; with the registry as a single source of truth and
//! [`ModelShape`] tested against it, the first move is to keep the table right.
//! If a provider turns out to need the retry, it belongs here with a test that
//! names the provider.

use kw_provider_registry::Registry;
use serde_json::{json, Map, Value};

/// Providers whose OpenAI-compatible endpoints speak the legacy shape: always
/// `max_tokens`, always `temperature`.
///
/// Upstream's reasoning, preserved: Groq's registry entries carry no token
/// parameter and its ids do not match the OpenAI heuristics; Tinfoil's catalogue
/// is dynamic, so a model outside the registry must not fall through to
/// `max_completion_tokens`; local and LAN are llama.cpp-style servers.
const LEGACY_SHAPE_PROVIDERS: [&str; 5] = ["local", "lan", "groq", "tinfoil", "corti"];

/// The parameter names and capabilities for one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelShape {
    /// `max_tokens` or `max_completion_tokens`.
    pub token_param: String,
    pub supports_temperature: bool,
    pub supports_thinking: bool,
    /// Reasons whatever it is told. It takes `reasoning_effort`, but no `none`.
    pub only_less: bool,
}

impl Default for ModelShape {
    /// The legacy shape, which is what an unknown endpoint most likely speaks.
    ///
    /// Defaulting the *other* way would send `max_completion_tokens` to a
    /// llama.cpp server, which ignores it and then generates until it hits its
    /// own limit — a slow, expensive failure rather than an obvious one.
    fn default() -> Self {
        Self {
            token_param: "max_tokens".to_owned(),
            supports_temperature: true,
            supports_thinking: false,
            only_less: false,
        }
    }
}

/// Look up how to shape a request for `model` from `provider`.
#[must_use]
pub fn shape_for(registry: &Registry, provider: &str, model: &str) -> ModelShape {
    let provider_key = provider.to_lowercase();

    if LEGACY_SHAPE_PROVIDERS.contains(&provider_key.as_str()) {
        // Groq writes the maker before the name: `openai/gpt-oss-20b`. The local
        // server is asked in another way, see `build_local_body`.
        let name = model.rsplit('/').next().unwrap_or(model);
        return ModelShape {
            only_less: provider_key == "groq" && always_reasons(name),
            ..ModelShape::default()
        };
    }

    // The registry knows, where it has an entry.
    if let Ok(entry) = registry.reasoning_provider(&provider_key) {
        if let Some(found) = entry.models.iter().find(|m| m.id == model) {
            return ModelShape {
                token_param: found.token_param.clone(),
                supports_temperature: found.supports_temperature,
                supports_thinking: found.supports_thinking,
                only_less: false,
            };
        }
    }

    ModelShape::default()
}

/// What a request is for. Decides the default sampling temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// A deterministic transform — cleanup, translation, a selection edit.
    /// Temperature zero, because the same input should give the same output.
    Deterministic,
    /// A conversation, where some variation is wanted.
    Conversational,
}

impl Intent {
    #[must_use]
    pub const fn default_temperature(self) -> f64 {
        match self {
            Self::Deterministic => 0.0,
            Self::Conversational => 0.3,
        }
    }
}

/// How a request should be tuned.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestOptions {
    pub intent: Intent,
    /// Overrides the intent's default.
    pub temperature: Option<f64>,
    pub max_tokens: u32,
    /// Ask a thinking-capable model not to think. Ignored by models that cannot.
    pub disable_thinking: bool,
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self {
            intent: Intent::Deterministic,
            temperature: None,
            max_tokens: 2_048,
            disable_thinking: false,
        }
    }
}

/// Build the request body.
///
/// `messages` is the caller's; everything tunable is decided here, so a registry
/// fact reaches every transport at once.
#[must_use]
pub fn build_body(
    shape: &ModelShape,
    model: &str,
    messages: Vec<Value>,
    options: &RequestOptions,
) -> Value {
    let mut body = Map::new();
    body.insert("model".to_owned(), json!(model));
    body.insert("messages".to_owned(), json!(messages));

    // Whichever name this endpoint uses -- never both, since sending an unknown
    // parameter is a 400 on strict endpoints.
    let less = shape.only_less && options.disable_thinking;
    let room = if less { REASONING_ROOM } else { 0 };
    body.insert(
        shape.token_param.clone(),
        json!(options.max_tokens.saturating_add(room)),
    );

    if shape.supports_temperature {
        let temperature = options
            .temperature
            .unwrap_or_else(|| options.intent.default_temperature());
        body.insert("temperature".to_owned(), json!(temperature));
    }

    // Only meaningful where the model can think. Sending it elsewhere is either
    // ignored or rejected, and neither is worth risking.
    if less {
        body.insert("reasoning_effort".to_owned(), json!("low"));
    } else if shape.supports_thinking && options.disable_thinking {
        body.insert("reasoning_effort".to_owned(), json!("none"));
    }

    Value::Object(body)
}

/// Models that reason whatever they are told, by how their names begin.
/// GPT-OSS can only reason less, and Liquid documents no switch for LFM2.5 8B.
/// The registry's `supports_thinking` doesn't say which models can stop.
const ALWAYS_REASON: [&str; 2] = ["gpt-oss-", "lfm2.5-8b-"];

/// Whether a model reasons before it answers although it is told not to.
#[must_use]
pub fn always_reasons(model: &str) -> bool {
    ALWAYS_REASON.iter().any(|&start| model.starts_with(start))
}

/// What those may spend on reasoning, on top of what the answer needs. A
/// judgement, not a measurement.
const REASONING_ROOM: u32 = 1_024;

/// Build the body for the llama.cpp server this application starts. `model` is
/// the one the server has loaded.
///
/// That server lets a model reason whenever its chat template can, and the
/// reasoning counts against the reply's limit. So a request that wants none
/// says so in the word that kind of model knows: `enable_thinking` for those
/// that can stop, such as Qwen and Gemma, and `reasoning_effort` for GPT-OSS. A
/// template that doesn't know its word gives the same prompt as without it.
#[must_use]
pub fn build_local_body(
    shape: &ModelShape,
    model: &str,
    messages: Vec<Value>,
    options: &RequestOptions,
) -> Value {
    if !options.disable_thinking {
        return build_body(shape, model, messages, options);
    }

    let mut options = options.clone();
    // One word for each kind. Liquid asks to leave `enable_thinking` out for
    // its models that always think.
    let word = if always_reasons(model) {
        options.max_tokens = options.max_tokens.saturating_add(REASONING_ROOM);
        json!({"reasoning_effort": "low"})
    } else {
        json!({"enable_thinking": false})
    };

    let mut body = build_body(shape, model, messages, &options);
    if let Some(map) = body.as_object_mut() {
        map.insert("chat_template_kwargs".to_owned(), word);
    }
    body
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

    fn registry() -> &'static Registry {
        kw_provider_registry::registry().expect("the shipped registry must parse")
    }

    fn message() -> Vec<Value> {
        vec![json!({"role": "user", "content": "hello"})]
    }

    /* ---------------------------------------------------------- token params */

    #[test]
    fn the_legacy_providers_always_get_max_tokens() {
        // Groq has no tokenParam in the registry and its ids match no heuristic;
        // Tinfoil's catalogue is dynamic; local and lan are llama.cpp.
        for provider in LEGACY_SHAPE_PROVIDERS {
            let shape = shape_for(registry(), provider, "whatever-model");
            assert_eq!(shape.token_param, "max_tokens", "{provider}");
            assert!(shape.supports_temperature, "{provider}");
        }
    }

    #[test]
    fn a_registry_model_uses_the_parameter_name_the_registry_gives_it() {
        // The whole point: the fact lives in one place.
        let mut checked = 0;
        for provider in &registry().reasoning {
            if LEGACY_SHAPE_PROVIDERS.contains(&provider.id.as_str()) {
                continue;
            }
            for model in &provider.models {
                let shape = shape_for(registry(), &provider.id, &model.id);
                assert_eq!(
                    shape.token_param, model.token_param,
                    "{}/{} disagreed with the registry",
                    provider.id, model.id
                );
                checked += 1;
            }
        }
        assert!(
            checked > 0,
            "the registry should have non-legacy models to check"
        );
    }

    #[test]
    fn only_one_token_parameter_is_ever_sent() {
        // Sending both is a 400 on strict endpoints.
        for provider in &registry().reasoning {
            for model in &provider.models {
                let shape = shape_for(registry(), &provider.id, &model.id);
                let body = build_body(&shape, &model.id, message(), &RequestOptions::default());

                let has_max_tokens = body.get("max_tokens").is_some();
                let has_completion = body.get("max_completion_tokens").is_some();
                assert!(
                    has_max_tokens ^ has_completion,
                    "{}/{} sent both or neither: {body}",
                    provider.id,
                    model.id
                );
            }
        }
    }

    #[test]
    fn an_unknown_model_falls_back_to_the_legacy_shape() {
        // Defaulting the other way would send max_completion_tokens to a
        // llama.cpp server, which ignores it and generates until its own limit.
        let shape = shape_for(registry(), "openai", "some-model-released-tomorrow");
        assert_eq!(shape.token_param, "max_tokens");
    }

    #[test]
    fn provider_names_are_matched_case_insensitively() {
        assert_eq!(
            shape_for(registry(), "GROQ", "x"),
            shape_for(registry(), "groq", "x")
        );
    }

    /* ----------------------------------------------------------- temperature */

    #[test]
    fn a_model_that_rejects_temperature_never_receives_it() {
        // Several reasoning models 400 rather than ignoring it.
        let shape = ModelShape {
            token_param: "max_completion_tokens".to_owned(),
            supports_temperature: false,
            supports_thinking: true,
            only_less: false,
        };
        let body = build_body(&shape, "o-series", message(), &RequestOptions::default());
        assert!(body.get("temperature").is_none(), "{body}");
    }

    #[test]
    fn an_explicit_temperature_is_still_dropped_for_a_model_that_cannot_take_it() {
        // A caller asking for one does not make the provider accept it.
        let shape = ModelShape {
            supports_temperature: false,
            ..ModelShape::default()
        };
        let body = build_body(
            &shape,
            "m",
            message(),
            &RequestOptions {
                temperature: Some(0.9),
                ..Default::default()
            },
        );
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn a_deterministic_transform_gets_temperature_zero() {
        // Cleanup should give the same output for the same input.
        let body = build_body(
            &ModelShape::default(),
            "m",
            message(),
            &RequestOptions {
                intent: Intent::Deterministic,
                ..Default::default()
            },
        );
        assert_eq!(body["temperature"], json!(0.0));
    }

    #[test]
    fn a_conversation_gets_some_variation() {
        let body = build_body(
            &ModelShape::default(),
            "m",
            message(),
            &RequestOptions {
                intent: Intent::Conversational,
                ..Default::default()
            },
        );
        assert_eq!(body["temperature"], json!(0.3));
    }

    #[test]
    fn an_explicit_temperature_overrides_the_intent_default() {
        let body = build_body(
            &ModelShape::default(),
            "m",
            message(),
            &RequestOptions {
                intent: Intent::Deterministic,
                temperature: Some(0.7),
                ..Default::default()
            },
        );
        assert_eq!(body["temperature"], json!(0.7));
    }

    /* -------------------------------------------------------------- thinking */

    #[test]
    fn thinking_is_only_suppressed_on_a_model_that_can_think() {
        let thinker = ModelShape {
            supports_thinking: true,
            ..ModelShape::default()
        };
        let body = build_body(
            &thinker,
            "m",
            message(),
            &RequestOptions {
                disable_thinking: true,
                ..Default::default()
            },
        );
        assert_eq!(body["reasoning_effort"], json!("none"));

        // A model that cannot think must not receive the parameter at all.
        let plain = ModelShape::default();
        let body = build_body(
            &plain,
            "m",
            message(),
            &RequestOptions {
                disable_thinking: true,
                ..Default::default()
            },
        );
        assert!(body.get("reasoning_effort").is_none(), "{body}");
    }

    #[test]
    fn openais_replacements_for_its_shut_down_models_are_asked_not_to_reason() {
        // gpt-6.1-terra and gpt-6-luna reason at `medium` unless told
        // otherwise, and cleanup's token limit is sized for the text alone.
        // Their model pages list `none`, so cleanup and summaries send it.
        for model in ["gpt-6.1-terra", "gpt-6-luna"] {
            let body = build_body(
                &shape_for(registry(), "openai", model),
                model,
                message(),
                &RequestOptions {
                    disable_thinking: true,
                    ..Default::default()
                },
            );
            assert_eq!(body["reasoning_effort"], json!("none"), "{model}");
            assert!(body.get("max_completion_tokens").is_some(), "{model}");
            assert!(body.get("max_tokens").is_none(), "{model}");
            assert!(body.get("temperature").is_none(), "{model}");
        }
    }

    #[test]
    fn groqs_models_are_asked_to_reason_less_and_get_room_for_it() {
        // They can't stop. Groq's documentation lists `low`, `medium` and `high`
        // for them, `medium` when nothing is said, and refuses `none`.
        let quiet = RequestOptions {
            max_tokens: 300,
            disable_thinking: true,
            ..Default::default()
        };
        let groq = registry().reasoning_provider("groq").unwrap();
        assert!(!groq.models.is_empty());
        for model in &groq.models {
            let shape = shape_for(registry(), "groq", &model.id);
            let body = build_body(&shape, &model.id, message(), &quiet);
            assert_eq!(body["reasoning_effort"], json!("low"), "{}", model.id);
            assert_eq!(body["max_tokens"], json!(1_324), "{}", model.id);

            // Nothing of that when the caller lets it reason.
            let free = RequestOptions {
                disable_thinking: false,
                ..quiet.clone()
            };
            let body = build_body(&shape, &model.id, message(), &free);
            assert!(body.get("reasoning_effort").is_none(), "{}", model.id);
            assert_eq!(body["max_tokens"], json!(300), "{}", model.id);
        }
    }

    #[test]
    fn thinking_is_left_alone_unless_explicitly_disabled() {
        let thinker = ModelShape {
            supports_thinking: true,
            ..ModelShape::default()
        };
        let body = build_body(&thinker, "m", message(), &RequestOptions::default());
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn our_own_server_is_told_not_to_reason_only_when_that_is_wanted() {
        let shape = ModelShape::default();
        let quiet = RequestOptions {
            disable_thinking: true,
            ..Default::default()
        };
        // `enable_thinking` has to be a boolean: llama-server refuses a string.
        for (model, word) in [
            ("qwen3.5-9b-q4_k_m", json!({"enable_thinking": false})),
            ("gpt-oss-20b-mxfp4", json!({"reasoning_effort": "low"})),
        ] {
            let body = build_local_body(&shape, model, message(), &quiet);
            assert_eq!(body["chat_template_kwargs"], word, "{model}");
        }

        let free = RequestOptions::default();
        assert_eq!(
            build_local_body(&shape, "gpt-oss-20b-mxfp4", message(), &free),
            build_body(&shape, "gpt-oss-20b-mxfp4", message(), &free)
        );
    }

    #[test]
    fn only_the_offered_models_that_always_reason_get_more_room() {
        let options = RequestOptions {
            max_tokens: 512,
            disable_thinking: true,
            ..Default::default()
        };
        let mut roomier = Vec::new();
        for model in registry().local_llm.iter().flat_map(|p| &p.models) {
            let body = build_local_body(&ModelShape::default(), &model.id, message(), &options);
            if body["max_tokens"] != json!(512) {
                roomier.push(model.id.as_str());
            }
        }
        assert_eq!(roomier, ["gpt-oss-20b-mxfp4", "lfm2.5-8b-a1b-q4_k_m"]);
    }

    /* ------------------------------------------------------------ the body */

    #[test]
    fn the_body_carries_the_callers_model_and_messages_unchanged() {
        let messages = vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "hello"}),
        ];
        let body = build_body(
            &ModelShape::default(),
            "gpt-4o-mini",
            messages.clone(),
            &RequestOptions::default(),
        );
        assert_eq!(body["model"], json!("gpt-4o-mini"));
        assert_eq!(body["messages"], json!(messages));
    }

    #[test]
    fn the_token_limit_is_the_one_that_was_asked_for() {
        let body = build_body(
            &ModelShape::default(),
            "m",
            message(),
            &RequestOptions {
                max_tokens: 512,
                ..Default::default()
            },
        );
        assert_eq!(body["max_tokens"], json!(512));
    }

    #[test]
    fn no_body_contains_anything_credential_shaped() {
        // Shaping must never be a place a key leaks into.
        for provider in &registry().reasoning {
            for model in &provider.models {
                let shape = shape_for(registry(), &provider.id, &model.id);
                let body = build_body(&shape, &model.id, message(), &RequestOptions::default())
                    .to_string();
                for needle in ["sk-", "gsk_", "Bearer ", "api_key"] {
                    assert!(!body.contains(needle), "{needle} in {body}");
                }
            }
        }
    }
}
