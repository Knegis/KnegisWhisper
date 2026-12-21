//! Connection status and the account-bound token and sync snapshot projections.

use super::*;

/// What happened when someone clicked "Connect".
///
/// A held operation guard is the only command-level refusal. Every consent,
/// transport, provider and persistence failure has a stable classified outcome.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum ConnectOutcome {
    Connected {
        account_email: String,
        calendars: u32,
    },
    Denied {
        reason: String,
    },
    Failed {
        problem: CalendarProblem,
    },
}

/// What one sync attempt found. Both the command's own return value and
/// what [`CalendarRuntime::record_sync`] persists to settings use this shape.
/// If recording fails, the command reports Storage and the previous durable
/// record remains available; a successful fetch must not hide that failure.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum SyncOutcome {
    Completed {
        events_upserted: u32,
        events_removed: u32,
        /// Per-calendar failures within an otherwise-completed sync -- a
        /// calendar list refresh can succeed while one calendar's events
        /// fail, and reporting only the aggregate would hide which one.
        calendar_errors: Vec<String>,
    },
    /// The grant needs reconnection, including a rejected refresh grant or a
    /// changed client binding. A transport failure belongs to Failed instead:
    /// retrying the network is sufficient and need not discard the connection.
    TokenUnavailable {
        #[serde(default)]
        problem: Option<CalendarProblem>,
        message: String,
    },
    Failed {
        #[serde(default)]
        problem: Option<CalendarProblem>,
        message: String,
    },
}

/// A sync outcome together with when it happened, persisted to settings so
/// [`calendar_status`] can report it without a network call.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SyncRecord {
    /// RFC 3339.
    pub at: String,
    pub outcome: SyncOutcome,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub snapshot_version: u32,
    /// Most recent complete success for this account; partial attempts for the
    /// same account preserve this timestamp.
    #[serde(default)]
    pub last_success_at: Option<String>,
}

/// Whether a token is on file and, if so, whether it is still within its
/// recorded expiry.
///
/// A local read, not a network probe -- reaching the network on every status
/// poll is exactly what `docs/NETWORK_BOUNDARY.md` rules out for a passive
/// status command. `Missing` covers both "never connected" and "the
/// credential is gone even though the database row is still there", which is
/// also possible after a credential-store reset. Disconnect removes its row.
/// Checking the credential
/// store directly, rather than trusting the row's mere existence, is what
/// keeps that decision from ever reading back as "connected".
///
/// `RefreshFailed` exists because `expires_at` alone cannot distinguish "past
/// its expiry, never tried since" from "past its expiry, and the most recent
/// attempt to refresh it already failed" -- see [`combine_token_status`].
/// Reporting the second case as plain `NeedsRefresh`, the way this type used
/// to before a token could carry a known, recorded failure, is what let
/// `calendar_status` say "Connected -- the next sync refreshes it
/// automatically" in the same payload as a `SyncOutcome::TokenUnavailable`
/// telling the user to reconnect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum TokenStatus {
    Active,
    NeedsRefresh,
    Missing,
    RefreshFailed { message: String },
    ReconnectRequired,
}

pub(super) async fn token_status(
    db: &Db,
    credentials: &dyn CredentialStore,
    kind: CalendarProviderKind,
    email: &str,
) -> CmdResult<TokenStatus> {
    let Some(row) = tokens_repo::read(db.pool(), kind, email)
        .await
        .map_err(|e| fail("could not read the stored token", e))?
    else {
        return Ok(TokenStatus::Missing);
    };
    let Some(key_ref) = KeyRef::new(&row.token_ref) else {
        return Ok(TokenStatus::Missing);
    };
    if !credentials.contains(&key_ref) {
        return Ok(TokenStatus::Missing);
    }
    let provider = match kind {
        CalendarProviderKind::Google => CalendarProvider::Google,
        CalendarProviderKind::Microsoft => CalendarProvider::Microsoft,
    };
    let custom = settings::get::<String>(db.pool(), client_id_key(provider))
        .await
        .map_err(storage_problem())
        .map_err(problem_message)?;
    let choice = calendar_clients::resolve(kind, custom.as_deref(), None);
    let expected = match &choice {
        ClientChoice::AppOwned(client) | ClientChoice::Custom(client) => Some(client.client_id()),
        ClientChoice::Missing => None,
    };
    let binding = match credentials::bundle_client_id(credentials, &key_ref) {
        Ok(binding) => binding,
        Err(CalendarError::Credential(kw_security::CredentialError::NotFound(_))) => {
            return Ok(TokenStatus::Missing)
        }
        Err(CalendarError::Bundle(_)) => return Ok(TokenStatus::ReconnectRequired),
        Err(_) => return Err(problem_message(credential_problem())),
    };
    if binding.is_none() || binding.as_deref() != expected {
        return Ok(TokenStatus::ReconnectRequired);
    }
    Ok(if row.expires_at > now_epoch() {
        TokenStatus::Active
    } else {
        TokenStatus::NeedsRefresh
    })
}

