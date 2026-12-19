//! List providers, bind credentials to selected destinations and run probes.

use super::*;

/// What would happen if dictation were pointed at this provider right now.
///
/// Three states rather than a boolean, because "we have not written the client"
/// and "you have not filled in the settings this provider needs" are different
/// problems with different fixes, and neither is "it works".
///
/// Derived by asking `route::resolve` rather than by listing provider ids here.
/// A hand-written list of which providers dispatch would be a second copy of the
/// match in `crates/transcription-core/src/route.rs`, and the two would part
/// company the first time a client was written.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Dispatch {
    /// A transport exists. Dictation would make a real request.
    Ready,
    /// A provider this build will not send to, with the reason.
    ///
    /// Not always "unwritten": Tinfoil is refused *deliberately*, because an
    /// unattested request would present as Tinfoil while providing none of the
    /// confidentiality the name means. The reason comes from the client rather
    /// than being composed here, so it says which case this is.
    NeedsClient { reason: String },
    /// The route cannot be resolved at all with what is configured.
    Unresolvable { reason: String },
}

/// A provider and whether it has a credential stored — *not* whether it works.
///
/// The distinction is the point. `configured` means a key is present;
/// `connected` requires a passing connection test, which only
/// [`probe_providers`] can establish; and `dispatch` is a third thing again —
/// whether this build can even send the request.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSummary {
    pub id: String,
    pub name: String,
    pub credential_slot: String,
    pub configured: bool,
    pub model_count: usize,
    /// The models on offer, so a picker never writes a model id by hand.
    pub models: Vec<String>,
    pub dispatch: Dispatch,
}

/// Ask the real router what it would do with this provider.
pub(super) fn dispatch_for(
    registry: &kw_provider_registry::Registry,
    provider_id: &str,
) -> Dispatch {
    if provider_id == "corti" {
        return Dispatch::NeedsClient {
            reason: kw_transcription_core::clients::CORTI_BATCH_UNAVAILABLE.into(),
        };
    }
    let settings = kw_transcription_core::RouteSettings {
        transcription_mode: Some("providers".to_owned()),
        cloud_transcription_provider: Some(provider_id.to_owned()),
        ..Default::default()
    };

    match kw_transcription_core::route::resolve(
        registry,
        &settings,
        &kw_transcription_core::RouteRequest::default(),
    ) {
        Ok(kw_transcription_core::Transport::ProviderClient {
            provider,
            model,
            language,
            corti,
            ..
        }) => {
            // Asked, not listed. Three of the four have clients now, and a
            // hand-written set of which would have been a second copy of the
            // match in `clients::shape` — parting company the first time one
            // was added, which is exactly what just happened.
            match kw_transcription_core::clients::shape(
                provider,
                model.as_deref(),
                language.as_deref(),
                corti.as_ref(),
            ) {
                Ok(_) => Dispatch::Ready,
                Err(err) => Dispatch::NeedsClient {
                    reason: err.to_string(),
                },
            }
        }
        Ok(_) => Dispatch::Ready,
        Err(err) => Dispatch::Unresolvable {
            reason: err.to_string(),
        },
    }
}

/// List transcription providers and whether each has a credential.
#[tauri::command]
pub fn providers(state: State<'_, AppState>) -> CmdResult<Vec<ProviderSummary>> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    Ok(registry
        .transcription
        .iter()
        .map(|p| {
            let configured = kw_security::corti_speech::provider_key(&p.credential_slot)
                .is_some_and(|slot| state.credentials().contains(&slot));
            ProviderSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                credential_slot: p.credential_slot.clone(),
                configured,
                model_count: p.models.len(),
                models: p.models.iter().map(|m| m.id.clone()).collect(),
                dispatch: dispatch_for(registry, &p.id),
            }
        })
        .collect())
}

/// One credential slot and whether a secret is stored in it.
///
/// `stored` is deliberately the only thing said about the value. There is no
/// command that reads a credential back, so a screen cannot display one and a
/// compromised renderer cannot exfiltrate one.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CredentialSlotStatus {
    pub slot: String,
    pub name: String,
    pub kind: kw_provider_registry::CredentialKind,
    /// Which parts of the application use this key, from the registry.
    pub used_for: Vec<String>,
    /// Which feature a custom endpoint belongs to; `None` for a provider, and
    /// for `custom`, your own server's key, which cleanup and summaries share.
    pub feature: Option<String>,
    /// A secret is present. This is NOT the same as the provider working.
    pub stored: bool,
}

