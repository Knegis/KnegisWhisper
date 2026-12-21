//! Map provider failures to the allowlisted calendar diagnostics.

use super::*;

/// Stable, allowlisted failure vocabulary. Provider prose and bodies never cross IPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CalendarProblem {
    Cancelled,
    TimedOut,
    AccessDenied,
    AdminConsentRequired,
    AppBlocked,
    ClientMisconfigured,
    ClientRejected,
    ReconnectRequired,
    Network,
    ProviderUnavailable,
    Storage,
    InvalidResponse,
}

/// Capture the original operation's location before handing the closure
/// to Result::map_err. Never log provider text, email, keys or SQL values.
#[track_caller]
pub(super) fn storage_problem<E: Into<kw_storage::StorageError>>(
) -> impl FnOnce(E) -> CalendarProblem {
    let at = std::panic::Location::caller();
    move |error| {
        let failure = error.into().diagnostic();
        tracing::warn!(operation = %at, %failure, "calendar storage operation failed");
        CalendarProblem::Storage
    }
}

/// These errors can contain credential-store details. Record only the
/// operation, never the source text or account slot.
#[track_caller]
pub(super) fn credential_problem() -> CalendarProblem {
    tracing::warn!(operation = %std::panic::Location::caller(), "calendar credential read failed");
    CalendarProblem::Storage
}

/// Classification has no I/O and examines only known codes, never arbitrary prose.
pub(super) fn classify(
    error: &CalendarError,
    provider: CalendarProvider,
    refresh: bool,
) -> CalendarProblem {
    use kw_calendar_core::ExchangeError;
    use CalendarProblem as P;
    match error {
        CalendarError::AuthorizationDenied { error, description } => {
            if error == "access_denied" {
                return P::AccessDenied;
            }
            if provider == CalendarProvider::Google
                && matches!(error.as_str(), "admin_policy_enforced" | "org_internal")
            {
                return P::AppBlocked;
            }
            if provider == CalendarProvider::Microsoft {
                if let Some(problem) = aad_problem(description.as_deref()) {
                    return problem;
                }
            }
            if error == "redirect_uri_mismatch" {
                P::ClientMisconfigured
            } else {
                P::InvalidResponse
            }
        }
        CalendarError::Exchange(ExchangeError::Rejected { error, description }) => {
            if provider == CalendarProvider::Microsoft {
                if let Some(problem) = aad_problem(description.as_deref()) {
                    return problem;
                }
            }
            match error.as_str() {
                "invalid_client" | "unauthorized_client" => P::ClientRejected,
                "invalid_grant" if refresh => P::ReconnectRequired,
                "redirect_uri_mismatch" => P::ClientMisconfigured,
                _ => P::InvalidResponse,
            }
        }
        CalendarError::Exchange(ExchangeError::HttpStatus { status: 500..=599 }) => {
            P::ProviderUnavailable
        }
        CalendarError::Exchange(ExchangeError::HttpStatus { .. }) => P::InvalidResponse,
        CalendarError::Exchange(ExchangeError::Http(error)) => {
            if error.is_decode() {
                P::InvalidResponse
            } else {
                P::Network
            }
        }
        CalendarError::Exchange(ExchangeError::Policy(_)) => P::Network,
        CalendarError::ReconnectRequired | CalendarError::NotConnected { .. } => {
            P::ReconnectRequired
        }
        CalendarError::Credential(_) | CalendarError::Storage(_) => P::Storage,
        _ => P::InvalidResponse,
    }
}

pub(super) fn problem_message(problem: CalendarProblem) -> String {
    match problem {
        CalendarProblem::Cancelled => "Connection cancelled.",
        CalendarProblem::TimedOut => "Sign-in timed out. Try again.",
        CalendarProblem::AccessDenied => "Calendar access was declined.",
        CalendarProblem::AdminConsentRequired => "Your administrator must approve calendar access.",
        CalendarProblem::AppBlocked => "Your organisation has blocked this app.",
        CalendarProblem::ClientMisconfigured => "The calendar client needs configuration.",
        CalendarProblem::ClientRejected => "The provider rejected this calendar client.",
        CalendarProblem::ReconnectRequired => "Reconnect this account to keep syncing.",
        CalendarProblem::Network => "Could not reach the calendar provider. Try again.",
        CalendarProblem::ProviderUnavailable => "The calendar provider is unavailable. Try again.",
        CalendarProblem::Storage => "Could not save or read calendar data.",
        CalendarProblem::InvalidResponse => "The calendar provider returned an invalid response.",
    }
    .to_owned()
}

pub(super) fn sync_failure(problem: CalendarProblem) -> SyncOutcome {
    let message = problem_message(problem);
    if problem == CalendarProblem::ReconnectRequired {
        SyncOutcome::TokenUnavailable {
            message,
            problem: Some(problem),
        }
    } else {
        SyncOutcome::Failed {
            message,
            problem: Some(problem),
        }
    }
}

fn aad_problem(description: Option<&str>) -> Option<CalendarProblem> {
    // Match a complete AADSTS code prefix, not a numeric substring in prose.
    description?.split_whitespace().find_map(|word| {
        let code = word.split_once(':')?.0;
        match code {
            "AADSTS65001" | "AADSTS90094" | "AADSTS90095" => {
                Some(CalendarProblem::AdminConsentRequired)
            }
            "AADSTS50011" | "AADSTS700016" => Some(CalendarProblem::ClientMisconfigured),
            _ => None,
        }
    })
}

pub(super) fn classify_sync(error: &kw_calendar_core::SyncError) -> CalendarProblem {
    use kw_calendar_core::SyncError;
    match error {
        SyncError::HttpStatus { status: 500..=599 } => CalendarProblem::ProviderUnavailable,
        SyncError::HttpStatus { status: 401 | 403 } => CalendarProblem::ClientMisconfigured,
        SyncError::Http(_) | SyncError::Policy(_) => CalendarProblem::Network,
        SyncError::Storage(_) => CalendarProblem::Storage,
        _ => CalendarProblem::InvalidResponse,
    }
}

pub(super) fn classify_redirect(error: &kw_calendar_core::RedirectError) -> CalendarProblem {
    use kw_calendar_core::RedirectError;
    match error {
        RedirectError::TimedOut => CalendarProblem::TimedOut,
        RedirectError::MalformedRequest => CalendarProblem::InvalidResponse,
        _ => CalendarProblem::Network,
    }
}
