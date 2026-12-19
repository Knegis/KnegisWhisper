import { useEffect, useRef, useState, type ReactNode } from "react";
import { RecapItems } from "../../components/RecapItems";
import { getNoteSummary, getSummarySettings, onNoteSummaryChanged, type SummaryState } from "../../lib/ipc";
import { canFollowSource, recapStatus, recordingReceipt, type SavedMeeting } from "../../lib/meetingRecap";
import { listenUntilDisposed } from "../../lib/tauriEvents";

type Props = {
  outcome: SavedMeeting;
  onOpenNote: (id: number, row?: number) => void;
  onReviewSummary: (id: number) => void;
  children: ReactNode;
};

/** A save receipt is available even if reading the summary fails. This view
 * never queues recognition, retries a provider or copies generated text. */
export function MeetingRecap({ outcome, onOpenNote, onReviewSummary, children }: Props) {
  const id = outcome.noteId;
  const [summary, setSummary] = useState<SummaryState | null>(null);
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [problem, setProblem] = useState("");
  const [notice, setNotice] = useState("");
  const refresh = useRef<() => void>(() => {});
  const navigation = useRef(0);

  useEffect(() => {
    let active = true;
    let version = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = async () => {
      clearTimeout(timer);
      const read = ++version;
      try {
        const saved = await getNoteSummary(id);
        if (!active || read !== version || saved.noteId !== id) return;
        setSummary(saved);
        setProblem("");
        if (saved.status === "queued" || saved.status === "processing") timer = setTimeout(tick, 2000);
      } catch {
        if (active && read === version) setProblem("Couldn’t load the summary. Your saved note is still available in Notes.");
      }
    };
    const tick = () => { if (!document.hidden) void load(); };
    refresh.current = tick;
    const dispose = listenUntilDisposed(onNoteSummaryChanged, note => {
      if (id === note) tick();
    }, undefined, tick);
    void getSummarySettings().then(value => { if (active) setEnabled(value.enabled); }).catch(() => undefined);
    document.addEventListener("visibilitychange", tick);
    tick();
    return () => {
      active = false;
      navigation.current += 1;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", tick);
      dispose();
    };
  }, [id]);

  const openSource = async (row: number) => {
    if (!summary) return;
    const click = ++navigation.current;
    try {
      const current = await getNoteSummary(id);
      if (click !== navigation.current) return;
      if (canFollowSource(summary, current, row)) { onOpenNote(id, row); return; }
      refresh.current();
      setNotice("The summary or transcript changed. Check the latest version in Notes.");
    } catch {
      if (click === navigation.current) setNotice("Couldn’t check that source. Open the saved transcript in Notes.");
    }
  };
  return <div className="live-transcript meeting-recap" role="region" aria-label="Meeting recap">
    <header>
      <h2 className="section-label live-label">Meeting recap</h2>
      <p className="recap-receipt">Note saved · {recordingReceipt(outcome)}</p>
    </header>
    {outcome.languageNotice && <p className="live-note" role="alert">{outcome.languageNotice}</p>}
    <p className="live-note" role="status">{problem || recapStatus(summary, enabled)}</p>
    {problem && <button type="button" className="pill" onClick={() => refresh.current()}>Check again</button>}
    {summary && !problem && <RecapItems summary={summary} onSource={row => { void openSource(row); }} />}
    {notice && <p className="live-note" role="status">{notice}</p>}
    <div className="recap-review">
      <button type="button" className="pill" onClick={() => onReviewSummary(id)}>
        {summary?.content ? "Review and edit in Notes" : "Summary options in Notes"}
      </button>
      <span className="live-note">Check sources and edit before copying or sharing.</span>
    </div>
    {children}
  </div>;
}
