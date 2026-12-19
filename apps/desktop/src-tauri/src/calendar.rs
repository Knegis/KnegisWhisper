//! `Integrations > Calendar`: the Tauri command layer over `kw_calendar_core`
//! for Google/Microsoft OAuth plus event sync, and Apple's described-but-
//! unimplemented EventKit stub.
//!
//! # The one sender this file may construct
//!
//! `kw_calendar_core::TokenSender` is an unsealed trait -- Task 7's review
//! cleared that as a legitimate test double, on the understanding that
//! nothing in production would ever build a different implementation.
//! Nothing here does: [`kw_calendar_core::NetworkPolicySender`] is
//! constructed in exactly one place, [`CalendarRuntime::connect`] and
//! [`CalendarRuntime::sync`] each build their own short-lived one over the
//! same [`kw_network_policy::NetworkPolicy`] this application already owns,
//! and no other type in this file implements `TokenSender` at all. Every
//! calendar-list and event fetch in [`kw_calendar_core::google`] and
//! [`kw_calendar_core::microsoft`] goes through that same `NetworkPolicy`
//! directly, under the identical `RequestPurpose::UserConfiguredCalendarProvider`
//! -- no eighth purpose is introduced anywhere in this module.
//!
//! OAuth clients resolve from an Advanced custom override, then the app-owned
//! compile-time client. Google's optional desktop secret stays in Rust and is
//! used only at the token endpoint; custom secrets live in the credential store.
//!
//! # Honesty
//!
//! [`calendar_status`] never claims a provider is connected on the strength
//! of a credential merely being present. [`token_status`] checks the
//! credential store directly rather than trusting the database row alone --
//! see its doc comment -- and it makes no network call, matching every other
//! status command in this application (`meeting_status`, `credential_slots`;
//! see `docs/NETWORK_BOUNDARY.md`). The commands that do reach the
//! network are [`calendar_connect`], [`calendar_sync`] and the throttled
//! [`calendar_sync_if_stale`] invoked when Meetings opens. A sync's outcome,
//! including a failure, is persisted to
//! settings and folded back into the next `calendar_status` read, so a
//! failed sync is never silently indistinguishable from an empty, successful
//! one, and an expired token that could not be refreshed says so rather than
//! showing stale rows as current.

mod client;
pub use client::*;
mod problem;
pub use problem::*;
mod connection;
mod sync;
#[cfg(test)]
use sync::{sync_selected_calendars, time_error};
mod status;
pub use status::*;
mod events;
pub use events::*;

use crate::calendar_clients::{self, ClientChoice, ClientSource};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use kw_calendar_core::{
    apple, begin_authorization, calendars_repo, complete_authorization, credentials,
    ensure_fresh_access_token, events_repo, google, meetings, microsoft, tokens_repo,
    CalendarError, CalendarProviderKind, LoopbackReceiver, NetworkPolicySender, OAuthClientConfig,
    ProviderEndpoints,
};
use kw_network_policy::NetworkPolicy;
use kw_security::{CredentialStore, KeyRef, Secret};
use kw_storage::{settings, Db};
use serde::{Deserialize, Serialize};
use tauri::State;
use ts_rs::TS;

/// A command failure, as the frontend sees it. Mirrors `commands::CmdResult`.
type CmdResult<T> = Result<T, String>;

fn fail(context: &str, err: impl std::fmt::Display) -> String {
    format!("{context}: {err}")
}

/// How long to wait for the browser to complete the consent screen and come
/// back to the loopback receiver. Minutes, not seconds: unlike every other
/// timeout in this application this one is waiting on a person, not a
/// server.
const REDIRECT_WAIT: Duration = Duration::from_secs(300);

/// Consumers reread local data; the notification deliberately carries no data.
pub const CHANGED_EVENT: &str = "calendar-changed";

const PROVIDERS: [CalendarProvider; 2] = [CalendarProvider::Google, CalendarProvider::Microsoft];

const CALLBACK_PATH: &str = "/calendar/callback";

