import { listenUntilDisposed } from "../lib/tauriEvents";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { clock } from "../MeetingNotification";
import { minimizeMeetingPanel, handoffMeetingEdit, onMeetingNotesHandoff, confirmMeetingNotesFlush, onMeetingNotesFlush, onMeetingNotesFocus, setMeetingCalendar, stopMeeting, updateMeetingNotes, type MeetingEdit, type MeetingStatus, type CalendarSetChoice } from "../lib/ipc";
import { calendarNoticeLabels, calendarProviderLabel, eventTitle, upcomingTime } from "../lib/upcoming";
import type { LiveRow } from "../lib/liveTranscript";
import { useAutosave } from "../lib/useAutosave";
import { Icon } from "./Icon";
import { LiveLanguageControl } from "./LiveLanguageControl";
import { NoteEditor } from "./NoteEditor";

type CalendarStatus = Pick<MeetingStatus, "sessionId" | "plan" | "calendarNotice" | "calendarChoices" | "state" | "liveLanguage">;
type MeetingPanelProps = { stalled: boolean; unsaved: boolean; session: number; elapsed: number; detail: string; loss?: string; alert: boolean; transcriptAllowed: boolean; rows: LiveRow[]; initialNotes: string | null; onProblem: (message: string) => void; calendarStatus: CalendarStatus | null };
const TABS = ["notes", "transcript"] as const;
type Tab = typeof TABS[number];

function LiveTranscriptList({ rows, container, active, nearBottom }: { rows: LiveRow[]; container: React.RefObject<HTMLDivElement | null>; active: boolean; nearBottom: React.RefObject<boolean> }) {
  useLayoutEffect(() => {
    const element = container.current;
    if (!element || !active) return;
    if (nearBottom.current) element.scrollTop = element.scrollHeight;
  }, [rows, container, active, nearBottom]);
  return <ol className="transcript-rows">{rows.map(row => <li key={row.id} className={row.committed ? undefined : "transcript-row-muted"}>
    <span className="transcript-clock">{clock(row.startSeconds)}</span>
    <span className="transcript-line">{row.speaker && <span className="transcript-speaker">{row.speaker}</span>}{row.speaker ? " " : null}<span dir="auto">{row.text}</span></span>
  </li>)}</ol>;
}

/** Both recording surfaces use the same controls. The backend's plan event,
 * followed by a status read in each window, is the only writer of the link. */