/// Every credential slot, in registry order, with whether each is filled.
///
/// One call rather than one `provider_credential_present` per slot: there are
/// twenty-one, the screen re-reads after every save, and the list itself has to
/// come from the registry anyway so that no screen writes provider ids by hand.
#[tauri::command]
pub fn credential_slots(state: State<'_, AppState>) -> CmdResult<Vec<CredentialSlotStatus>> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    Ok(registry
        .credentials
        .iter()
        .map(|c| CredentialSlotStatus {
            slot: c.slot.clone(),
            name: c.name.clone(),
            kind: c.kind,
            used_for: c.used_for.clone(),
            feature: c.feature.clone(),
            stored: kw_security::corti_speech::provider_key(&c.slot)
                .is_some_and(|key| state.credentials().contains(&key)),
        })
        .collect())
}

/// Store a provider credential.
///
/// The value goes straight to the OS credential store and is never written to
/// SQLite, a settings row, or a log line.
#[tauri::command]
pub async fn provider_credential_set(
    app: AppHandle,
    state: State<'_, AppState>,
    slot: String,
    value: String,
) -> CmdResult<()> {
    store_provider_credential(&state, &slot, value, |origins| async move {
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

        let (send, receive) = tokio::sync::oneshot::channel();
        app.dialog()
            .message(format!(
                "Allow this key to be sent to these servers?\n\n{}",
                origins.join("\n")
            ))
            .title("Authorise custom provider key")
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Allow".into(),
                "Cancel".into(),
            ))
            .show(move |approved| {
                let _ = send.send(approved);
            });
        receive.await.unwrap_or(false)
    })
    .await
}

async fn store_provider_credential<F: std::future::Future<Output = bool>>(
    state: &AppState,
    slot: &str,
    value: String,
    confirm_custom: impl FnOnce(Vec<String>) -> F,
) -> CmdResult<()> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;

    // A frontend may only write to a slot the registry declares. Otherwise the
    // command is an arbitrary write into the user's keychain namespace.
    let entry = registry
        .credential_slot(slot)
        .map_err(|_| format!("{slot:?} is not a credential slot this application uses"))?;
    if entry.kind == kw_provider_registry::CredentialKind::Enterprise {
        return Err("Use the company account settings for this connector".into());
    }

    let key = kw_security::corti_speech::provider_key(slot)
        .ok_or_else(|| format!("{slot:?} is not a valid slot"))?;

    if value.trim().is_empty() {
        if slot == "corti" {
            let legacy = kw_security::KeyRef::new("corti").ok_or("Invalid legacy Corti slot")?;
            if state.credentials().contains(&legacy) {
                state
                    .credentials()
                    .delete(&legacy)
                    .map_err(|e| fail("could not remove the old Speech credential", e))?;
            }
        }
        return state
            .credentials()
            .delete(&key)
            .map_err(|e| fail("could not remove the credential", e));
    }

    let supplied = kw_security::Secret::new(value);
    if slot == "corti" {
        kw_security::corti_speech::SpeechClient::decode(&supplied).map_err(str::to_owned)?;
    }
    if slot == kw_reasoning_core::corti::MODELS_SLOT {
        kw_reasoning_core::corti::ModelsKey::decode(&supplied).map_err(str::to_owned)?;
    }
    if slot == "custom" {
        let pool = state.db().pool();
        let mut read = pool
            .begin()
            .await
            .map_err(|e| fail("could not read custom destinations", e))?;
        let origins = configured_custom_origins(&mut read).await?;
        read.commit()
            .await
            .map_err(|e| fail("could not read custom destinations", e))?;
        if !confirm_custom(origins.clone()).await {
            return Err("Custom key authorisation was cancelled.".into());
        }
        // Serialize route changes only during the final comparison and vault write.
        let mut current = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| fail("could not recheck custom destinations", e))?;
        if configured_custom_origins(&mut current).await? != origins {
            return Err(
                "The custom provider destinations changed. Review them and save the key again."
                    .into(),
            );
        }
        let refs: Vec<_> = origins.iter().map(String::as_str).collect();
        let stored = kw_security::endpoint_credential::bind_custom(&supplied, &refs)
            .map_err(|e| fail("could not authorise the custom key", e))?;
        state
            .credentials()
            .set(&key, &stored)
            .map_err(|e| fail("could not store the credential", e))?;
        return current
            .commit()
            .await
            .map_err(|e| fail("could not finish custom key authorisation", e));
    }
    state
        .credentials()
        .set(&key, &supplied)
        .map_err(|e| fail("could not store the credential", e))
}

