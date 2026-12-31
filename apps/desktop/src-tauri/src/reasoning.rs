//! Reasoning configuration: what tidies a dictation, and where that request goes.
//!
//! `crates/reasoning-core` has done the work since phase 3 — route resolution
//! derived from the registry, per-model parameter shaping, and a cleanup pass
//! that returns the original transcript on any failure. None of it was
//! configurable. `DictationRuntime::build` was handed `None` for cleanup with a
//! comment explaining that a half-configured cleanup is worse than none, and
//! nothing could ever make it a `Some`.
//!
//! This module is what makes it a `Some`.
//!
//! # Why cleanup is off by default and stays that way
//!
//! A raw transcript is a *correct answer*. Cleanup is an improvement on it, and
//! an improvement that needs a cloud provider, a credential, and a model that
//! all agree. Defaulting it on would mean a first dictation that either fails
//! for a reason the user did not ask about, or silently sends their speech to a
//! provider they never chose. So: off until switched on, and the switch names
//! exactly where the text will go.

use std::sync::{Arc, RwLock};

use kw_provider_registry::Registry;
use kw_reasoning_core::enterprise::EnterpriseConfig;
use kw_reasoning_core::{ChatRoute, ChatSettings};
use serde::{Deserialize, Serialize};
use tauri::State;
use ts_rs::TS;

use crate::dictation::DictationRuntime;

/// Where the cleanup configuration lives.
pub const CLEANUP_SETTINGS_KEY: &str = "reasoning.cleanup";

/// The live cleanup destination, shared with `ModelCleanup`.
///
/// `None` means off. `ModelCleanup` reads it on every dictation, so a change
/// here takes effect on the next one without restarting anything.
pub type CleanupSlot = Arc<RwLock<Option<(ChatRoute, String)>>>;

/// What the user configured, as stored.
///
/// Kept separate from [`ChatSettings`] rather than reusing it, because the
/// reasoning crate's own comment is worth honouring: chat settings must never be
/// read as cleanup settings. Two structs cannot be confused for each other; one
/// struct with a mode field can.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(optional_fields = nullable)]
pub struct CleanupSettings {
    /// Off unless explicitly switched on.
    pub enabled: bool,
    /// A cloud or enterprise provider id from the registry.
    pub provider: Option<String>,
    /// The model to send to. Required: there is no safe default across seven
    /// providers, and `params::shape_for` needs the real id to pick the right
    /// token parameter.
    pub model: Option<String>,
    /// An endpoint the user runs. Wins over `provider`, as in `resolve_chat`.
    pub self_hosted_url: Option<String>,
    /// Whether `provider` names an enterprise connector rather than a cloud one.
    pub enterprise: bool,
}

impl CleanupSettings {
    /// The chat settings this resolves through.
    fn chat(&self) -> ChatSettings {
        ChatSettings {
            provider: self.provider.clone(),
            self_hosted_url: self.self_hosted_url.clone(),
            enterprise: self.enterprise,
        }
    }

    /// The route and model to hand `ModelCleanup`, or why there is none.
    ///
    /// Returns `Ok(None)` for "switched off", which is different from an error:
    /// off is a working configuration.
    pub(crate) fn resolve(
        &self,
        registry: &Registry,
    ) -> Result<Option<(ChatRoute, String)>, String> {
        if !self.enabled {
            return Ok(None);
        }

        let model = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| {
                "cleanup needs a model. Providers disagree about parameter names, so there \
                 is no safe default to fall back on."
                    .to_owned()
            })?;

        let route =
            kw_reasoning_core::resolve_chat(registry, &self.chat()).map_err(|e| e.to_string())?;

        Ok(Some((route, model.to_owned())))
    }
}

/// Whether a reasoning provider can actually be used for a request today.
///
/// The same three-state shape as `commands::Dispatch`, and a separate type
/// because the reasons differ: a transcription provider is blocked on a client,
/// a reasoning provider on a request *shape* or on a sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ReasoningDispatch {
    /// A request would really be sent: a cloud provider, this computer once a
    /// text model is installed, or a company account once it is set up.
    Ready,
    /// Bedrock, Azure or Vertex. The request shape and the signing exist; what
    /// is missing is the organisation's own credentials, which are multi-field
    /// and have their own form.
    NeedsConfig { reason: String },
    /// No text model on this computer can be started, because the llama.cpp
    /// server or a model is not installed. One that is only stopped is `Ready`.
    NeedsSidecar { reason: String },
    /// The route cannot be resolved at all.
    Unresolvable { reason: String },
}

/// One model a reasoning provider offers.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningModelSummary {
    pub id: String,
    pub name: String,
    /// `max_tokens` or `max_completion_tokens`. Shown because getting it wrong
    /// is a 400 that reads as a broken integration rather than a wrong field.
    pub token_param: String,
    /// For a model on this computer: it reasons even when told not to.
    pub supports_thinking: bool,
    pub supports_vision: bool,
}

/// One reasoning provider, and whether it could be used.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningProviderSummary {
    pub id: String,
    pub name: String,
    /// `None` for enterprise connectors, whose credentials are multi-field.
    pub credential_slot: Option<String>,
    /// A credential is stored. Not the same as the provider working.
    pub configured: bool,
    pub enterprise: bool,
    pub dispatch: ReasoningDispatch,
    pub models: Vec<ReasoningModelSummary>,
}

/// Where a cleanup request would go right now.
///
/// The *resolved* destination rather than the stored setting, for the same
/// reason `dictation::RouteReport` is: a provider with no credential resolves
/// differently from what the setting says, and showing the setting would be
/// showing an intention.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum CleanupRoute {
    /// Switched off. The raw transcript is what gets inserted.
    Off,
    /// Configured and resolvable.
    Ready {
        /// A short phrase for the UI: `openai`, `self-hosted`, and so on.
        destination: String,
        model: String,
        /// Whether the transcript leaves this machine on this route.
        leaves_device: bool,
        /// Set when the destination resolves but could not actually be used —
        /// no credential stored, or a shape that is not implemented.
        caveat: Option<String>,
    },
    /// Switched on and unusable, with the reason.
    Problem { reason: String },
}