export function CalendarRecordingLine({ status }: { status: CalendarStatus }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const linked = status.plan?.calendar;
  const change = async (choice: CalendarSetChoice) => {
    if (!status.sessionId || busy) return;
    setBusy(true);
    setError(null);
    try {
      await setMeetingCalendar(status.sessionId, choice);
      setOpen(false);
    } catch (cause) { setError(String(cause)); }
    finally { setBusy(false); }
  };
  const choices = status.calendarChoices;
  if (!linked && !status.calendarNotice && choices.length === 0) return null;
  return <div className="recording-calendar" data-tauri-drag-region="false" aria-busy={busy}>
    <div className="calendar-line">
      <span>{linked ? (linked.title?.trim() ? `Linked to ${linked.title}` : "Linked to an untitled event") : status.calendarNotice ? calendarNoticeLabels[status.calendarNotice] : "Not linked"}</span>
      {linked ? <button type="button" className="pill" disabled={busy || !status.sessionId} onClick={() => { void change({ mode: "none" }); }}>Remove</button>
        : choices.length > 0 ? <button type="button" className="pill" disabled={busy || !status.sessionId} aria-expanded={open} onClick={() => setOpen(!open)}>Link to…</button> : null}
    </div>
    {open && !linked ? <div className="calendar-picker" role="group" aria-label="Link recording to an event">
      {choices.map(event => <button type="button" key={event.id} disabled={busy} onClick={() => { void change({ mode: "event", eventId: event.id }); }}>
        <span>{upcomingTime(event, new Date())} · {eventTitle(event)}</span><small>{calendarProviderLabel(event.provider)}{event.meetingLike ? "" : " · no invitees"}</small>
      </button>)}
      <button type="button" disabled={busy} onClick={() => setOpen(false)}>Cancel</button>
    </div> : null}
    {error ? <p className="error" role="alert">Couldn't change the calendar link: {error}</p> : null}
  </div>;
}

export function MeetingPanel({ stalled, unsaved, session, elapsed, detail, loss, alert, transcriptAllowed, rows, initialNotes, onProblem, calendarStatus }: MeetingPanelProps) {
  const [tab, setTab] = useState<Tab>("notes");
  const [revealedSession, setRevealedSession] = useState<number | null>(null);
  const showDetails = transcriptAllowed || revealedSession === session;
  const draft = useRef<MeetingEdit | null>(null);
  const sessionId = calendarStatus?.sessionId ?? null;
  const content = draft.current?.sessionId === sessionId ? draft.current.markdown : initialNotes;
  const [minimizeProblem, setMinimizeProblem] = useState<string | null>(null);
  const [stopProblem, setStopProblem] = useState<string | null>(null);
  const stopping = useRef(false);
  const [stopPending, setStopPending] = useState(false);
  const tabs = useRef<Partial<Record<Tab, HTMLButtonElement | null>>>({});
  const body = useRef<HTMLDivElement>(null);
  const nearBottom = useRef(true);
  const save = useCallback(async (patch: Partial<{ edit: MeetingEdit }>) => {
    if (patch.edit) await updateMeetingNotes(patch.edit);
  }, []);
  const autosave = useAutosave<{ edit: MeetingEdit }>({ save });
  const { flush } = autosave;
  useEffect(() => {
    let active = true;
    const stop = listenUntilDisposed(onMeetingNotesFlush, requestId => {
      void (async () => {
        let error: string | null = null;
        try { await flush(); }
        catch (cause) { error = String(cause); }
        if (active) await confirmMeetingNotesFlush(requestId, error);
      })().catch(cause => { if (active) onProblem(String(cause)); });
    }, cause => onProblem(String(cause)));
    return () => { active = false; stop(); };
  }, [flush, onProblem]);
  // Take notes in the main window (KNEG-369): the notes tab, and the keyboard in the editor, or on
  // the button that shows the notes when they are covered for a screen share. Never uncovered from
  // here: that stays the person's own press in this window. A request made while the notes are
  // still loading, or the editor still being built, waits for it rather than being lost.
  useEffect(() => onMeetingNotesHandoff(challenge => {
    if (!sessionId || challenge.sessionId !== sessionId) return;
    if (body.current) body.current.inert = true;
    void handoffMeetingEdit(challenge, draft.current).catch(() => {
      if (body.current) body.current.inert = false;
    });
  }), [sessionId]);

  const [focusWanted, setFocusWanted] = useState(false);
  const [editorReady, setEditorReady] = useState<number | null>(null);
  useEffect(() => onMeetingNotesFocus(() => { setTab("notes"); setFocusWanted(true); }), []);
  useEffect(() => {
    if (!focusWanted) return;
    const section = body.current?.querySelector<HTMLElement>(`#meeting-${session}-panel-notes`);
    const editor = editorReady === session ? section?.querySelector<HTMLElement>(".ProseMirror[contenteditable='true']") : null;
    const target = showDetails ? editor : section?.querySelector<HTMLElement>("button");
    if (!target) return;
    target.focus();
    setFocusWanted(false);
  }, [focusWanted, session, showDetails, content, editorReady]);
  const switchTab = (next: Tab, focus = false) => {
    setTab(next);
    if (focus) tabs.current[next]?.focus();
  };
  const stop = async () => {
    if (stopping.current) return;
    stopping.current = true;
    setStopPending(true);
    try {
      await stopMeeting(sessionId, draft.current ?? undefined);
      setStopProblem(null);
    } catch (err) {
      const message = String(err);
      setStopProblem(message);
      onProblem(message);
    } finally {
      stopping.current = false;
      setStopPending(false);
    }
  };

  return <div className="notify notify-recording notify-panel" data-tauri-drag-region="deep">
    <div className="notify-header" title="Drag to move">
      <span className={stalled ? "indicator" : "indicator indicator-recording"} aria-hidden="true" />
      <span className="notify-body" data-recording-indicator>
        <strong>{stalled ? "Stopped" : unsaved ? "Not saving" : "Recording"} {clock(elapsed)}</strong>
        <span className={alert ? "notify-detail notify-alert" : "notify-detail"}>
          <span role="status">{detail}</span>{loss && ` ${loss}`}
        </span>
      </span>
      <button type="button" className="notify-minimize" aria-label="Minimize meeting" title="Minimize meeting" data-tauri-drag-region="false"
        disabled={!sessionId || stopPending || stalled} onClick={event => {
          const button = event.currentTarget;
          setMinimizeProblem(null);
          // The window can come back by itself and may take the keyboard from the main window. The next space must not press this again.
          if (sessionId) void minimizeMeetingPanel(sessionId).then(() => button.blur())
            .catch(error => setMinimizeProblem(String(error)));
        }}><span aria-hidden="true">−</span></button>
      <button type="button" data-tauri-drag-region="false" className="notify-record" disabled={stopPending} onClick={() => { void stop(); }}>{stopPending ? "Stopping…" : "Stop"}<span className="notify-record-mark" aria-hidden="true"><Icon name="stop" size={14} /></span></button>
    </div>
    {minimizeProblem && <p className="save-status error" role="alert">{minimizeProblem}</p>}
    {showDetails && calendarStatus ? <CalendarRecordingLine key={"calendar-" + calendarStatus.sessionId} status={calendarStatus} /> : null}
    {showDetails && calendarStatus ? <LiveLanguageControl key={"language-" + sessionId} status={calendarStatus} /> : null}
    <div className="notify-panel-body" data-tauri-drag-region="false" ref={body} onScroll={() => {
      const element = body.current;
      if (element && tab === "transcript") nearBottom.current = element.scrollHeight - element.scrollTop - element.clientHeight <= 8;
    }}>
      {autosave.status === "failed" && <p className="save-status error" role="alert">Couldn't save: {autosave.error} <button type="button" onClick={() => { void autosave.retry().catch(() => undefined); }}>Retry save</button></p>}
      {stopProblem && <p className="save-status error" role="alert">{stopProblem}</p>}
      <section id={`meeting-${session}-panel-notes`} role="tabpanel" aria-labelledby={`meeting-${session}-tab-notes`} hidden={tab !== "notes"}>
        {!showDetails ? <div>
          <p>This window may appear in screen shares. Your notes and calendar details are hidden.</p>
          <button type="button" onClick={() => setRevealedSession(session)}>Show notes and calendar for this meeting</button>
        </div> : content === null || !sessionId ? <p role="status">Loading your notes…</p> : <div className="note-editor-host"><NoteEditor key={session} noteId={session} initialContent={content} onReady={() => setEditorReady(session)} onChange={value => {
          const revision = Math.max((draft.current?.revision ?? 0) + 1, Math.floor((performance.timeOrigin + performance.now()) * 1000));
          const edit = { sessionId, revision, markdown: value };
          draft.current = edit;
          // Main-window Stop and Quit read this in-memory snapshot, even during a slow disk save.
          void updateMeetingNotes(edit, true).catch(() => { /* The debounced save retries and reports errors. */ });
          autosave.schedule({ edit });
        }} /></div>}
      </section>
      <section id={`meeting-${session}-panel-transcript`} role="tabpanel" aria-labelledby={`meeting-${session}-tab-transcript`} hidden={tab !== "transcript"}>
        {transcriptAllowed ? <LiveTranscriptList rows={rows} container={body} active={tab === "transcript"} nearBottom={nearBottom} /> : <p className="muted">The live transcript is hidden because this window could not be excluded from screen capture.</p>}
      </section>
    </div>
    <div className="summary-tabs note-tabs notify-tabs" role="tablist" aria-label="Meeting view" data-tauri-drag-region="false">
      {TABS.map((value, index) => <button key={value} ref={element => { tabs.current[value] = element; }} id={`meeting-${session}-tab-${value}`} type="button" role="tab"
        aria-controls={`meeting-${session}-panel-${value}`} aria-selected={tab === value} tabIndex={tab === value ? 0 : -1}
        onClick={() => switchTab(value)} onKeyDown={event => {
          if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
          event.preventDefault();
          const next = event.key === "Home" ? 0 : event.key === "End" ? 1 : (index + 1) % 2;
          switchTab(TABS[next]!, true);
        }}>{value === "notes" ? "My notes" : "Transcript"}</button>)}
    </div>
  </div>;
}
