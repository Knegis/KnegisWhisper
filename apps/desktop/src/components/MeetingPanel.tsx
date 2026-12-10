import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { clock } from "../MeetingNotification";
import { confirmMeetingNotesFlush, onMeetingNotesFlush, onMeetingNotesFocus, setMeetingCalendar, stopMeeting, updateMeetingNotes, type MeetingStatus, type CalendarSetChoice } from "../lib/ipc";
import { calendarNoticeLabels, calendarProviderLabel, eventTitle, upcomingTime } from "../lib/upcoming";
import type { LiveRow } from "../lib/liveTranscript";
import { useAutosave } from "../lib/useAutosave";
import { Icon } from "./Icon";
import { NoteEditor } from "./NoteEditor";

type CalendarStatus = Pick<MeetingStatus, "sessionId" | "plan" | "calendarNotice" | "calendarChoices">;
type MeetingPanelProps = { session: number; elapsed: number; detail: string; alert: boolean; transcriptAllowed: boolean; rows: LiveRow[]; initialNotes: string | null; onProblem: (message: string) => void; calendarStatus: CalendarStatus | null };
const TABS = ["notes", "transcript"] as const;
type Tab = typeof TABS[number];

function LiveTranscriptList({ rows, container, active, nearBottom }: { rows: LiveRow[]; container: React.RefObject<HTMLDivElement | null>; active: boolean; nearBottom: React.RefObject<boolean> }) {
  useLayoutEffect(() => {
    const element = container.current;
    if (!element || !active) return;
    if (nearBottom.current) element.scrollTop = element.scrollHeight;
  }, [rows, container, active]);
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

export function MeetingPanel({ session, elapsed, detail, alert, transcriptAllowed, rows, initialNotes, onProblem, calendarStatus }: MeetingPanelProps) {
  const [tab, setTab] = useState<Tab>("notes");
  const [revealedSession, setRevealedSession] = useState<number | null>(null);
  const showDetails = transcriptAllowed || revealedSession === session;
  const draft = useRef<{ session: number; content: string } | null>(null);
  const content = draft.current?.session === session ? draft.current.content : initialNotes;
  const [stopProblem, setStopProblem] = useState<string | null>(null);
  /** Stop was pressed while the latest edit could not be saved (KNEG-592). */
  const [stopHeldBySave, setStopHeldBySave] = useState(false);
  const tabs = useRef<Partial<Record<Tab, HTMLButtonElement | null>>>({});
  const body = useRef<HTMLDivElement>(null);
  const nearBottom = useRef(true);
  const save = useCallback(async (patch: Partial<{ content: string }>) => {
    if (patch.content !== undefined) await updateMeetingNotes(patch.content);
  }, []);
  const autosave = useAutosave<{ content: string }>({ save });
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void onMeetingNotesFlush(requestId => {
      void (async () => {
        let error: string | null = null;
        try { await autosave.flush(); }
        catch (cause) { error = String(cause); }
        if (active) await confirmMeetingNotesFlush(requestId, error);
      })().catch(cause => { if (active) onProblem(String(cause)); });
    }).then(stop => { if (active) unlisten = stop; else stop(); })
      .catch(cause => { if (active) onProblem(String(cause)); });
    return () => { active = false; unlisten?.(); };
  }, [autosave.flush, onProblem]);
  // Take notes in the main window (KNEG-369): the notes tab, and the keyboard in the editor, or on
  // the button that shows the notes when they are covered for a screen share. Never uncovered from
  // here: that stays the person's own press in this window. A request made while the notes are
  // still loading, or the editor still being built, waits for it rather than being lost.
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
  // Stop saves what was typed first, so the note has the last edit. When that
  // save fails, the meeting goes on recording and the window says so, with
  // Stop recording anyway, as the Meetings page offers it (KNEG-418, KNEG-592):
  // otherwise this window could not end a meeting while its notes can't save.
  const stopNow = async () => {
    try {
      await stopMeeting();
      setStopProblem(null);
      setStopHeldBySave(false);
    } catch (err) {
      const message = String(err);
      setStopProblem(message);
      onProblem(message);
    }
  };
  const stop = async () => {
    try {
      await autosave.flush();
    } catch (err) {
      setStopHeldBySave(true);
      onProblem(String(err));
      return;
    }
    await stopNow();
  };

  return <div className="notify notify-recording notify-panel" data-tauri-drag-region="deep">
    <div className="notify-header" title="Drag to move">
      <span className="indicator indicator-recording" aria-hidden="true" />
      <span className="notify-body"><strong>Recording {clock(elapsed)}</strong><span className={alert ? "notify-detail notify-alert" : "notify-detail"}>{detail}</span></span>
      <button type="button" className="notify-record" onClick={() => { void stop(); }}>Stop<span className="notify-record-mark" aria-hidden="true"><Icon name="stop" size={14} /></span></button>
    </div>
    {showDetails && calendarStatus ? <CalendarRecordingLine key={calendarStatus.sessionId} status={calendarStatus} /> : null}
    <div className="notify-panel-body" data-tauri-drag-region="false" ref={body} onScroll={() => {
      const element = body.current;
      if (element && tab === "transcript") nearBottom.current = element.scrollHeight - element.scrollTop - element.clientHeight <= 8;
    }}>
      {autosave.status === "failed" && <p className="save-status error" role="alert">Couldn't save: {autosave.error} <button type="button" onClick={() => { void autosave.retry().catch(() => undefined); }}>Retry save</button></p>}
      {stopProblem && autosave.status !== "failed" && <p className="save-status error" role="alert">{stopProblem}</p>}
      {stopHeldBySave && autosave.status === "failed" && <p className="save-status caveat" role="status">The meeting is still recording, because your latest notes couldn't be saved. Stop recording anyway saves the meeting with the notes the app already has; your most recent edit may be missing. <button type="button" onClick={() => { void stopNow(); }}>Stop recording anyway</button></p>}
      <section id={`meeting-${session}-panel-notes`} role="tabpanel" aria-labelledby={`meeting-${session}-tab-notes`} hidden={tab !== "notes"}>
        {!showDetails ? <div>
          <p>This window may appear in screen shares. Your notes and calendar details are hidden.</p>
          <button type="button" onClick={() => setRevealedSession(session)}>Show notes and calendar for this meeting</button>
        </div> : content === null ? <p role="status">Loading your notes…</p> : <div className="note-editor-host"><NoteEditor key={session} noteId={session} initialContent={content} onReady={() => setEditorReady(session)} onChange={value => {
          draft.current = { session, content: value };
          autosave.schedule({ content: value });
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
