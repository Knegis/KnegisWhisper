//! Read and validate the user's local or cloud speech destination.

use super::*;

/// Where a dictation would go right now.
///
/// The *resolved* route rather than the stored setting, because the two are not
/// the same thing: a mode of "local" with no server running, or a provider with
/// no credential, resolves differently from what the setting says. Showing the
/// setting would be showing an intention.
#[derive(Debug, Clone, serde::Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RouteReport {
    /// A short phrase for the UI: `local model`, `openai`, and so on.
    pub destination: String,
    /// Whether the resolved route is the local model server.
    ///
    /// A boolean rather than leaving the screen to match `destination` against
    /// the string `"local model"`: that phrase exists to be read by a person
    /// and rewording it must not silently change what a control does.
    pub is_local: bool,
    /// LAN servers receive audio off this device. Only loopback and managed
    /// on-device recognition keep audio on this computer.
    pub leaves_device: bool,
    /// Present when the route cannot be resolved at all.
    pub problem: Option<String>,
    /// The language a cloud route sends with the audio, as `route::resolve`
    /// settled it from Dictation's languages and each provider's own rule
    /// (xAI and Mistral drop one outside the languages they list, Corti
    /// needs one). `None` where the
    /// provider detects the language itself, on the local route, which reads
    /// the languages on its own, and on a route with a problem (KNEG-370).
    /// Read rather than re-derived, so a screen never repeats those rules.
    pub cloud_language: Option<String>,
    /// The model a cloud route asks for. `None` on the local route and on one
    /// with a problem.
    pub cloud_model: Option<String>,
}

/// Describe a resolved route for the screen.
pub(super) fn route_report(
    resolved: Result<Transport, kw_transcription_core::RouteError>,
) -> RouteReport {
    match resolved {
        Ok(Transport::Local { .. }) => RouteReport {
            destination: "local model".to_owned(),
            is_local: true,
            leaves_device: false,
            problem: None,
            cloud_language: None,
            cloud_model: None,
        },
        Ok(Transport::ProviderClient {
            provider,
            language,
            model,
            ..
        }) => RouteReport {
            destination: format!("{provider:?}").to_lowercase(),
            is_local: false,
            leaves_device: true,
            problem: None,
            cloud_language: language,
            cloud_model: model,
        },
        Ok(Transport::HttpBatch {
            provider,
            endpoint,
            language,
            model,
            ..
        }) => RouteReport {
            // The endpoint matters: a self-hosted route on the user's own
            // network leaves this machine but not their control, and lumping it
            // in with a cloud provider would be misleading either way.
            leaves_device: !kw_network_policy::self_hosted_stays_on_device(&endpoint),
            destination: provider,
            is_local: false,
            problem: None,
            cloud_language: language,
            cloud_model: Some(model),
        },
        Err(err) => RouteReport {
            destination: "nowhere".to_owned(),
            is_local: false,
            leaves_device: false,
            problem: Some(err.to_string()),
            cloud_language: None,
            cloud_model: None,
        },
    }
}

/// Describe the resolved transcription route.
#[tauri::command]
pub async fn dictation_route(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<RouteReport, String> {
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;
    let settings = runtime.route_settings().await?;

    Ok(route_report(kw_transcription_core::route::resolve(
        registry,
        &settings,
        &kw_transcription_core::RouteRequest::default(),
    )))
}

/// Send dictations to the local model, or stop doing so.
///
/// Explicit rather than implied by the server running: a server that is up is
/// not the same as a route that points at it, and a button that starts one while
/// silently rewriting the other would be doing two things under one label.
#[tauri::command]
pub async fn dictation_use_local(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    use_local: bool,
) -> Result<(), crate::commands::ActionError> {
    let _change = crate::processing::edit(&runtime.processing, &runtime)?;
    runtime
        .processing
        .ensure(use_local)
        .map_err(|e| e.to_string())?;
    let settings = local_or_provider(runtime.route_settings().await?, use_local)?;

    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|err| err.to_string().into())
}

