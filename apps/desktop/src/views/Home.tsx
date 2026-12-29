import { useEffect, useState } from "react";
import { Icon } from "../components/Icon";
import { useHomeTitles } from "../components/HomePrivacy";
import { homeActivity } from "../lib/activity";
import { parseStoredTime } from "../lib/dayGroups";
import { homeAgenda, homeMeeting } from "../lib/home";
import { getHotkeys, getNoteSummaries, getUpcomingMeetings, onCalendarChanged, onMeetingOutcome } from "../lib/ipc";
import { acceleratorLabel, pressableAccelerators } from "../lib/labels";
import type { ViewId } from "../lib/navigation";
import { listenUntilDisposed } from "../lib/tauriEvents";
import { eventTitle, providerFreshness, upcomingTime } from "../lib/upcoming";
import { useActivity } from "../lib/useActivity";
import { useMeetingSession } from "../lib/useMeetingSession";
import { useRefresh } from "../lib/useRefresh";
import "./home.css";

const recentNotes = () => getNoteSummaries({ limit: 5 });
const calendar = () => getUpcomingMeetings(6);
async function dictationShortcut() {
  const { bindings, registrations } = await getHotkeys();
  const binding = bindings.find(b => b.action === "dictation");
  const key = binding && pressableAccelerators(binding, registrations)[0];
  return key ? acceleratorLabel(key).text : "";
}

function ActivityLink({ open }: { open: () => void }) {
  const { data, failed, refresh } = useActivity();
  const activity = data && !failed ? homeActivity(data.snapshot, data.recordings.length, data.share) : null;
  const problem = failed ? "Couldn’t load activity." : data?.warnings.length ? "Some activity couldn’t be checked." : null;
  return <div className="home-activity-slot" role="status" aria-atomic="true">
    {activity === "recent" ? <button type="button" className="home-recent-activity" onClick={open}>
      <Icon name="clock" size={16} />Recent activity<Icon name="chevronRight" size={14} />
    </button> : activity && <button type="button" className="home-activity" onClick={open}>
      <Icon name="clock" size={18} />
      <span><strong>{activity.headline}</strong>{activity.detail && <small>{activity.detail}</small>}</span>
      <span className="home-activity-open">View activity<Icon name="chevronRight" size={16} /></span>
    </button>}
    {problem && <div className="home-activity-error">{problem}{" "}
      <button type="button" className="pill" onClick={() => void refresh()}>Try again</button>
    </div>}
  </div>;
}

