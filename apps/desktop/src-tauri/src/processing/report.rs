//! Derive labels with the same resolvers and loopback tests used at dispatch.
//! "Configured" describes the destination, never the health of a model/key.

use super::{
    AppState, CleanupSettings, RouteSettings, State, SummarySettings, CLEANUP_SETTINGS_KEY,
    PROVIDER_KEY, ROUTE_SETTINGS_KEY, SUMMARY_SETTINGS_KEY,
};
use kw_reasoning_core::ChatRoute;
use kw_storage::settings;
use kw_transcription_core::{RouteError, Transport};
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ProcessingStep {
    Off,
    Unknown,
    /// No service is chosen, so nothing is sent.
    NotChosen,
    Blocked,
    Configured {
        provider: String,
        on_device: bool,
    },
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProcessingStatus {
    pub local_only: bool,
    pub speech: ProcessingStep,
    pub cleanup: ProcessingStep,
    pub meeting: ProcessingStep,
    pub summary: ProcessingStep,
    pub automatic_summaries: bool,
}

fn server(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "self-hosted server".into())
}

fn configured(local_only: bool, provider: String, on_device: bool) -> ProcessingStep {
    if local_only && !on_device {
        ProcessingStep::Blocked
    } else {
        ProcessingStep::Configured {
            provider,
            on_device,
        }
    }
}

fn speech_step(local_only: bool, route: &Transport) -> ProcessingStep {
    let name = match route {
        Transport::Local { .. } => "local speech model".into(),
        Transport::ProviderClient { provider, .. } => format!("{provider:?}").to_lowercase(),
        Transport::HttpBatch {
            provider, endpoint, ..
        } if matches!(provider.as_str(), "custom" | "self-hosted") => server(endpoint),
        Transport::HttpBatch { provider, .. } => provider.clone(),
    };
    configured(local_only, name, route.on_device())
}

fn text_step(local_only: bool, route: &ChatRoute) -> ProcessingStep {
    let name = match route {
        ChatRoute::Local => "local text model".into(),
        ChatRoute::SelfHosted { base_url, .. } => server(base_url),
        ChatRoute::Provider { id, .. } | ChatRoute::Enterprise { id } => id.clone(),
        ChatRoute::CortiModels => "Corti Models".into(),
    };
    configured(local_only, name, route.on_device())
}

pub(super) async fn report(state: &AppState) -> Result<ProcessingStatus, String> {
    let registry =
        kw_provider_registry::registry().map_err(|_| "Provider information is unavailable.")?;
    let policy = state.policy().processing();
    let _snapshot = policy
        .enter_when_ready(true)
        .await
        .map_err(|e| e.to_string())?;
    let local_only = policy.local_only();
    let mut snapshot = state
        .db()
        .pool()
        .begin()
        .await
        .map_err(|_| "Could not read processing settings.")?;
    let speech = settings::get_strict_on::<RouteSettings, _>(&mut *snapshot, ROUTE_SETTINGS_KEY)
        .await
        .map_or(
            ProcessingStep::Unknown,
            |value| match kw_transcription_core::route::resolve(
                registry,
                &value.unwrap_or_default(),
                &Default::default(),
            ) {
                Ok(route) => speech_step(local_only, &route),
                Err(RouteError::NothingChosen) => ProcessingStep::NotChosen,
                Err(_) => ProcessingStep::Unknown,
            },
        );
    let cleanup =
        match settings::get_strict_on::<CleanupSettings, _>(&mut *snapshot, CLEANUP_SETTINGS_KEY)
            .await
            .ok()
            .and_then(|value| value.unwrap_or_default().resolve(registry).ok())
        {
            Some(Some((route, _))) => text_step(local_only, &route),
            Some(None) => ProcessingStep::Off,
            None => ProcessingStep::Unknown,
        };
    let meeting = settings::get_strict_on::<String, _>(&mut *snapshot, PROVIDER_KEY)
        .await
        .ok()
        .flatten()
        .filter(|id| kw_meeting_core::client(id).is_some())
        .and_then(|id| kw_meeting_core::capabilities(&id))
        .map_or(ProcessingStep::Unknown, |caps| {
            configured(local_only, caps.name.to_owned(), !caps.audio_leaves_device)
        });
    let summaries: SummarySettings = settings::get_strict_on(&mut *snapshot, SUMMARY_SETTINGS_KEY)
        .await
        .map_err(|_| "Could not verify the summary destination.")?
        .unwrap_or_default();
    let summary = crate::summaries::route(&summaries).map_or(ProcessingStep::Unknown, |route| {
        text_step(local_only, &route)
    });
    Ok(ProcessingStatus {
        local_only,
        speech,
        cleanup,
        meeting,
        summary,
        automatic_summaries: summaries.enabled,
    })
}

#[tauri::command]
pub async fn processing_status(state: State<'_, AppState>) -> Result<ProcessingStatus, String> {
    report(&state).await
}
