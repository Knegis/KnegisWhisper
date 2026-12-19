//! Local calendar freshness, upcoming events and recording-link candidates.

use super::*;

/// A small, local projection for the Meetings page. Times are copied exactly
/// from the normalised snapshot; presenting them in local time belongs to UI.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpcomingEvent {
    pub id: String,
    pub provider: CalendarProvider,
    pub calendar_id: String,
    pub title: Option<String>,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProviderFreshness {
    pub provider: CalendarProvider,
    pub connected: bool,
    pub selected_calendars: u32,
    pub last_attempt_at: Option<String>,
    pub last_success_at: Option<String>,
    pub last_outcome: Option<SyncOutcome>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct UpcomingMeetings {
    pub events: Vec<UpcomingEvent>,
    pub has_more: bool,
    pub providers: Vec<ProviderFreshness>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CandidateEvent {
    pub id: String,
    pub provider: CalendarProvider,
    pub calendar_id: String,
    pub title: Option<String>,
    pub start: String,
    pub end: String,
    pub meeting_like: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct CalendarCandidates {
    pub events: Vec<CandidateEvent>,
    pub auto: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum SyncSkip {
    NotConnected,
    Fresh,
    Busy,
    NoSelectedCalendars,
}

#[derive(Debug, Clone, Serialize, TS)]
pub struct ProviderSync {
    pub provider: CalendarProvider,
    pub outcome: Option<SyncOutcome>,
    pub skipped: Option<SyncSkip>,
}

/// Internal recording-start input retains the whole event for participant and
/// link resolution. Explicit choices may include solo blocks; Auto may not.
#[derive(Debug, Clone)]
pub(crate) struct CalendarEventAt {
    pub provider: CalendarProvider,
    pub row: events_repo::EventRow,
    pub meeting_like: bool,
}

pub(super) fn parse_instant(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// Take the later valid attempt from the monotonic and wall clocks. Ignoring a
/// future wall clock prevents an OS clock correction from suppressing syncs.
pub(super) fn is_fresh(
    since_memory: Option<Duration>,
    persisted_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    since_memory.is_some_and(|elapsed| elapsed < Duration::from_secs(300))
        || persisted_at.is_some_and(|at| {
            at <= now && now.signed_duration_since(at) < chrono::Duration::seconds(300)
        })
}

pub(super) async fn cache_is_bound(
    db: &Db,
    provider: CalendarProvider,
    email: &str,
) -> CmdResult<bool> {
    calendars_repo::cache_is_bound(db.pool(), provider.wire_str(), email)
        .await
        .map_err(|e| fail("could not read calendar cache ownership", e))
}

/// Every public reader checks the native cache owner. The final boolean lets
/// the scheduler refresh a selected calendar from an older profile privately.
pub(super) async fn provider_freshness(
    db: &Db,
    provider: CalendarProvider,
) -> CmdResult<(ProviderFreshness, Option<String>, bool)> {
    let account = settings::get::<String>(db.pool(), account_key(provider))
        .await
        .map_err(|e| fail("could not read the calendar account", e))?;
    let bound = match account.as_deref() {
        Some(email) => cache_is_bound(db, provider, email).await?,
        None => false,
    };
    let record = settings::get::<SyncRecord>(db.pool(), last_sync_key(provider))
        .await
        .map_err(|e| fail("could not read calendar freshness", e))?
        .filter(|r| bound && r.account == account);
    let selected = if let Some(email) = account.as_deref() {
        calendars_repo::list_calendars(db.pool(), provider.kind(), email)
            .await
            .map_err(|e| fail("could not read calendar selection", e))?
            .iter()
            .filter(|c| c.is_selected)
            .count()
    } else {
        0
    };
    let gated_account = account
        .clone()
        .filter(|_| record.as_ref().is_some_and(|r| r.snapshot_version == 1));
    Ok((
        ProviderFreshness {
            provider,
            connected: account.is_some(),
            selected_calendars: if bound {
                u32::try_from(selected).unwrap_or(u32::MAX)
            } else {
                0
            },
            last_attempt_at: record.as_ref().map(|r| r.at.clone()),
            last_success_at: record.as_ref().and_then(|r| r.last_success_at.clone()),
            last_outcome: record.map(|r| r.outcome),
        },
        gated_account,
        selected > 0,
    ))
}

/// Both projections share the same account/version gate and selected-calendar
/// repository read. Unreadable rows cannot participate in pure selection rules.
async fn calendar_window(
    db: &Db,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> CmdResult<(Vec<events_repo::EventRow>, Vec<ProviderFreshness>)> {
    let mut rows = Vec::new();
    let mut providers = Vec::new();
    for provider in PROVIDERS {
        let (freshness, gated_account, _) = provider_freshness(db, provider).await?;
        if let Some(email) = gated_account {
            let (events, _) =
                events_repo::list_overlapping(db.pool(), provider.kind(), &email, from, to)
                    .await
                    .map_err(|e| fail("could not read calendar events", e))?;
            rows.extend(events);
        }
        providers.push(freshness);
    }
    Ok((rows, providers))
}

fn row_provider(row: &events_repo::EventRow) -> CalendarProvider {
    match row.provider {
        "microsoft" => CalendarProvider::Microsoft,
        _ => CalendarProvider::Google,
    }
}

impl From<events_repo::EventRow> for UpcomingEvent {
    fn from(row: events_repo::EventRow) -> Self {
        Self {
            provider: row_provider(&row),
            id: row.id,
            calendar_id: row.calendar_id,
            title: row.summary,
            start: row.start_time,
            end: row.end_time,
        }
    }
}

pub(super) async fn upcoming_at(
    db: &Db,
    now: DateTime<Utc>,
    limit: u32,
) -> CmdResult<UpcomingMeetings> {
    if !(1..=20).contains(&limit) {
        return Err("calendar upcoming limit must be between 1 and 20".to_owned());
    }
    let horizon = now
        .checked_add_signed(chrono::Duration::days(7))
        .unwrap_or(DateTime::<Utc>::MAX_UTC);
    let (rows, providers) = calendar_window(db, now, horizon).await?;
    let (events, has_more) = meetings::upcoming(now, &rows, limit as usize);
    Ok(UpcomingMeetings {
        events: events.into_iter().map(UpcomingEvent::from).collect(),
        has_more,
        providers,
    })
}

/// Read the snapshot at the recording's actual start instant. The extra second
/// in the half-open repository window includes the inclusive ten-minute lead.
/// This function takes only a database and time: it cannot refresh a token or
/// wait for a provider operation, even while a network sync is in progress.
pub(crate) async fn calendar_events_at(
    db: &Db,
    at: DateTime<Utc>,
) -> CmdResult<Vec<CalendarEventAt>> {
    let end = at
        .checked_add_signed(chrono::Duration::seconds(601))
        .unwrap_or(DateTime::<Utc>::MAX_UTC);
    let (rows, _) = calendar_window(db, at, end).await?;
    Ok(meetings::time_matches(at, &rows)
        .into_iter()
        .map(|row| CalendarEventAt {
            provider: row_provider(&row),
            meeting_like: meetings::is_meeting_like(&row),
            row,
        })
        .collect())
}

pub(super) async fn candidates_at(db: &Db, at: DateTime<Utc>) -> CmdResult<CalendarCandidates> {
    let matches = calendar_events_at(db, at).await?;
    let mut meeting_like = matches
        .iter()
        .filter(|event| meetings::eligible_for_automatic_link(&event.row));
    let auto = meeting_like
        .next()
        .filter(|_| meeting_like.next().is_none())
        .map(|event| event.row.id.clone());
    let events = matches
        .into_iter()
        .map(|event| CandidateEvent {
            provider: event.provider,
            id: event.row.id,
            calendar_id: event.row.calendar_id,
            title: event.row.summary,
            start: event.row.start_time,
            end: event.row.end_time,
            meeting_like: event.meeting_like,
        })
        .collect();
    Ok(CalendarCandidates { events, auto })
}