/// One enterprise connector's configuration, as the screen sees it.
///
/// Field *names* and whether each is filled, never a value. There is no command
/// that reads an enterprise configuration back, for the same reason there is
/// none for an API key: a screen that cannot display a secret cannot leak one.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseField {
    pub name: String,
    pub filled: bool,
}

/// What is configured for one enterprise connector.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseStatus {
    pub provider: String,
    pub name: String,
    /// Whether anything is stored at all.
    pub configured: bool,
    /// Present when something is stored: which fields it has.
    pub fields: Vec<EnterpriseField>,
    /// Present when something is stored and cannot be read, or is incomplete.
    pub problem: Option<String>,
}

/// Everything the Intelligence screen shows.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningStatus {
    pub settings: CleanupSettings,
    pub route: CleanupRoute,
    pub providers: Vec<ReasoningProviderSummary>,
    pub enterprise: Vec<EnterpriseStatus>,
}

/// What would happen if a request were sent to this provider.
///
/// `local_problem` is why no text model on this computer can be started, or
/// `None`. Passed in rather than looked up, so this stays a pure function of
/// what is true.
fn dispatch_for(
    registry: &Registry,
    id: &str,
    enterprise: bool,
    local_problem: Option<&str>,
    credentials: &dyn kw_security::CredentialStore,
) -> ReasoningDispatch {
    let settings = ChatSettings {
        provider: Some(id.to_owned()),
        self_hosted_url: None,
        enterprise,
    };

    match kw_reasoning_core::resolve_chat(registry, &settings) {
        // Ready once a configuration it can use is stored. This answered
        // `NeedsConfig` for every company account, so the cleanup menu, which
        // enables only `ready`, never let one be chosen however it was set up.
        Ok(ChatRoute::Enterprise { id }) => {
            let name = registry
                .enterprise
                .iter()
                .find(|p| p.id == id)
                .map_or(id.as_str(), |p| p.name.as_str());
            if company_account_ready(&id, name, credentials) {
                ReasoningDispatch::Ready
            } else {
                ReasoningDispatch::NeedsConfig {
                    reason: format!(
                        "{name} isn't set up yet. Enter your organisation's details under \
                         Company accounts below."
                    ),
                }
            }
        }
        // Not whether one is running: cleanup and summaries start it.
        Ok(ChatRoute::Local) => match local_problem {
            None => ReasoningDispatch::Ready,
            Some(reason) => ReasoningDispatch::NeedsSidecar {
                reason: reason.to_owned(),
            },
        },
        Ok(ChatRoute::CortiModels) => {
            match kw_reasoning_core::corti::ModelsKey::load(credentials) {
                Ok(_) => ReasoningDispatch::Ready,
                Err(reason) => ReasoningDispatch::NeedsConfig {
                    reason: reason.into(),
                },
            }
        }
        Ok(_) => ReasoningDispatch::Ready,
        Err(err) => ReasoningDispatch::Unresolvable {
            reason: err.to_string(),
        },
    }
}

/// Describe the configured route, including why it would not work.
///
/// `local_problem` says why a model on this computer can't be started, or
/// `None` when it can. Asked about the chosen model, and only when cleanup
/// runs here.
fn describe(
    registry: &Registry,
    settings: &CleanupSettings,
    credentials: &dyn kw_security::CredentialStore,
    local_problem: impl FnOnce(&str) -> Option<String>,
) -> CleanupRoute {
    match settings.resolve(registry) {
        Ok(None) => CleanupRoute::Off,
        Err(reason) => CleanupRoute::Problem { reason },
        Ok(Some((route, model))) => {
            let (destination, leaves_device, caveat) = match &route {
                ChatRoute::CortiModels => {
                    match kw_reasoning_core::corti::ModelsKey::load(credentials) {
                        Ok(saved) => (format!("Corti Models at {}", saved.base), true, None),
                        Err(reason) => ("Corti Models".into(), true, Some(reason.into())),
                    }
                }
                ChatRoute::SelfHosted { base_url, .. } => (
                    format!("self-hosted at {base_url}"),
                    !kw_network_policy::self_hosted_stays_on_device(base_url),
                    match transcript_origin_ready(credentials, &route, kw_security::endpoint_credential::TranscriptUse::Cleanup) {
                        Ok(true) => None,
                        Ok(false) => Some("Save the self-hosted server in Cleanup settings and approve it to send dictated text.".into()),
                        Err(reason) => Some(reason.to_string()),
                    },
                ),
                // Not whether it is running: a dictation starts it.
                ChatRoute::Local => ("local model".to_owned(), false, local_problem(&model)),
                ChatRoute::Provider { id, key_ref, .. } => (
                    id.clone(),
                    true,
                    if credentials.contains(key_ref) {
                        None
                    } else {
                        Some(format!(
                            "no key is stored for {}. Cleanup will leave the transcript as it is \
                             until one is, on the Providers screen.",
                            key_ref.slot()
                        ))
                    },
                ),
                ChatRoute::Enterprise { id } => {
                    let configured = kw_security::KeyRef::new(id)
                        .is_some_and(|slot| credentials.contains(&slot));
                    (
                        id.clone(),
                        true,
                        if configured {
                            None
                        } else {
                            Some(format!(
                                "{id} has no configuration stored, so cleanup will leave the \
                                 transcript as it is until one is set"
                            ))
                        },
                    )
                }
            };

            CleanupRoute::Ready {
                destination,
                model,
                leaves_device,
                caveat,
            }
        }
    }
}