/// The route settings for the local model, or for the cloud service that was
/// chosen before it. Refused when none was, because that would leave dictation
/// with nowhere to go. The refusal doesn't say where it goes now: a meeting can
/// have started the local model while dictation goes elsewhere, or nowhere.
pub(super) fn local_or_provider(
    mut settings: kw_transcription_core::RouteSettings,
    use_local: bool,
) -> Result<kw_transcription_core::RouteSettings, crate::commands::ActionError> {
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;
    settings.use_local_whisper = use_local;
    settings.transcription_mode = Some(if use_local { "local" } else { "providers" }.to_owned());
    match kw_transcription_core::route::resolve(registry, &settings, &Default::default()) {
        Err(kw_transcription_core::RouteError::NothingChosen) => {
            Err(crate::commands::ActionError::Busy(
                "Where dictation goes wasn't changed, because no cloud service is chosen for it \
                 yet. Choose one under cloud providers first."
                    .to_owned(),
            ))
        }
        _ => Ok(settings),
    }
}

/// Dictation's languages, read by every route but a Parakeet model: local
/// Whisper decodes with them, and a cloud route is sent the one when exactly
/// one is chosen (KNEG-370, `RouteSettings::local_languages`). Imports share
/// them, as they share the route. The command keeps its first name.
#[tauri::command]
pub async fn dictation_local_language(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
) -> Result<Vec<String>, String> {
    Ok(runtime.route_settings().await?.dictation_languages())
}
pub(crate) fn validated_local_languages(languages: Vec<String>) -> Result<Vec<String>, String> {
    if languages.len() > 2 {
        return Err("Choose at most two languages".into());
    }
    let mut seen = std::collections::HashSet::new();
    for language in &languages {
        if !matches!(
            language.as_str(),
            "sv" | "en" | "da" | "no" | "fi" | "de" | "fr" | "es"
        ) || !seen.insert(language)
        {
            return Err("Choose distinct supported dictation languages".into());
        }
    }
    Ok(languages)
}
#[tauri::command]
pub async fn dictation_set_local_language(
    app: tauri::AppHandle,
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    languages: Vec<String>,
) -> Result<(), String> {
    let languages = validated_local_languages(languages)?;
    let _change = crate::processing::edit(&runtime.processing, &runtime)?;
    let mut settings = runtime.route_settings().await?;
    settings.local_language = None;
    settings.local_languages.clone_from(&languages);
    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|e| e.to_string())?;
    app.emit("dictation-languages", &languages)
        .map_err(|e| e.to_string())
}

/// Point dictation at a cloud provider and model.
///
/// Both together, never one at a time. A provider change that left the previous
/// provider's model behind would resolve to a model the new provider does not
/// offer, and `resolve_model` would refuse — correctly, but for a reason the
/// user never chose. The frontend picks the model from the registry's list for
/// that provider, so an id is never typed.
///
/// Switching here also switches the mode off local, because choosing a cloud
/// provider while dictation is routed to a local model would change a setting
/// that has no effect.
#[tauri::command]
pub async fn dictation_set_cloud_provider(
    runtime: tauri::State<'_, Arc<DictationRuntime>>,
    provider: String,
    model: String,
) -> Result<(), String> {
    let _change = crate::processing::edit(&runtime.processing, &runtime)?;
    runtime
        .processing
        .ensure(false)
        .map_err(|e| e.to_string())?;
    if provider == "corti" {
        return Err(kw_transcription_core::clients::CORTI_BATCH_UNAVAILABLE.into());
    }
    let registry = kw_provider_registry::registry().map_err(|err| err.to_string())?;

    // Fail closed on an unknown id rather than storing it and discovering the
    // problem at the end of someone's next dictation.
    let resolved = registry
        .resolve_transcription_model(&provider, &model)
        .map_err(|err| err.to_string())?;

    let mut settings = runtime.route_settings().await?;
    settings.cloud_transcription_provider = Some(provider.clone());
    settings.cloud_transcription_model = Some(resolved);
    settings.use_local_whisper = false;
    settings.transcription_mode = Some("providers".to_owned());

    kw_storage::settings::set(runtime.db.pool(), ROUTE_SETTINGS_KEY, &settings)
        .await
        .map_err(|err| err.to_string())
}