/// Snapshot routing settings only while saving a fresh value supplied by the
/// user. Neither a settings write nor a request may rebind an existing key.
async fn configured_custom_origins(
    connection: &mut kw_storage::SqliteConnection,
) -> CmdResult<Vec<String>> {
    let transcription: kw_transcription_core::RouteSettings =
        kw_storage::settings::get_strict_on(&mut *connection, crate::dictation::ROUTE_SETTINGS_KEY)
            .await
            .map_err(|e| fail("could not read transcription settings", e))?
            .unwrap_or_default();
    let cleanup: crate::reasoning::CleanupSettings = kw_storage::settings::get_strict_on(
        &mut *connection,
        crate::reasoning::CLEANUP_SETTINGS_KEY,
    )
    .await
    .map_err(|e| fail("could not read cleanup settings", e))?
    .unwrap_or_default();
    let summaries: kw_notes_core::summary::SummarySettings = kw_storage::settings::get_strict_on(
        &mut *connection,
        crate::summaries::SUMMARY_SETTINGS_KEY,
    )
    .await
    .map_err(|e| fail("could not read summary settings", e))?
    .unwrap_or_default();
    let transcription_url = (transcription
        .cloud_transcription_provider
        .as_deref()
        .map(str::trim)
        == Some("custom"))
    .then_some(transcription.cloud_transcription_base_url)
    .flatten();
    let endpoints: Vec<_> = [
        transcription_url,
        cleanup.self_hosted_url,
        summaries.self_hosted_url,
    ]
    .into_iter()
    .flatten()
    .map(|url| url.trim().to_owned())
    .filter(|url| !url.is_empty())
    .collect();
    let refs: Vec<_> = endpoints.iter().map(String::as_str).collect();
    kw_security::endpoint_credential::custom_origins(&refs)
        .map_err(|e| fail("could not read the custom key's destinations", e))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod custom_credential_tests {
    use super::*;
    use kw_security::{endpoint_credential::get_for_endpoint, KeyRef, Secret};

    #[tokio::test]
    async fn changing_a_destination_during_confirmation_preserves_the_existing_key() {
        let state = AppState::in_memory().await.unwrap();
        let pool = state.db().pool();
        let original = "https://first.example";
        let changed = "https://second.example";
        kw_storage::settings::set(
            pool,
            crate::reasoning::CLEANUP_SETTINGS_KEY,
            &serde_json::json!({"selfHostedUrl":original}),
        )
        .await
        .unwrap();
        store_provider_credential(&state, "custom", "original".into(), |_| async { true })
            .await
            .unwrap();
        let result = store_provider_credential(
            &state,
            "custom",
            "replacement".into(),
            |origins| async move {
                assert_eq!(origins, [original]);
                kw_storage::settings::set(
                    pool,
                    crate::reasoning::CLEANUP_SETTINGS_KEY,
                    &serde_json::json!({"selfHostedUrl":changed}),
                )
                .await
                .unwrap();
                true
            },
        )
        .await;
        assert!(result.unwrap_err().contains("destinations changed"));
        let slot = KeyRef::new("custom").unwrap();
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, original)
                .unwrap()
                .expose(),
            "original"
        );
        assert!(get_for_endpoint(state.credentials(), &slot, changed).is_err());
    }

    #[tokio::test]
    async fn only_a_fresh_key_authorizes_the_configured_servers() {
        let state = AppState::in_memory().await.unwrap();
        let slot = KeyRef::new("custom").unwrap();
        assert!(
            store_provider_credential(&state, "custom", "fresh-key".into(), |_| async { true })
                .await
                .is_err()
        );
        let settings = [
            (
                crate::dictation::ROUTE_SETTINGS_KEY,
                serde_json::json!({"cloudTranscriptionProvider":" custom ", "cloudTranscriptionBaseUrl":"https://speech.example/v1"}),
            ),
            (
                crate::reasoning::CLEANUP_SETTINGS_KEY,
                serde_json::json!({"selfHostedUrl":"https://cleanup.example/v1"}),
            ),
            (
                crate::summaries::SUMMARY_SETTINGS_KEY,
                serde_json::json!({"selfHostedUrl":"https://summaries.example/v1"}),
            ),
        ];
        for (key, value) in &settings {
            kw_storage::settings::set(state.db().pool(), key, value)
                .await
                .unwrap();
        }
        state
            .credentials()
            .set(&slot, &Secret::new("legacy".into()))
            .unwrap();
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1").is_err()
        );
        store_provider_credential(&state, "custom", "fresh-key".into(), |origins| async move {
            assert_eq!(
                origins,
                [
                    "https://cleanup.example",
                    "https://speech.example",
                    "https://summaries.example"
                ]
            );
            true
        })
        .await
        .unwrap();
        for url in [
            "https://speech.example/v1",
            "https://cleanup.example/v2",
            "https://summaries.example/v1",
        ] {
            assert_eq!(
                get_for_endpoint(state.credentials(), &slot, url)
                    .unwrap()
                    .expose(),
                "fresh-key"
            );
        }
        // The generic settings store is writable by the renderer. It cannot
        // extend the authority already saved in the vault.
        kw_storage::settings::set(
            state.db().pool(),
            crate::reasoning::CLEANUP_SETTINGS_KEY,
            &serde_json::json!({"selfHostedUrl":"https://changed.example/v1"}),
        )
        .await
        .unwrap();
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://changed.example/v1").is_err()
        );
        assert!(
            store_provider_credential(&state, "custom", "replacement".into(), |_| async { false })
                .await
                .is_err()
        );
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1")
                .unwrap()
                .expose(),
            "fresh-key"
        );
        store_provider_credential(&state, "custom", "replacement".into(), |_| async { true })
            .await
            .unwrap();
        assert_eq!(
            get_for_endpoint(state.credentials(), &slot, "https://changed.example/v1")
                .unwrap()
                .expose(),
            "replacement"
        );
        assert!(
            get_for_endpoint(state.credentials(), &slot, "https://cleanup.example/v1").is_err()
        );
        store_provider_credential(&state, "custom", "".into(), |_| async { false })
            .await
            .unwrap();
        assert!(!state.credentials().contains(&slot));
    }

    #[tokio::test]
    async fn fresh_speech_credential_requires_the_complete_scope_and_clear_removes_the_old_slot() {
        let state = AppState::in_memory().await.unwrap();
        let legacy = KeyRef::new("corti").unwrap();
        let fresh = kw_security::corti_speech::provider_key("corti").unwrap();
        state
            .credentials()
            .set(&legacy, &Secret::new("legacy".into()))
            .unwrap();
        assert!(!state.credentials().contains(&fresh));
        for invalid in [
            "raw",
            r#"{"region":"us","tenant":"base","secret":"fixture"}"#,
            r#"{"region":"eu","tenant":"../another","clientId":"x","secret":"fixture"}"#,
        ] {
            assert!(
                store_provider_credential(&state, "corti", invalid.into(), |_| async { true })
                    .await
                    .is_err()
            );
        }
        let valid =
            r#"{"region":"fr","tenant":"base","clientId":"customer-client","secret":"test &+"}"#;
        store_provider_credential(&state, "corti", valid.into(), |_| async { true })
            .await
            .unwrap();
        assert_eq!(state.credentials().get(&fresh).unwrap().expose(), valid);
        assert_eq!(state.credentials().get(&legacy).unwrap().expose(), "legacy");
        store_provider_credential(&state, "corti", String::new(), |_| async { true })
            .await
            .unwrap();
        assert!(!state.credentials().contains(&fresh) && !state.credentials().contains(&legacy));
    }

    #[tokio::test]
    async fn generic_credential_changes_preserve_enterprise_slots() {
        let state = AppState::in_memory().await.unwrap();
        for slot in ["bedrock", "azure", "vertex"] {
            let key = KeyRef::new(slot).unwrap();
            state
                .credentials()
                .set(&key, &Secret::new("existing".into()))
                .unwrap();
            for value in ["replacement", ""] {
                assert!(
                    store_provider_credential(&state, slot, value.into(), |_| async { true })
                        .await
                        .is_err()
                );
                assert_eq!(state.credentials().get(&key).unwrap().expose(), "existing");
            }
        }
    }
}

/// Whether a credential exists for a slot. Never returns the value.
#[tauri::command]
pub fn provider_credential_present(state: State<'_, AppState>, slot: String) -> CmdResult<bool> {
    let key = kw_security::corti_speech::provider_key(&slot)
        .ok_or_else(|| format!("{slot:?} is not a valid slot"))?;
    Ok(state.credentials().contains(&key))
}

/// Run real connection tests against every configured provider.
///
/// This is the only thing that may establish "connected". It sends real requests
/// with the user's own credentials, which is why it is explicitly invoked rather
/// than run at startup — see `docs/NETWORK_BOUNDARY.md`.
#[tauri::command]
pub async fn probe_providers(state: State<'_, AppState>) -> CmdResult<ProbeReport> {
    let registry = kw_provider_registry::registry().map_err(|e| fail("provider registry", e))?;
    let transport =
        kw_provider_probe::PolicyTransport::new().map_err(|e| fail("network policy", e))?;

    // A tone, not speech: this build has no text-to-speech path yet, and the
    // report says so rather than implying recognition was verified.
    let audio = ProbeAudio::tone();

    kw_provider_probe::probe_configured(registry, state.credentials(), &transport, &audio)
        .await
        .map_err(|e| fail("connection test", e))
}