#[derive(Debug, Clone, Copy, Default, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum CalendarOperation {
    #[default]
    Idle,
    Connecting,
    Syncing,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PendingSignIn {
    pub authorize_url: String,
    pub browser_opened: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum LeftoverOrigin {
    Openwhispr,
    Earlier,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct LeftoverConnection {
    pub email: String,
    pub origin: LeftoverOrigin,
}

#[derive(Default)]
struct OperationState {
    operation: CalendarOperation,
    pending_sign_in: Option<PendingSignIn>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

#[derive(Default)]
struct ProviderControl {
    guard: tokio::sync::Mutex<()>,
    state: Mutex<OperationState>,
    last_attempt: Mutex<Option<Instant>>,
}

impl ProviderControl {
    fn state(&self) -> std::sync::MutexGuard<'_, OperationState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn try_acquire(&self, operation: CalendarOperation) -> Option<OperationGuard<'_>> {
        let guard = self.guard.try_lock().ok()?;
        self.state().operation = operation;
        Some(OperationGuard {
            control: self,
            _guard: guard,
        })
    }

    fn acquire(&self, operation: CalendarOperation) -> CmdResult<OperationGuard<'_>> {
        self.try_acquire(operation)
            .ok_or_else(|| "a calendar connection or sync is already in progress".to_owned())
    }

    fn attempt_clock(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.last_attempt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Clear status even if the command future is dropped, before releasing its guard.
struct OperationGuard<'a> {
    control: &'a ProviderControl,
    _guard: tokio::sync::MutexGuard<'a, ()>,
}
impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        *self.control.state() = OperationState::default();
    }
}

fn cleanup_key(provider: CalendarProvider) -> &'static str {
    match provider {
        CalendarProvider::Google => "calendar.google.cleanupRefs",
        CalendarProvider::Microsoft => "calendar.microsoft.cleanupRefs",
    }
}

/// Already-fetched calendar metadata; installing it cannot reach the network.
enum GrantCalendars {
    Google(Vec<google::CalendarListEntry>),
    Microsoft(Vec<microsoft::CalendarListEntry>),
}

/// Drop after operation guards, including error exits, so listeners see the
/// completed local state. A failed operation can still have changed cleanup data.
struct NotifyOnCompletion<'a>(&'a (dyn Fn() + Send + Sync));
impl Drop for NotifyOnCompletion<'_> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/* -------------------------------------------------------------- the runtime */

/// What connecting an account, or syncing one, needs: the database,
/// credential store, and network boundary the rest of the application
/// already built, plus independent provider guards. Operations for the same
/// provider refuse overlapping clicks; Google and Outlook can run together.
pub struct CalendarRuntime {
    db: Db,
    credentials: Arc<dyn CredentialStore>,
    policy: NetworkPolicy,
    google: ProviderControl,
    microsoft: ProviderControl,
    browser_opener: Option<fn(&str) -> std::io::Result<()>>,
    confirm_account: Option<Arc<ConfirmAccount>>,
    on_changed: Arc<dyn Fn() + Send + Sync>,
}

type ConfirmAccount =
    dyn Fn(Option<&str>, &str) -> tokio::sync::oneshot::Receiver<bool> + Send + Sync;

impl std::fmt::Debug for CalendarRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalendarRuntime").finish_non_exhaustive()
    }
}

impl CalendarRuntime {
    #[must_use]
    pub fn new(db: Db, credentials: Arc<dyn CredentialStore>, policy: NetworkPolicy) -> Self {
        Self {
            db,
            credentials,
            policy,
            google: ProviderControl::default(),
            microsoft: ProviderControl::default(),
            browser_opener: None,
            confirm_account: None,
            on_changed: Arc::new(|| {}),
        }
    }

    /// The app supplies an emitter; tests can count completions without Tauri.
    #[must_use]
    pub fn with_notifier(mut self, on_changed: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_changed = on_changed;
        self
    }

