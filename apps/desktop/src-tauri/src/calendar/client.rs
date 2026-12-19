//! Calendar client configuration, endpoints and credential slots.

use super::*;

/// Which calendar provider a command is about, as it crosses the wire.
/// Mirrors `kw_calendar_core::CalendarProviderKind`, which has no `Serialize`
/// of its own -- that crate has no reason to know about JSON at all, so the
/// wire vocabulary lives here instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum CalendarProvider {
    Google,
    Microsoft,
}

impl CalendarProvider {
    pub(super) const fn kind(self) -> CalendarProviderKind {
        match self {
            Self::Google => CalendarProviderKind::Google,
            Self::Microsoft => CalendarProviderKind::Microsoft,
        }
    }

    /// The value `calendar_events.provider` and `events_repo::row_id` use.
    pub(super) const fn wire_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Google => "Google Calendar",
            Self::Microsoft => "Microsoft Calendar",
        }
    }

    pub(super) fn endpoints(self) -> ProviderEndpoints {
        match self {
            Self::Google => ProviderEndpoints::google(),
            Self::Microsoft => ProviderEndpoints::microsoft(),
        }
    }
}

/// The settings key holding the client ID the user pasted in for `provider`.
/// Not a secret -- see the module doc on `kw_calendar_core` -- so it lives in
/// `kw_storage::settings` rather than the credential store.
pub(super) fn client_id_key(provider: CalendarProvider) -> &'static str {
    match provider {
        CalendarProvider::Google => "calendar.google.clientId",
        CalendarProvider::Microsoft => "calendar.microsoft.clientId",
    }
}

/// The settings key holding the email of the one account connected for
/// `provider`. This build supports at most one connected account per
/// provider at a time; connecting a different account replaces it -- see
/// [`CalendarRuntime::connect`].
pub(super) fn account_key(provider: CalendarProvider) -> &'static str {
    match provider {
        CalendarProvider::Google => "calendar.google.account",
        CalendarProvider::Microsoft => "calendar.microsoft.account",
    }
}

/// The settings key holding the most recent [`SyncOutcome`], so a status read
/// never needs the network to report what the last sync attempt found.
pub(super) fn last_sync_key(provider: CalendarProvider) -> &'static str {
    match provider {
        CalendarProvider::Google => "calendar.google.lastSync",
        CalendarProvider::Microsoft => "calendar.microsoft.lastSync",
    }
}

pub(super) fn now_epoch() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Secret edits are explicit: an omitted edit must never erase a saved value.
/// Debug intentionally omits Set's payload when callers inspect a pending edit.
#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SecretChange {
    Keep,
    Set { value: String },
    Clear,
}

impl std::fmt::Debug for SecretChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set { .. } => "Set { value: <redacted> }",
            Self::Clear => "Clear",
        })
    }
}

pub(super) fn custom_secret_slot() -> CmdResult<KeyRef> {
    KeyRef::new("calendar-google-custom-client")
        .ok_or_else(|| "invalid calendar custom client slot".to_owned())
}

pub(super) fn read_custom_secret(
    credentials: &dyn CredentialStore,
    provider: CalendarProvider,
) -> CmdResult<Option<Secret>> {
    if provider == CalendarProvider::Microsoft {
        return Ok(None);
    }
    match credentials.get(&custom_secret_slot()?) {
        Ok(secret) => Ok(Some(secret)),
        Err(kw_security::CredentialError::NotFound(_)) => Ok(None),
        Err(_) => Err("could not read the custom Google client secret".to_owned()),
    }
}

/// SQLite and the OS store cannot share a transaction. Read the old pair first,
/// change the credential first, then compensate if the atomic settings write
/// fails. Credential errors are static so a backend cannot echo a secret to IPC.
/// The caller supplies the final write so each command declares its settings
/// ownership in its body, where the settings audit can attribute it.
pub(super) async fn persist_custom_client<Fut>(
    db: &Db,
    credentials: &dyn CredentialStore,
    provider: CalendarProvider,
    client_id: Option<&str>,
    change: SecretChange,
    write_id: impl FnOnce(Option<String>) -> Fut,
) -> CmdResult<()>
where
    Fut: std::future::Future<Output = Result<(), kw_storage::StorageError>>,
{
    if provider == CalendarProvider::Microsoft && !matches!(change, SecretChange::Keep) {
        return Err("Outlook clients do not accept a Google client secret".to_owned());
    }
    let id = client_id.map(str::trim).filter(|id| !id.is_empty());
    if matches!(change, SecretChange::Set { .. }) && id.is_none() {
        return Err("a custom client ID is required to set a Google client secret".to_owned());
    }
    let previous_id = settings::get::<String>(db.pool(), client_id_key(provider))
        .await
        .map_err(|e| fail("could not read the client ID", e))?;
    let previous_secret = read_custom_secret(credentials, provider)?;
    let changed = previous_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        != id;
    let credential_changed = provider == CalendarProvider::Google
        && (changed || id.is_none() || !matches!(change, SecretChange::Keep));
    let slot = custom_secret_slot()?;
    if credential_changed {
        match change {
            SecretChange::Set { value } => credentials.set(&slot, &Secret::new(value)),
            SecretChange::Clear | SecretChange::Keep => credentials.delete(&slot),
        }
        .map_err(|_| "could not save the custom Google client secret".to_owned())?;
    }
    let result = write_id(id.map(str::to_owned)).await;
    if let Err(error) = result {
        if credential_changed {
            let restore = match previous_secret {
                Some(secret) => credentials.set(&slot, &secret),
                None => credentials.delete(&slot),
            };
            if restore.is_err() {
                return Err(
                    "could not save the client ID or restore the previous custom client secret"
                        .to_owned(),
                );
            }
        }
        return Err(fail("could not save the client ID", error));
    }
    Ok(())
}