/// Fold the most recent recorded sync's own attempt to resolve this token
/// into what [`token_status`] derived from the row and the credential store
/// alone.
///
/// Pure, taking already-computed inputs, so the decision is testable without
/// a database or a credential store -- `token_status`'s own async I/O is a
/// separate concern from this one.
///
/// Only `NeedsRefresh` is ever downgraded. `Active` means the cached access
/// token is not due to expire yet, which can only be true because a refresh
/// succeeded (or was never needed) more recently than any recorded failure
/// -- `ensure_fresh_access_token` never advances `expires_at` on a failed
/// attempt, so `Active` and a *current* recorded `TokenUnavailable` cannot
/// both be true at once. `Missing` already says everything there is to say.
///
/// A `NeedsRefresh` paired with a recorded `TokenUnavailable` is not merely
/// "expired, untested" -- it is definitively broken *right now*, because the
/// only way the row's `expires_at` could have moved back into the future
/// since that recorded failure is a refresh that succeeded, which would have
/// produced `Active` instead. Any other recorded outcome (`Completed`,
/// `Failed` for a non-token reason, or none at all) leaves `NeedsRefresh`
/// exactly as `token_status` reported it: expired, but not known to be
/// broken.
pub(super) fn combine_token_status(
    row_status: TokenStatus,
    last_sync: Option<&SyncRecord>,
) -> TokenStatus {
    if row_status != TokenStatus::NeedsRefresh {
        return row_status;
    }
    match last_sync.map(|record| &record.outcome) {
        Some(SyncOutcome::TokenUnavailable { message, .. }) => TokenStatus::RefreshFailed {
            message: message.clone(),
        },
        _ => TokenStatus::NeedsRefresh,
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSummary {
    pub id: String,
    pub summary: String,
    pub is_primary: bool,
    pub is_selected: bool,
    /// What sync actually wrote for this calendar, not the provider's own
    /// total -- see `kw_calendar_core::events_repo::count_events`.
    pub event_count: i64,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub email: String,
    pub token: TokenStatus,
    pub calendars: Vec<CalendarSummary>,
    pub last_sync: Option<SyncRecord>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    /// Whether an effective client exists, from either a custom ID or this build.
    pub client_id_configured: bool,
    /// The saved custom client ID, shown back because a client ID is not a secret.
    pub custom_client_id: Option<String>,
    /// Whether the effective client comes from a custom override, this app, or is missing.
    pub client_source: ClientSource,
    /// Whether the credential store contains a custom Google secret; false for Microsoft.
    pub custom_google_secret_configured: bool,
    /// Whether this build provides an app-owned client for the provider.
    pub app_client_available: bool,
    pub account: Option<AccountStatus>,
    pub operation: CalendarOperation,
    pub pending_sign_in: Option<PendingSignIn>,
    pub cleanup_pending: u32,
    pub leftover: Vec<LeftoverConnection>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CalendarStatus {
    pub google: ProviderStatus,
    pub microsoft: ProviderStatus,
    pub apple: kw_calendar_core::AppleCalendarSupport,
}

pub(super) async fn provider_status(
    db: &Db,
    credentials: &dyn CredentialStore,
    provider: CalendarProvider,
) -> CmdResult<ProviderStatus> {
    let custom_client_id = settings::get::<String>(db.pool(), client_id_key(provider))
        .await
        .map_err(|e| fail("could not read the client ID", e))?;
    let custom_google_secret_configured =
        provider == CalendarProvider::Google && credentials.contains(&custom_secret_slot()?);
    let client_source =
        calendar_clients::resolve(provider.kind(), custom_client_id.as_deref(), None).source();
    let app_client_available =
        calendar_clients::resolve(provider.kind(), None, None).source() == ClientSource::App;
    let client_id_configured = client_source != ClientSource::Missing;

    let account_email = settings::get::<String>(db.pool(), account_key(provider))
        .await
        .map_err(|e| fail("could not read the connected account", e))?;

    let leftover = tokens_repo::list(db.pool(), provider.kind())
        .await
        .map_err(storage_problem())
        .map_err(problem_message)?
        .into_iter()
        .filter(|(email, _)| account_email.as_ref() != Some(email))
        .map(|(email, row)| {
            let positional = row
                .token_ref
                .strip_prefix(&format!("calendar-{}-", provider.wire_str()))
                .is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                });
            LeftoverConnection {
                email,
                origin: if positional {
                    LeftoverOrigin::Openwhispr
                } else {
                    LeftoverOrigin::Earlier
                },
            }
        })
        .collect();
    let cleanup: Vec<String> = settings::get_or(db.pool(), cleanup_key(provider), Vec::new())
        .await
        .map_err(storage_problem())
        .map_err(problem_message)?;
    let account = match account_email {
        None => None,
        Some(email) => {
            let token = token_status(db, credentials, provider.kind(), &email).await?;
            let bound = cache_is_bound(db, provider, &email).await?;
            let rows = if bound {
                calendars_repo::list_calendars(db.pool(), provider.kind(), &email)
                    .await
                    .map_err(|e| fail("could not read the calendar list", e))?
            } else {
                Vec::new()
            };

            let mut calendars = Vec::with_capacity(rows.len());
            for row in rows {
                let event_count =
                    events_repo::count_events(db.pool(), provider.wire_str(), &row.id)
                        .await
                        .map_err(|e| fail("could not count events", e))?;
                calendars.push(CalendarSummary {
                    id: row.id,
                    summary: row.summary,
                    is_primary: row.is_primary,
                    is_selected: row.is_selected,
                    event_count,
                });
            }

            let last_sync = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
                .await
                .map_err(|e| fail("could not read the last sync record", e))?
                .filter(|r| bound && r.account.as_deref() == Some(email.as_str()));
            // Never let a bare `NeedsRefresh` read as "will refresh
            // automatically" once a sync has already tried that and
            // recorded that it failed -- see `combine_token_status`.
            let token = combine_token_status(token, last_sync.as_ref());

            Some(AccountStatus {
                email,
                token,
                calendars,
                last_sync,
            })
        }
    };

    Ok(ProviderStatus {
        operation: CalendarOperation::Idle,
        pending_sign_in: None,
        cleanup_pending: u32::try_from(cleanup.len()).unwrap_or(u32::MAX),
        leftover,
        client_id_configured,
        custom_client_id,
        client_source,
        custom_google_secret_configured,
        app_client_available,
        account,
    })
}