export function Home({ onGoTo, onOpenNote }: { onGoTo: (view: ViewId) => void; onOpenNote: (id: number) => void }) {
  const notes = useRefresh(recentNotes);
  const upcoming = useRefresh(calendar);
  const shortcut = useRefresh(dictationShortcut);
  const session = useMeetingSession(true);
  const titles = useHomeTitles();
  const [now, setNow] = useState(() => new Date());
  // An excluded notification does not prove that the dashboard is excluded.
  const verified = session.fresh && !session.problem && session.status?.state === session.state;
  const meeting = homeMeeting(verified ? session.state : null, session.status?.recordingFile);
  const idle = verified && session.state === "idle";
  // Finishing a recording does not mean the person stopped sharing.
  // Keep the current visit covered until they choose to reveal the titles.
  const [covered, setCovered] = useState(false);
  useEffect(() => {
    if (session.state && session.state !== "idle") setCovered(true);
  }, [session.state]);
  const hidden = titles.hidden || !idle || covered;
  const toggleTitles = () => {
    if (titles.busy) return;
    if (!covered || titles.confirmed) void titles.change(!hidden);
    setCovered(false);
  };
  const agenda = homeAgenda(upcoming.error ? null : upcoming.data, now);
  const refreshNotes = notes.guard;
  const refreshCalendar = upcoming.guard;
  useEffect(() => {
    const refresh = () => {
      if (document.visibilityState !== "visible") return;
      setNow(new Date());
      void refreshNotes(async () => {});
      void refreshCalendar(async () => {});
    };
    const stopCalendar = listenUntilDisposed<void>(onCalendarChanged, () => { void refreshCalendar(async () => {}); });
    const stopMeeting = listenUntilDisposed(onMeetingOutcome, refresh);
    const clock = window.setInterval(() => setNow(new Date()), 30_000);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.clearInterval(clock);
      stopCalendar(); stopMeeting();
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [refreshNotes, refreshCalendar]);

  return <div className="view home-view" data-surface="home">
    <div className="home-start">
      <button type="button" className="home-task" onClick={() => onGoTo("dictation")}>
        <span className="home-symbol"><Icon name="dictation" size={23} /></span>
        <span><strong>Dictate</strong><small>{shortcut.data ? "Shortcut  " + shortcut.data : "Check setup and shortcuts"}</small></span>
        <Icon name="chevronRight" size={17} />
      </button>
      <button type="button" className="home-task" onClick={() => onGoTo("meetings")}>
        <span className="home-symbol"><Icon name="meetings" size={23} /></span>
        <span><strong>{meeting.label}</strong><small>{meeting.detail}</small></span>
        <Icon name="chevronRight" size={17} />
      </button>
    </div>
    <div className="home-status">
      <ActivityLink open={() => onGoTo("activity")} />
      {idle && (titles.ready || titles.busy) && <button type="button" className="pill home-privacy-toggle"
        aria-disabled={titles.busy} onClick={toggleTitles}>
        <Icon name="lock" size={15} />{titles.confirmed || covered ? "Show titles" : "Hide titles"}
      </button>}
    </div>
    {(!idle || titles.problem || titles.busy) && <div className="home-privacy">
      {!idle && <span className="muted">{verified ? "Titles are hidden during meetings." : "Titles are hidden until meeting status is confirmed."}</span>}
      {titles.busy && titles.feedback}{titles.problem}
    </div>}
    <div className="home-columns">
      <section aria-labelledby="home-recent">
        <h2 id="home-recent" className="section-label">recent notes</h2>
        {notes.error ? <p role="alert">Couldn’t load recent notes.{" "}
          <button className="pill" type="button" onClick={() => void refreshNotes(async () => {})}>Try again</button></p>
          : !notes.data ? <p role="status">Loading notes…</p>
          : notes.data.length === 0 ? <p className="muted">Notes you write or record will appear here.</p>
          : <ul className="home-list">{notes.data.map((note, index) => {
            const when = parseStoredTime(note.updatedAt ?? note.createdAt);
            const label = note.noteType === "meeting" ? "Meeting" : "Note";
            return <li key={note.id}>
              <button type="button" className="home-note" onClick={() => onOpenNote(note.id)}>
                <Icon name={note.noteType === "meeting" ? "meetings" : "notes"} />
                <span><strong dir="auto">{hidden ? label + " " + (index + 1) : note.title.trim() || "Untitled note"}</strong>
                  {when && <time dateTime={when.toISOString()}>{when.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</time>}
                </span><Icon name="chevronRight" size={16} />
              </button>
            </li>;
          })}</ul>}
        <button type="button" className="pill home-more" onClick={() => onGoTo("notes")}>All notes</button>
      </section>
      {agenda && <section aria-labelledby="home-upcoming">
        <h2 id="home-upcoming" className="section-label">upcoming</h2>
        {agenda.events.length === 0 ? <p className="muted">{agenda.hasCalendars ? "No upcoming meetings this week." : "No calendars selected."}</p>
          : <ul className="home-list">{agenda.events.map(event => <li className="home-event" key={event.id}>
            <Icon name="calendar" />
            <span><strong dir="auto">{hidden ? "Calendar event" : eventTitle(event)}</strong>
              <time dateTime={event.start}>{upcomingTime(event, now)}</time></span>
          </li>)}</ul>}
        {agenda.providers.map(p => {
          const info = providerFreshness(p, now);
          return info.settings ? <button key={p.provider} className="home-more pill" type="button" onClick={() => onGoTo("calendar")}>{info.text}</button>
            : <p key={p.provider} className="home-sync">{info.text}</p>;
        })}
      </section>}
    </div>
    {!!upcoming.error && <p className="muted">Couldn’t check your calendar.{" "}
      <button className="pill" type="button" onClick={() => void refreshCalendar(async () => {})}>Try again</button></p>}
  </div>;
}
