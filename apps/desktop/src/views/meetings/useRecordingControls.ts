import { askConfirm } from "../../components/ConfirmDialog";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  cancelMeeting,
  flushMeetingPanelNotes,
  getMeetingStatus,
  onMeetingOutcome,
  onMeetingTranscript,
  stopMeeting,
  type MeetingOutcome,
} from "../../lib/ipc";
import { meetingIsLive } from "../../lib/labels";
import { emptyLiveTranscript, foldTranscriptEvent, liveRows, type LiveRow } from "../../lib/liveTranscript";
import { discardQuestion, sameMeetingStart } from "../../lib/meetingView";
import { useTauriEvent } from "../../lib/useTauriEvent";
import type { MeetingStatus } from "../../lib/ipc";
import { meetingSession } from "../../lib/useMeetingSession";
import { ReadScope } from "../../lib/readScope";

type Controls = {
  status: MeetingStatus | null;
  cycle: number;
  elapsed: number | null;
  reload: () => Promise<void>;
  fail: (cause: unknown) => void;
  clearError: () => void;
};

export function useRecordingControls({ status, cycle, elapsed, reload, fail, clearError }: Controls) {
  const [starting, setStarting] = useState(false);
  const startPending = useRef(false);
  const stopPending = useRef<number | null>(null);
  const discardPending = useRef<number | null>(null);
  const [failedFlush, setFailedFlush] = useState<number | null>(null);
  const [completed, setCompleted] = useState<{ cycle: number; outcome: MeetingOutcome; rows: readonly LiveRow[] } | null>(null);
  const [live, setLive] = useState(emptyLiveTranscript);
  const captions = useRef({ cycle, text: live });
  const delivered = useRef<number | null>(null);
  const [scope] = useState(() => new ReadScope());
  const alive = useRef<() => boolean>(() => false);
  useEffect(() => {
    alive.current = scope.next();
    return () => scope.invalidate();
  }, [scope]);

  const recordAnother = () => {
    setCompleted(null);
    const text = emptyLiveTranscript();
    captions.current = { cycle: meetingSession.get().cycle, text };
    setLive(text);
  };
  useEffect(() => {
    if (captions.current.cycle !== cycle) recordAnother();
  }, [cycle]);
  useTauriEvent(onMeetingTranscript, event => {
    const current = meetingSession.get().cycle;
    if (delivered.current === current) return;
    const previous = captions.current;
    const text = foldTranscriptEvent(previous.cycle === current ? previous.text : emptyLiveTranscript(), event);
    captions.current = { cycle: current, text };
    setLive(text);
  }, fail);

  // The outcome event and Stop reply may arrive in either order. Commit
  // once and never let a late command replace the next meeting's captions.
  const accept = (result: MeetingOutcome, expected: number) => {
    if (meetingSession.get().cycle !== expected || delivered.current === expected) return;
    delivered.current = expected;
    const rows = result.outcome === "saved" && captions.current.cycle === expected
      ? liveRows(captions.current.text) : [];
    setCompleted({ cycle: expected, outcome: result, rows });
    setLive(emptyLiveTranscript());
    void meetingSession.refresh();
    void reload();
  };
  useTauriEvent(onMeetingOutcome, outcome => accept(outcome, meetingSession.get().cycle), fail);

  const start = (work: () => Promise<void>) => {
    if (startPending.current || meetingSession.get().state !== "idle") return;
    const active = alive.current;
    clearError();
    recordAnother();
    startPending.current = true;
    setStarting(true);
    void work().catch(cause => { if (active()) fail(cause); }).finally(() => {
      startPending.current = false;
      if (active()) setStarting(false);
      void meetingSession.refresh();
    });
  };

  const stop = () => {
    if (stopPending.current === cycle || cycle !== meetingSession.get().cycle) return;
    const active = alive.current;
    stopPending.current = cycle;
    clearError();
    setFailedFlush(null);
    void stopMeeting(status?.sessionId ?? null)
      .then(result => { if (active()) accept(result, cycle); })
      .catch(cause => { if (active() && cycle === meetingSession.get().cycle) fail(cause); })
      .finally(() => {
        if (stopPending.current === cycle) stopPending.current = null;
        if (delivered.current !== cycle) void meetingSession.refresh();
      });
  };

  const discard = (anyway: boolean) => {
    if (!status || discardPending.current === cycle) return;
    const active = alive.current;
    const same = () => active() && cycle === meetingSession.get().cycle;
    clearError();
    discardPending.current = cycle;
    void (async () => {
      const before = await getMeetingStatus();
      if (!same() || !meetingIsLive(before.state) || (status.sessionId && before.sessionId !== status.sessionId)) return;
      const began = Date.now() - before.elapsedSeconds * 1000;
      if (!await askConfirm(discardQuestion(elapsed ?? before.elapsedSeconds, anyway), { confirm: "Discard recording", destructive: true })) return;
      const after = await getMeetingStatus();
      if (!same() || !meetingIsLive(after.state) || before.sessionId !== after.sessionId || !sameMeetingStart(began, after, Date.now())) return;
      if (!anyway) {
        try { await flushMeetingPanelNotes(); }
        catch (cause) { if (same()) setFailedFlush(cycle); throw cause; }
      }
      if (!same()) return;
      await cancelMeeting(after.sessionId);
      if (same()) setFailedFlush(null);
    })().catch(cause => { if (same()) fail(cause); }).finally(() => {
      if (discardPending.current === cycle) discardPending.current = null;
    });
  };

  const saved = completed?.cycle === cycle ? completed : null;
  const rows = useMemo(() => liveRows(live), [live]);
  return { start, starting, stop, discard, recordAnother, notesFlushFailed: failedFlush === cycle,
    outcome: saved?.outcome ?? null, rows: saved?.rows ?? rows };
}