    pub fn with_account_confirmation(mut self, app: tauri::AppHandle) -> Self {
        use tauri_plugin_dialog::{DialogExt as _, MessageDialogButtons};
        self.confirm_account = Some(Arc::new(move |previous, new| {
            let (send, receive) = tokio::sync::oneshot::channel();
            let message = match previous {
                Some(old) => format!("Replace the connected calendar account {old} with {new}?"),
                None => format!("Connect the calendar account {new} to KnegisWhisper?"),
            };
            app.dialog()
                .message(message)
                .title("Confirm calendar account")
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Connect".into(),
                    "Cancel".into(),
                ))
                .show(move |answer| {
                    let _ = send.send(answer);
                });
            receive
        }));
        self
    }

    fn notify_on_completion(&self) -> NotifyOnCompletion<'_> {
        NotifyOnCompletion(self.on_changed.as_ref())
    }

    fn control(&self, provider: CalendarProvider) -> &ProviderControl {
        match provider {
            CalendarProvider::Google => &self.google,
            CalendarProvider::Microsoft => &self.microsoft,
        }
    }
}

/* --------------------------------------------------------- opening a browser */

/// The program and arguments that open `url` in the system's default
/// browser, chosen per platform.
///
/// A hand-rolled mapping rather than a `shell`/`opener` Tauri plugin, for the
/// same reason `crates/audio-core::system_audio` reimplements loopback
/// capture on top of `cpal` instead of a new dependency: the actual need is
/// a handful of lines. On Windows this deliberately calls `rundll32
/// url.dll,FileProtocolHandler` rather than `cmd /c start` -- `cmd.exe`
/// re-parses its whole command line for shell metacharacters (`&`, `|`, ...)
/// regardless of how the arguments were quoted on the way in, and an OAuth
/// authorize URL is exactly the kind of string that contains `&` between its
/// own query parameters. `rundll32` calls the DLL export directly with the
/// URL as a literal argument, so there is no shell in the loop to
/// reinterpret it.
#[cfg(not(target_os = "linux"))]
fn browser_command(url: &str) -> (&'static str, Vec<String>) {
    #[cfg(target_os = "windows")]
    {
        (
            "rundll32",
            vec!["url.dll,FileProtocolHandler".to_owned(), url.to_owned()],
        )
    }
    #[cfg(target_os = "macos")]
    {
        ("open", vec![url.to_owned()])
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        ("xdg-open", vec![url.to_owned()])
    }
}

pub(crate) async fn open_in_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        kw_platform::open_browser_uri(url).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (program, args) = browser_command(url);
        std::process::Command::new(program).args(args).spawn()?;
        Ok(())
    }
}

/* ------------------------------------------------------------------ commands */

/// A local-only Meetings read; opening the page chooses separately whether to sync.
#[tauri::command]
pub async fn calendar_upcoming(
    state: State<'_, crate::state::AppState>,
    limit: u32,
) -> CmdResult<UpcomingMeetings> {
    upcoming_at(state.db(), Utc::now(), limit).await
}

/// Recording Start offers cached choices without waiting for a network operation.
#[tauri::command]
pub async fn meeting_calendar_candidates(
    state: State<'_, crate::state::AppState>,
) -> CmdResult<CalendarCandidates> {
    candidates_at(state.db(), Utc::now()).await
}

#[tauri::command]
pub async fn calendar_sync_if_stale(
    runtime: State<'_, Arc<CalendarRuntime>>,
) -> CmdResult<Vec<ProviderSync>> {
    runtime.sync_if_stale().await
}

#[tauri::command]
pub async fn calendar_status(
    state: State<'_, crate::state::AppState>,
    runtime: State<'_, Arc<CalendarRuntime>>,
) -> CmdResult<CalendarStatus> {
    let mut google =
        provider_status(state.db(), state.credentials(), CalendarProvider::Google).await?;
    let mut microsoft =
        provider_status(state.db(), state.credentials(), CalendarProvider::Microsoft).await?;
    for (provider, status) in [
        (CalendarProvider::Google, &mut google),
        (CalendarProvider::Microsoft, &mut microsoft),
    ] {
        let state = runtime.control(provider).state();
        status.operation = state.operation;
        status.pending_sign_in = state.pending_sign_in.clone();
    }
    Ok(CalendarStatus {
        google,
        microsoft,
        apple: apple::support(),
    })
}