/// Read the stored cleanup settings.
async fn stored(db: &kw_storage::Db) -> CleanupSettings {
    kw_storage::settings::get(db.pool(), CLEANUP_SETTINGS_KEY)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Everything the Intelligence screen needs, with no network access.
#[tauri::command]
pub async fn reasoning_status(
    state: State<'_, crate::state::AppState>,
    llm: State<'_, Arc<crate::local_llm::LocalLlm>>,
) -> Result<ReasoningStatus, String> {
    let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;
    let settings = stored(state.db()).await;
    // Read without recording a use: a settings window left open must not keep
    // the idle timer from ever firing.
    let local_running = llm.running_port();
    let startable = llm.startable_models(registry);

    let mut providers: Vec<ReasoningProviderSummary> = registry
        .reasoning
        .iter()
        .map(|p| ReasoningProviderSummary {
            id: p.id.clone(),
            name: p.name.clone(),
            credential_slot: Some(p.credential_slot.clone()),
            configured: kw_security::KeyRef::new(&p.credential_slot)
                .is_some_and(|slot| state.credentials().contains(&slot)),
            enterprise: false,
            dispatch: dispatch_for(registry, &p.id, false, None, state.credentials()),
            models: p
                .models
                .iter()
                .map(|m| ReasoningModelSummary {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    token_param: m.token_param.clone(),
                    supports_thinking: m.supports_thinking,
                    supports_vision: m.supports_vision,
                })
                .collect(),
        })
        .collect();

    // Company accounts (the enterprise connectors) are listed alongside rather
    // than hidden. They are real registry entries, and a screen that omits them
    // says nothing about why, whereas `needs-config` says what is missing until
    // one is set up, and `ready` lets it be chosen after.
    providers.extend(registry.enterprise.iter().map(|p| {
        ReasoningProviderSummary {
            id: p.id.clone(),
            name: p.name.clone(),
            // Multi-field credentials: region and profile, or endpoint and
            // deployment, or a service-account JSON. There is no single slot.
            credential_slot: None,
            configured: company_account_ready(&p.id, &p.name, state.credentials()),
            enterprise: true,
            dispatch: dispatch_for(registry, &p.id, true, None, state.credentials()),
            models: p
                .models
                .iter()
                .map(|m| ReasoningModelSummary {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    // Not in the registry for enterprise models; the OpenAI default
                    // is what `shape_for` would pick.
                    token_param: "max_tokens".to_owned(),
                    supports_thinking: false,
                    supports_vision: false,
                })
                .collect(),
        }
    }));

    let enterprise = registry
        .enterprise
        .iter()
        .map(|p| enterprise_status(&p.id, &p.name, state.credentials()))
        .collect();

    providers.insert(
        0,
        local_route_summary(registry, local_running, &startable, state.credentials()),
    );

    Ok(ReasoningStatus {
        route: describe(registry, &settings, state.credentials(), |model| {
            llm.check_startable(model).err()
        }),
        settings,
        providers,
        enterprise,
    })
}

/// Why this computer can't be chosen for cleanup yet.
const NO_LOCAL_MODEL: &str =
    "No text model can be used yet. Install one under Settings > Local text models.";

/// The local route, as the screen lists it. It is a real destination and is in
/// neither registry list. Without it the screen offers ten cloud providers and
/// no way to point cleanup at a model on this computer -- which is the one
/// route that needs no key and sends nothing anywhere.
///
/// `startable` is the ids of the models that can be started.
fn local_route_summary(
    registry: &Registry,
    local_running: Option<u16>,
    startable: &[String],
    credentials: &dyn kw_security::CredentialStore,
) -> ReasoningProviderSummary {
    let problem = startable.is_empty().then_some(NO_LOCAL_MODEL);
    let mut summary = ReasoningProviderSummary {
        id: "local".to_owned(),
        // As the Summaries menu and the "Currently" line on the same page name
        // it (KNEG-343). It read "On this machine (llama.cpp)": the engine's
        // name, in the one string kept in Rust.
        name: "This computer".to_owned(),
        credential_slot: None,
        configured: local_running.is_some(),
        enterprise: false,
        dispatch: dispatch_for(registry, "local", false, problem, credentials),
        models: registry
            .local_llm
            .iter()
            .flat_map(|p| {
                p.models.iter().map(|m| ReasoningModelSummary {
                    id: m.id.clone(),
                    name: m.name.clone(),
                    // llama.cpp speaks the OpenAI shape and takes
                    // `max_tokens`; there is no second spelling to worry
                    // about on a server we run ourselves.
                    token_param: "max_tokens".to_owned(),
                    // Cleanup asks for no reasoning, and only these ignore it.
                    supports_thinking: kw_reasoning_core::params::always_reasons(&m.id),
                    supports_vision: false,
                })
            })
            .collect(),
    };
    // The installed ones first: the first is used until another is chosen
    // (`cleanupFields` in lib/cleanup.ts).
    summary.models.sort_by_key(|m| !startable.contains(&m.id));
    summary
}

/// Whether a company account has a configuration it can use: stored,
/// readable and valid, which is what its form on the same page reports. Not
/// merely something in the slot -- a configuration that no longer reads would
/// otherwise be "Can be used" beside a form saying it can't.
pub(crate) fn company_account_ready(
    id: &str,
    name: &str,
    credentials: &dyn kw_security::CredentialStore,
) -> bool {
    let status = enterprise_status(id, name, credentials);
    status.configured && status.problem.is_none()
}

/// Read one connector's stored configuration and report its shape.
fn enterprise_status(
    id: &str,
    name: &str,
    credentials: &dyn kw_security::CredentialStore,
) -> EnterpriseStatus {
    let empty = EnterpriseStatus {
        provider: id.to_owned(),
        name: name.to_owned(),
        configured: false,
        fields: Vec::new(),
        problem: None,
    };

    let Some(slot) = kw_security::KeyRef::new(id) else {
        return empty;
    };
    let Some(stored) = credentials.get(&slot).ok().filter(|s| !s.is_empty()) else {
        return empty;
    };

    match serde_json::from_str::<EnterpriseConfig>(stored.expose()) {
        Ok(config) => {
            // A stored configuration that no longer validates is worse than
            // none: it reads as configured and fails at send time. Say so here.
            let problem = config.validate_for(id).err();
            EnterpriseStatus {
                configured: true,
                fields: config
                    .filled_fields()
                    .into_iter()
                    .map(|(name, filled)| EnterpriseField {
                        name: name.to_owned(),
                        filled,
                    })
                    .collect(),
                problem,
                ..empty
            }
        }
        Err(err) => EnterpriseStatus {
            configured: true,
            problem: Some(format!(
                "something is stored for {id} and it could not be read: {err}"
            )),
            ..empty
        },
    }
}

/// Store an enterprise connector's configuration.
///
/// Validated before it is stored, so an incomplete configuration is refused
/// where the user is looking at it rather than at the end of their next
/// dictation. The whole document goes into one OS-credential-store slot; nothing
/// enterprise-shaped is written to SQLite.
#[tauri::command]
pub fn enterprise_config_set(
    state: State<'_, crate::state::AppState>,
    config: EnterpriseConfig,
) -> Result<(), String> {
    config.validate()?;

    let id = config.provider();
    let slot = kw_security::KeyRef::new(id).ok_or_else(|| format!("{id} is not a valid slot"))?;
    let json = serde_json::to_string(&config).map_err(|e| e.to_string())?;

    state
        .credentials()
        .set(&slot, &kw_security::Secret::new(json))
        .map_err(|e| format!("could not store the {id} configuration: {e}"))
}

/// Remove an enterprise connector's configuration.
#[tauri::command]
pub fn enterprise_config_clear(
    state: State<'_, crate::state::AppState>,
    provider: String,
) -> Result<(), String> {
    let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;
    if !registry.enterprise.iter().any(|entry| entry.id == provider) {
        return Err("Unknown enterprise connector".to_owned());
    }
    let slot = kw_security::KeyRef::new(&provider)
        .ok_or_else(|| format!("{provider} is not a valid slot"))?;
    state
        .credentials()
        .delete(&slot)
        .map_err(|e| format!("could not remove the {provider} configuration: {e}"))
}

/// Store a cleanup configuration and apply it to the running session.
///
/// Both, in one command, because they fail independently and the user needs the
/// second one: a setting that is stored and not applied is a setting that will
/// work after a restart, which is not what "Save" means.
///
/// Refuses a configuration that cannot resolve rather than storing it. A stored
/// setting that silently does nothing is the shape of defect this whole screen
/// exists to remove.
#[tauri::command]
pub async fn reasoning_set_cleanup(
    app: tauri::AppHandle,
    state: State<'_, crate::state::AppState>,
    runtime: State<'_, Arc<DictationRuntime>>,
    llm: State<'_, Arc<crate::local_llm::LocalLlm>>,
    settings: CleanupSettings,
) -> Result<CleanupRoute, String> {
    let registry = kw_provider_registry::registry().map_err(|e| e.to_string())?;

    // Resolve before storing. An unresolvable configuration is refused here,
    // where the user is looking at it.
    let resolved = settings.resolve(registry)?;
    if let Some((route, _)) = &resolved {
        authorize_transcript_destination(
            &app,
            state.credentials(),
            route,
            kw_security::endpoint_credential::TranscriptUse::Cleanup,
        )
        .await?;
    }

    let policy = state.policy().processing();
    let _change = crate::processing::edit(policy, &runtime)?;
    if let Some((route, _)) = &resolved {
        policy
            .ensure(route.on_device())
            .map_err(|e| e.to_string())?;
    }
    kw_storage::settings::set(state.db().pool(), CLEANUP_SETTINGS_KEY, &settings)
        .await
        .map_err(|e| e.to_string())?;

    *runtime
        .cleanup_slot()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = resolved;

    Ok(describe(registry, &settings, state.credentials(), |id| {
        llm.check_startable(id).err()
    }))
}

pub(crate) async fn authorize_transcript_destination(
    app: &tauri::AppHandle,
    store: &dyn kw_security::CredentialStore,
    route: &ChatRoute,
    usage: kw_security::endpoint_credential::TranscriptUse,
) -> Result<(), String> {
    use kw_security::endpoint_credential::TranscriptUse;
    use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};
    confirm_transcript_origin(store, route, usage, |destination| async move {
        let disclosure = match usage {
            TranscriptUse::Cleanup => "Send dictated text to this server for cleanup?",
            TranscriptUse::Summary => {
                "Send meeting transcripts and participant names to this server for summaries?"
            }
        };
        let (reply, decision) = tokio::sync::oneshot::channel();
        app.dialog()
            .message(format!("{disclosure}\n\n{destination}"))
            .title("Authorise transcript destination")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Allow".into(),
                "Cancel".into(),
            ))
            .show(move |approved| {
                let _ = reply.send(approved);
            });
        decision.await.unwrap_or(false)
    })
    .await
}

