import { calendarProviderLabel, eventTitle, providerFreshness, upcomingEmpty, upcomingEmptyLabels, upcomingTime } from "../../lib/upcoming";
import { Icon } from "../../components/Icon";
import { getUpcomingMeetings } from "../../lib/ipc";
import type { ViewId } from "../../lib/navigation";
import type { Refreshed } from "../../lib/useRefresh";

export function UpcomingMeetings({ onGoTo, upcomingRead, syncError }: {
  onGoTo: (id: ViewId) => void;
  upcomingRead: Refreshed<Awaited<ReturnType<typeof getUpcomingMeetings>>>;
  syncError: string | null;
}) {
  const now = new Date();
  const upcomingGuard = upcomingRead.guard;
  const upcoming = upcomingRead.data;
  const emptyUpcoming = upcoming ? upcomingEmpty(upcoming) : null;
  return <section className="upcoming" aria-labelledby="upcoming-title">
    <div className="history-head"><h2 id="upcoming-title" className="section-label">upcoming</h2></div>
    {upcomingRead.error ? <div className="recent-error" role="alert">
      <p className="error">Couldn't load upcoming meetings: {upcomingRead.error}</p>
      <button type="button" className="pill" onClick={() => { void upcomingGuard(async () => {}); }}>Retry</button>
    </div> : !upcoming ? <div className="upcoming-loading" role="status" aria-label="Loading upcoming meetings">
      {[0, 1, 2].map(row => <span key={row} className="task-placeholder" aria-hidden="true" />)}
    </div> : <>
      {emptyUpcoming ? <p className="history-note">{upcomingEmptyLabels[emptyUpcoming]} {emptyUpcoming !== "no-events" ? <button type="button" className="pill" onClick={() => onGoTo("calendar")}><Icon name="calendar" size={16} />Calendar</button> : null}</p>
        : <ul className="upcoming-rows">{upcoming.events.map(event => <li key={event.id}>
          <span className="upcoming-time">{upcomingTime(event, now)}</span><span className="upcoming-title" dir="auto">{eventTitle(event)}</span><span className="upcoming-provider">{calendarProviderLabel(event.provider)}</span>
        </li>)}</ul>}
      {!emptyUpcoming && upcoming.hasMore ? <p className="history-note">and more this week</p> : null}
      <div className="calendar-freshness">{upcoming.providers.filter(provider => provider.connected).map(provider => {
        const freshness = providerFreshness(provider, now);
        return <p key={provider.provider}>{freshness.settings ? <button type="button" className="calendar-settings-link" onClick={() => onGoTo("calendar")}>{freshness.text}</button> : freshness.text}</p>;
      })}</div>
    </>}
    {syncError ? <p className="calendar-freshness error" role="alert">Couldn't sync calendars: {syncError} <button type="button" className="calendar-settings-link" onClick={() => onGoTo("calendar")}>See Settings</button></p> : null}
  </section>;
}