/// Keep the legacy command's argument names while applying the same safe
/// pair update and secret-clearing rule as the Advanced custom-client command.
#[tauri::command]
pub async fn calendar_set_client_id(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
    client_id: String,
) -> CmdResult<()> {
    let _notify = runtime.notify_on_completion();
    // Serialize client edits with connect and sync so a grant cannot be issued
    // while its client configuration is being replaced.
    let _guard = runtime.control(provider).acquire(CalendarOperation::Idle)?;
    let pool = runtime.db.pool();
    persist_custom_client(
        &runtime.db,
        runtime.credentials.as_ref(),
        provider,
        Some(client_id.as_str()),
        SecretChange::Keep,
        |id| async move {
            if let Some(id) = id {
                settings::set(pool, client_id_key(provider), &id).await
            } else {
                settings::remove(pool, client_id_key(provider)).await
            }
        },
    )
    .await
}

#[tauri::command]
pub async fn calendar_set_custom_client(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
    client_id: Option<String>,
    google_secret: SecretChange,
) -> CmdResult<()> {
    let _notify = runtime.notify_on_completion();
    // Serialize client edits with connect and sync so a grant cannot be issued
    // while its client configuration is being replaced.
    let _guard = runtime.control(provider).acquire(CalendarOperation::Idle)?;
    let pool = runtime.db.pool();
    persist_custom_client(
        &runtime.db,
        runtime.credentials.as_ref(),
        provider,
        client_id.as_deref(),
        google_secret,
        |id| async move {
            if let Some(id) = id {
                settings::set(pool, client_id_key(provider), &id).await
            } else {
                settings::remove(pool, client_id_key(provider)).await
            }
        },
    )
    .await
}

#[tauri::command]
pub async fn calendar_connect(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
) -> CmdResult<ConnectOutcome> {
    runtime.connect(provider).await
}

/// Disconnect whichever account is connected for `provider`. A no-op,
/// successfully, if none is.
#[tauri::command]
pub async fn calendar_disconnect(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
) -> CmdResult<()> {
    runtime.disconnect(provider).await
}

/// Cancellation never waits for the operation guard it is meant to release.
#[tauri::command]
pub async fn calendar_cancel_connect(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
) -> CmdResult<()> {
    runtime.cancel_connect(provider);
    Ok(())
}

#[tauri::command]
pub async fn calendar_remove_leftover(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
    email: String,
) -> CmdResult<()> {
    runtime.remove_leftover(provider, &email).await
}

#[tauri::command]
pub async fn calendar_retry_cleanup(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
) -> CmdResult<()> {
    let _notify = runtime.notify_on_completion();
    let _guard = runtime.control(provider).acquire(CalendarOperation::Idle)?;
    runtime
        .process_cleanup(provider)
        .await
        .map_err(problem_message)
}

#[tauri::command]
pub async fn calendar_sync(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
) -> CmdResult<SyncOutcome> {
    runtime.sync(provider).await
}

/// Toggle whether one calendar is synced and visible to local readers.
/// Selecting it permits its cached snapshot immediately; the next sync refreshes it.
#[tauri::command]
pub async fn calendar_set_selected(
    runtime: State<'_, Arc<CalendarRuntime>>,
    provider: CalendarProvider,
    calendar_id: String,
    selected: bool,
) -> CmdResult<()> {
    let _notify = runtime.notify_on_completion();
    let _guard = runtime.control(provider).acquire(CalendarOperation::Idle)?;
    calendars_repo::set_selected(runtime.db.pool(), provider.kind(), &calendar_id, selected)
        .await
        .map_err(|e| fail("could not save the calendar selection", e))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests;