pub(crate) fn transcript_origin_ready(
    store: &dyn kw_security::CredentialStore,
    route: &ChatRoute,
    usage: kw_security::endpoint_credential::TranscriptUse,
) -> Result<bool, kw_security::CredentialError> {
    let ChatRoute::SelfHosted { base_url, key_ref } = route else {
        return Ok(true);
    };
    if let Some(slot) = key_ref {
        if slot.slot() != "custom" {
            return Err(kw_security::CredentialError::InvalidSlot);
        }
        match kw_security::endpoint_credential::get_for_endpoint(store, slot, base_url) {
            Ok(_) => return Ok(true),
            Err(kw_security::CredentialError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    usage.approved(store, base_url)
}

async fn confirm_transcript_origin<F: std::future::Future<Output = bool>>(
    store: &dyn kw_security::CredentialStore,
    route: &ChatRoute,
    usage: kw_security::endpoint_credential::TranscriptUse,
    confirm: impl FnOnce(String) -> F,
) -> Result<(), String> {
    let ChatRoute::SelfHosted { base_url, .. } = route else {
        return Ok(());
    };
    match transcript_origin_ready(store, route, usage) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        // Saving a changed address must remain possible before re-binding its custom key.
        Err(kw_security::CredentialError::UnapprovedEndpoint) => {
            if usage.approved(store, base_url).map_err(|e| e.to_string())? {
                return Ok(());
            }
        }
        Err(error) => return Err(error.to_string()),
    }
    let destination =
        kw_security::endpoint_credential::origin(base_url).map_err(|e| e.to_string())?;
    if !confirm(destination.clone()).await {
        return Err("Transcript destination was not approved.".into());
    }
    usage
        .approve(store, &destination)
        .map_err(|e| e.to_string())
}

/// Move a saved cleanup or summary model off one its provider has shut down.
///
/// The registry lists each shut-down model with its replacement
/// (`retiredModels`). A request to a shut-down model fails, and cleanup hides
/// the failure by typing the raw transcript, so a setting saved with the old id
/// would look like it works and do nothing. Awaited at startup, before anything
/// reads either setting. Only `model` changes.
pub async fn retire_saved_models(db: &kw_storage::Db) {
    let Ok(registry) = kw_provider_registry::registry() else {
        return;
    };
    let pool = db.pool();
    // Each key is named rather than looped over, so the settings audit can see
    // which keys this writes.
    let read = kw_storage::settings::get(pool, CLEANUP_SETTINGS_KEY).await;
    if let Some((saved, old, new)) = moved(registry, "cleanup", read) {
        let written = kw_storage::settings::set(pool, CLEANUP_SETTINGS_KEY, &saved).await;
        report_moved("cleanup", &old, &new, written);
    }
    let read = kw_storage::settings::get(pool, crate::summaries::SUMMARY_SETTINGS_KEY).await;
    if let Some((saved, old, new)) = moved(registry, "summaries", read) {
        let written =
            kw_storage::settings::set(pool, crate::summaries::SUMMARY_SETTINGS_KEY, &saved).await;
        report_moved("summaries", &old, &new, written);
    }
}

/// A saved setting with its shut-down model replaced, and the old and new ids.
fn moved<E: std::fmt::Display>(
    registry: &Registry,
    setting: &str,
    read: Result<Option<serde_json::Value>, E>,
) -> Option<(serde_json::Value, String, String)> {
    let mut saved = read
        .inspect_err(|error| {
            tracing::warn!(%error, setting, "could not read a saved model to check it");
        })
        .ok()??;
    let (old, new) = retire_model(registry, &mut saved)?;
    Some((saved, old, new))
}

fn report_moved<E: std::fmt::Display>(setting: &str, old: &str, new: &str, written: Result<(), E>) {
    match written {
        Ok(()) => tracing::info!(setting, old, new, "moved a saved model off a shut-down one"),
        Err(error) => {
            tracing::warn!(%error, setting, old, "could not move a saved model off a shut-down one");
        }
    }
}

/// Replace a shut-down model in one saved setting, returning the old and new
/// ids when it did.
///
/// A setting that sends to the user's own server is left alone, because that
/// server names its own models, and so is a company account, whose models are
/// not a cloud provider's list.
fn retire_model(registry: &Registry, saved: &mut serde_json::Value) -> Option<(String, String)> {
    let field = |name: &str| saved.get(name).and_then(serde_json::Value::as_str);
    if field("selfHostedUrl").is_some_and(|url| !url.trim().is_empty())
        || saved.get("enterprise").and_then(serde_json::Value::as_bool) == Some(true)
    {
        return None;
    }
    let provider = field("provider")?.trim().to_lowercase();
    let old = field("model")?.trim().to_owned();
    let new = registry
        .reasoning_provider(&provider)
        .ok()?
        .replacement_for(&old)?
        .to_owned();
    saved
        .as_object_mut()?
        .insert("model".to_owned(), serde_json::Value::String(new.clone()));
    Some((old, new))
}

/// Apply the stored cleanup configuration at startup.
///
/// Spawned rather than awaited: the window should not wait on a settings read,
/// and cleanup being off for the first second after launch is indistinguishable
/// from cleanup being off, which is the default anyway.
///
/// A configuration that no longer resolves — a provider removed from the
/// registry, say — leaves cleanup off and logs why, rather than failing startup.
/// The raw transcript is a correct answer.
pub fn apply_at_startup(runtime: &Arc<DictationRuntime>, db: &kw_storage::Db) {
    let runtime = Arc::clone(runtime);
    let db = db.clone();

    tauri::async_runtime::spawn(async move {
        let settings = stored(&db).await;
        if !settings.enabled {
            return;
        }

        let Ok(registry) = kw_provider_registry::registry() else {
            return;
        };

        match settings.resolve(registry) {
            Ok(resolved) => {
                if let Ok(mut slot) = runtime.cleanup_slot().write() {
                    *slot = resolved;
                }
                tracing::info!(
                    provider = settings.provider.as_deref().unwrap_or("self-hosted"),
                    "dictation cleanup is on"
                );
            }
            Err(reason) => tracing::warn!(
                %reason,
                "dictation cleanup is switched on and cannot be resolved; \
                 transcripts will be inserted as they are"
            ),
        }
    });
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    #[tokio::test]
    async fn consent_uses_the_displayed_origin_and_remembers_only_the_approved_operation() {
        use kw_security::endpoint_credential::TranscriptUse::{Cleanup, Summary};
        let store = kw_security::MemoryCredentialStore::new();
        let route = ChatRoute::SelfHosted {
            base_url: "https://EXAMPLE.test:443/path".into(),
            key_ref: None,
        };
        assert!(
            confirm_transcript_origin(&store, &route, Cleanup, |origin| async move {
                assert_eq!(origin, "https://example.test");
                false
            })
            .await
            .is_err()
        );
        assert!(!transcript_origin_ready(&store, &route, Cleanup).unwrap());
        confirm_transcript_origin(&store, &route, Cleanup, |_| async { true })
            .await
            .unwrap();
        confirm_transcript_origin(&store, &route, Cleanup, |_| async {
            panic!("already approved")
        })
        .await
        .unwrap();
        confirm_transcript_origin(&store, &ChatRoute::Local, Summary, |_| async {
            panic!("local route")
        })
        .await
        .unwrap();
        assert!(!transcript_origin_ready(&store, &route, Summary).unwrap());
    }

    #[tokio::test]
    async fn approving_a_new_origin_preserves_the_existing_keys_destination() {
        use kw_security::endpoint_credential::{bind_custom, TranscriptUse::Cleanup};
        let store = kw_security::MemoryCredentialStore::new();
        let slot = kw_security::KeyRef::new("custom").unwrap();
        let key = bind_custom(
            &kw_security::Secret::new("fixture".into()),
            &["https://old.test"],
        )
        .unwrap();
        store.set(&slot, &key).unwrap();
        let route = ChatRoute::SelfHosted {
            base_url: "https://new.test/v1".into(),
            key_ref: Some(slot),
        };
        confirm_transcript_origin(&store, &route, Cleanup, |_| async { true })
            .await
            .unwrap();
        assert!(Cleanup.approved(&store, "https://new.test").unwrap());
        assert!(matches!(
            transcript_origin_ready(&store, &route, Cleanup),
            Err(kw_security::CredentialError::UnapprovedEndpoint)
        ));
    }
    use super::*;
    use kw_security::CredentialStore as _;

    fn reg() -> &'static Registry {
        kw_provider_registry::registry().expect("registry")
    }

    /// OpenAI shuts gpt-5-mini and gpt-5-nano down on 2026-12-11. A setting
    /// saved with either moves to the replacement OpenAI names, and nothing
    /// else in the setting changes.
    #[tokio::test]
    async fn a_saved_model_its_provider_shut_down_moves_to_its_replacement() {
        use serde_json::json;
        let state = crate::state::AppState::in_memory().await.unwrap();
        let pool = state.db().pool();
        let cleanup = json!({"enabled": true, "provider": "openai", "model": "gpt-5-mini"});
        let summary = json!({"enabled": true, "provider": "openai", "model": "gpt-5-nano",
            "language": "sv", "contextBudget": 16384});
        kw_storage::settings::set(pool, CLEANUP_SETTINGS_KEY, &cleanup)
            .await
            .unwrap();
        kw_storage::settings::set(pool, crate::summaries::SUMMARY_SETTINGS_KEY, &summary)
            .await
            .unwrap();

        retire_saved_models(state.db()).await;

        let cleanup: Option<serde_json::Value> =
            kw_storage::settings::get(pool, CLEANUP_SETTINGS_KEY)
                .await
                .unwrap();
        assert_eq!(
            cleanup,
            Some(json!({"enabled": true, "provider": "openai", "model": "gpt-6.1-terra"}))
        );
        let summary: Option<serde_json::Value> =
            kw_storage::settings::get(pool, crate::summaries::SUMMARY_SETTINGS_KEY)
                .await
                .unwrap();
        assert_eq!(
            summary,
            Some(
                json!({"enabled": true, "provider": "openai", "model": "gpt-6-luna",
                "language": "sv", "contextBudget": 16384})
            )
        );
        // And the moved setting still resolves.
        let moved: CleanupSettings = kw_storage::settings::get(pool, CLEANUP_SETTINGS_KEY)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(moved.resolve(reg()), Ok(Some((_, model))) if model == "gpt-6.1-terra"));
    }

    /// Every pair in the registry moves, whichever provider it belongs to, and
    /// the moved setting still resolves.
    #[test]
    fn every_shut_down_model_moves_to_one_that_resolves() {
        use serde_json::json;
        let mut moved = 0;
        for provider in &reg().reasoning {
            for retired in &provider.retired_models {
                let mut saved =
                    json!({"enabled": true, "provider": provider.id, "model": retired.id});
                assert_eq!(
                    retire_model(reg(), &mut saved),
                    Some((retired.id.clone(), retired.replacement.clone()))
                );
                let settings: CleanupSettings = serde_json::from_value(saved).unwrap();
                assert!(
                    matches!(settings.resolve(reg()), Ok(Some((_, model))) if model == retired.replacement),
                    "{}",
                    retired.id
                );
                moved += 1;
            }
        }
        assert_eq!(moved, 9);
    }

    /// Only a cloud provider's own shut-down model moves. The user's server
    /// and a company account name their own models, and a model still offered
    /// stays where it is.
    #[test]
    fn a_saved_model_that_is_not_a_shut_down_one_is_left_alone() {
        use serde_json::json;
        for saved in [
            json!({"provider": "openai", "model": "gpt-5.6-sol"}),
            json!({"provider": "openai", "model": "gpt-5-mini",
                "selfHostedUrl": "https://llm.example/v1"}),
            json!({"provider": "groq", "model": "gpt-5-mini"}),
            json!({"provider": "bedrock", "model": "gpt-5-mini", "enterprise": true}),
            json!({"provider": "openai"}),
            json!({}),
        ] {
            let mut checked = saved.clone();
            assert_eq!(retire_model(reg(), &mut checked), None, "{saved}");
            assert_eq!(checked, saved);
        }
    }

    /// Off resolves to nothing, and that is not an error.
    #[test]
    fn off_is_a_working_configuration() {
        let settings = CleanupSettings::default();
        assert_eq!(settings.resolve(reg()), Ok(None));
    }

    /// A model is required, because there is no safe default across providers.
    #[test]
    fn switching_it_on_without_a_model_is_refused_rather_than_guessed() {
        let settings = CleanupSettings {
            enabled: true,
            provider: Some("openai".to_owned()),
            ..CleanupSettings::default()
        };
        let err = settings.resolve(reg()).expect_err("must refuse");
        assert!(err.contains("model"), "{err}");

        // And a blank one is not a model.
        let blank = CleanupSettings {
            model: Some("   ".to_owned()),
            ..settings
        };
        assert!(blank.resolve(reg()).is_err());
    }

    /// An unknown provider is refused, not classified as local.
    ///
    /// This is the upstream bug the reasoning crate was written around: anything
    /// outside a hardcoded set became a *local* model, so a request went to
    /// loopback and failed while blaming the local model.
    #[test]
    fn an_unknown_provider_is_refused_rather_than_treated_as_local() {
        let settings = CleanupSettings {
            enabled: true,
            provider: Some("not-a-provider".to_owned()),
            model: Some("some-model".to_owned()),
            ..CleanupSettings::default()
        };
        let err = settings.resolve(reg()).expect_err("must refuse");
        assert!(err.contains("not-a-provider"), "{err}");
    }

    /// The three enterprise connectors report the configuration gap.
    ///
    /// It used to be a *shape* gap, which was true until `enterprise.rs` wrote
    /// the three request shapes. Reporting a missing feature for what is now a
    /// missing setting would send someone looking in the wrong place.
    ///
    /// By name and by where the page puts them: "Company accounts", which is
    /// what Settings › Cleanup & summaries calls the section since KNEG-343.
    #[test]
    fn enterprise_connectors_say_they_need_their_organisation_credentials() {
        let store = kw_security::MemoryCredentialStore::default();
        for id in ["bedrock", "azure", "vertex"] {
            let name = &reg()
                .enterprise
                .iter()
                .find(|p| p.id == id)
                .expect("in the registry")
                .name;
            match dispatch_for(reg(), id, true, None, &store) {
                ReasoningDispatch::NeedsConfig { reason } => {
                    assert!(reason.contains(name.as_str()), "{id}: {reason}");
                    assert!(reason.contains("Company accounts"), "{id}: {reason}");
                    assert!(!reason.contains("Enterprise"), "{id}: {reason}");
                }
                other => panic!("{id} should need a configuration, got {other:?}"),
            }
        }
    }

    /// A company account that is set up can be chosen.
    ///
    /// The cleanup provider menu enables only `ready` providers, and this used
    /// to answer `NeedsConfig` for every company account without looking at
    /// the store, so one that was fully set up stayed greyed out "not usable
    /// yet". The same check `describe` makes for the stored route.
    #[test]
    fn a_configured_company_account_can_be_used() {
        let store = kw_security::MemoryCredentialStore::default();
        let slot = kw_security::KeyRef::new("bedrock").expect("slot");
        store
            .set(
                &slot,
                &kw_security::Secret::new(
                    serde_json::to_string(&EnterpriseConfig::Bedrock {
                        region: "eu-west-1".to_owned(),
                        access_key_id: "AKIDEXAMPLE".to_owned(),
                        secret_access_key: "a-real-secret".to_owned(),
                        session_token: None,
                    })
                    .expect("serialize"),
                ),
            )
            .expect("store");

        assert!(matches!(
            dispatch_for(reg(), "bedrock", true, None, &store),
            ReasoningDispatch::Ready
        ));
        // Only the one that is set up.
        assert!(matches!(
            dispatch_for(reg(), "vertex", true, None, &store),
            ReasoningDispatch::NeedsConfig { .. }
        ));
    }

    /// Something stored that can't be read is not set up: its form on the
    /// same page says "The saved settings can't be used", so the row and the
    /// menu must not say it can (branch review).
    #[test]
    fn a_company_account_whose_settings_cannot_be_read_is_not_ready() {
        let store = kw_security::MemoryCredentialStore::default();
        let slot = kw_security::KeyRef::new("azure").expect("slot");
        store
            .set(&slot, &kw_security::Secret::new("{}".to_owned()))
            .expect("store");

        assert!(matches!(
            dispatch_for(reg(), "azure", true, None, &store),
            ReasoningDispatch::NeedsConfig { .. }
        ));
    }

    /// The local route is named as every other screen names it (KNEG-343).
    #[test]
    fn the_local_text_model_route_is_named_this_computer() {
        let store = kw_security::MemoryCredentialStore::default();
        let summary = local_route_summary(reg(), None, &[], &store);
        assert_eq!(summary.id, "local");
        assert_eq!(summary.name, "This computer");
    }

    /// A stored configuration is reported by shape, never by value.
    #[test]
    fn an_enterprise_status_carries_field_names_and_no_values() {
        let store = kw_security::MemoryCredentialStore::default();
        let slot = kw_security::KeyRef::new("bedrock").expect("slot");
        store
            .set(
                &slot,
                &kw_security::Secret::new(
                    serde_json::to_string(&EnterpriseConfig::Bedrock {
                        region: "eu-west-1".to_owned(),
                        access_key_id: "AKIDEXAMPLE".to_owned(),
                        secret_access_key: "a-real-secret".to_owned(),
                        session_token: None,
                    })
                    .expect("serialize"),
                ),
            )
            .expect("store");

        let status = enterprise_status("bedrock", "AWS Bedrock", &store);
        assert!(status.configured);
        assert!(status.problem.is_none());

        let printed = format!("{status:?}");
        assert!(!printed.contains("a-real-secret"), "{printed}");
        assert!(!printed.contains("AKIDEXAMPLE"), "{printed}");
        assert!(
            status
                .fields
                .iter()
                .any(|f| f.name == "secretAccessKey" && f.filled),
            "{:?}",
            status.fields
        );
    }

    /// A stored blob that is not a configuration reads as a problem, not as
    /// configured and working.
    #[test]
    fn an_unreadable_stored_configuration_is_reported_as_a_problem() {
        let store = kw_security::MemoryCredentialStore::default();
        let slot = kw_security::KeyRef::new("azure").expect("slot");
        store
            .set(&slot, &kw_security::Secret::new("not json".to_owned()))
            .expect("store");

        let status = enterprise_status("azure", "Azure OpenAI", &store);
        assert!(status.configured);
        let problem = status.problem.expect("a problem");
        assert!(problem.contains("could not be read"), "{problem}");
    }

    /// Nothing stored is nothing stored, not an empty configuration.
    #[test]
    fn an_unconfigured_connector_reports_nothing_rather_than_empty_fields() {
        let store = kw_security::MemoryCredentialStore::default();
        let status = enterprise_status("vertex", "GCP Vertex AI", &store);
        assert!(!status.configured);
        assert!(status.fields.is_empty());
        assert!(status.problem.is_none());
    }

    /// This computer can be chosen as soon as a model is installed, running or
    /// not, because cleanup starts it.
    ///
    /// With nothing installed it can't. That would be a choice that does nothing
    /// at the end of the next dictation, which these states exist to prevent.
    #[test]
    fn this_computer_can_be_chosen_while_its_model_is_stopped() {
        let store = kw_security::MemoryCredentialStore::default();
        let installed = ["qwen2.5-1.5b-instruct-q5_k_m".to_owned()];

        let stopped = local_route_summary(reg(), None, &installed, &store);
        assert_eq!(stopped.dispatch, ReasoningDispatch::Ready);
        assert!(!stopped.configured, "nothing is running");

        let missing = local_route_summary(reg(), None, &[], &store);
        match missing.dispatch {
            ReasoningDispatch::NeedsSidecar { reason } => {
                assert!(reason.contains("Local text models"), "{reason}");
            }
            other => panic!("nothing is installed, so it can't be chosen: {other:?}"),
        }
    }

    /// A local cleanup route never says the transcript leaves the machine.
    #[test]
    fn a_local_route_keeps_the_transcript_here() {
        let settings = CleanupSettings {
            enabled: true,
            provider: Some("local".to_owned()),
            model: Some("qwen3.5-9b-q4_k_m".to_owned()),
            ..CleanupSettings::default()
        };
        let store = kw_security::MemoryCredentialStore::default();

        // Installed. Whether it is running makes no difference, because a
        // dictation starts it.
        match describe(reg(), &settings, &store, |_| None) {
            CleanupRoute::Ready {
                destination,
                leaves_device,
                caveat,
                ..
            } => {
                assert_eq!(destination, "local model");
                assert!(!leaves_device);
                assert!(caveat.is_none(), "{caveat:?}");
            }
            other => panic!("expected a resolved route, got {other:?}"),
        }

        // Not installed, so nothing can start it: the caveat is the reason, and
        // it is about the chosen model.
        let missing = describe(reg(), &settings, &store, |model| {
            Some(format!("{model}: missing"))
        });
        match missing {
            CleanupRoute::Ready {
                leaves_device,
                caveat,
                ..
            } => {
                assert!(!leaves_device);
                assert_eq!(caveat.as_deref(), Some("qwen3.5-9b-q4_k_m: missing"));
            }
            other => panic!("expected a resolved route, got {other:?}"),
        }
    }

    /// The page uses the first model until one is chosen, and the one it saves
    /// is the one a dictation starts.
    #[test]
    fn an_installed_local_model_comes_first() {
        let store = kw_security::MemoryCredentialStore::default();
        let installed = ["qwen2.5-1.5b-instruct-q5_k_m".to_owned()];

        let before = local_route_summary(reg(), None, &[], &store).models;
        let after = local_route_summary(reg(), None, &installed, &store).models;

        assert_ne!(before[0].id, installed[0], "or this test proves nothing");
        assert_eq!(after[0].id, installed[0]);
        assert_eq!(after.len(), before.len(), "the others are still offered");
    }

    /// Cleanup asks for no reasoning, so of the local models the menu says only
    /// of these that they reason before answering.
    #[test]
    fn only_a_local_model_that_cannot_stop_is_said_to_reason_first() {
        let store = kw_security::MemoryCredentialStore::default();
        let models = local_route_summary(reg(), None, &[], &store).models;
        let mut slow: Vec<_> = models
            .iter()
            .filter(|m| m.supports_thinking)
            .map(|m| m.name.as_str())
            .collect();
        slow.sort_unstable();
        assert_eq!(slow, ["GPT-OSS 20B", "LFM2.5 8B MoE"]);
    }

    #[test]
    fn cloud_provider_availability_reflects_its_transport_and_credentials() {
        let store = kw_security::MemoryCredentialStore::default();
        for p in &reg().reasoning {
            let dispatch = dispatch_for(reg(), &p.id, false, None, &store);
            assert!(
                match p.id.as_str() {
                    "corti" => matches!(dispatch, ReasoningDispatch::NeedsConfig { .. }),
                    "tinfoil" => matches!(dispatch, ReasoningDispatch::Unresolvable { .. }),
                    _ => matches!(dispatch, ReasoningDispatch::Ready),
                },
                "{}: {dispatch:?}",
                p.id
            );
        }
    }

    /// A configured route says whether the transcript leaves the machine.
    #[test]
    fn a_cloud_route_is_reported_as_leaving_the_machine() {
        let settings = CleanupSettings {
            enabled: true,
            provider: Some("openai".to_owned()),
            model: Some("gpt-4o-mini".to_owned()),
            ..CleanupSettings::default()
        };
        let store = kw_security::MemoryCredentialStore::default();

        match describe(reg(), &settings, &store, |_| None) {
            CleanupRoute::Ready {
                destination,
                leaves_device,
                caveat,
                ..
            } => {
                assert_eq!(destination, "openai");
                assert!(leaves_device);
                // No credential stored, so the caveat has to say so rather than
                // letting the screen read as configured and working.
                let caveat = caveat.expect("an unconfigured provider needs a caveat");
                assert!(caveat.contains("openai"), "{caveat}");
            }
            other => panic!("expected a resolved route, got {other:?}"),
        }
    }

    /// A loopback self-hosted endpoint does not leave the machine.
    #[test]
    fn a_loopback_endpoint_does_not_leave_the_machine() {
        let settings = CleanupSettings {
            enabled: true,
            model: Some("whatever".to_owned()),
            self_hosted_url: Some("http://127.0.0.1:11434/v1".to_owned()),
            ..CleanupSettings::default()
        };
        let store = kw_security::MemoryCredentialStore::default();

        match describe(reg(), &settings, &store, |_| None) {
            CleanupRoute::Ready { leaves_device, .. } => assert!(!leaves_device),
            other => panic!("expected a resolved route, got {other:?}"),
        }
    }

    /// The states cross the boundary as discriminants a UI can switch on.
    #[test]
    fn the_states_serialize_with_a_discriminant() {
        let json = serde_json::to_value(CleanupRoute::Off).unwrap();
        assert_eq!(json["state"], "off");

        let json = serde_json::to_value(ReasoningDispatch::NeedsSidecar {
            reason: "no server".to_owned(),
        })
        .unwrap();
        assert_eq!(json["state"], "needs-sidecar");
        assert_eq!(json["reason"], "no server");

        let json = serde_json::to_value(CleanupRoute::Ready {
            destination: "openai".to_owned(),
            model: "m".to_owned(),
            leaves_device: true,
            caveat: None,
        })
        .unwrap();
        // camelCase inside a tagged variant, like everywhere else.
        assert_eq!(json["leavesDevice"], true);
        assert!(json.get("leaves_device").is_none());
    }
}
