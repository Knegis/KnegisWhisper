import { useCallback, useEffect, useRef, useState } from "react";
import { onDictationOutcome, pendingPaste, keptRecording, retryRecording, onMeetingState, onMeetingProgress, pendingMeetingDraft } from "../lib/ipc";
import { recordingLength } from "../lib/trash";
import { useTauriEvent } from "../lib/useTauriEvent";

type PendingItem = Awaited<ReturnType<typeof pendingPaste>>;

/** Recovery belongs to the window, including hotkey finishes on other pages. */
export function PendingPaste() {
  const [item, setItem] = useState<PendingItem>(null);
  const [failed, setFailed] = useState(false);
  const [copy, setCopy] = useState<{ id: number; ok: boolean } | null>(null);
  const request = useRef(0);
  const refresh = useCallback(async (dismiss: number | null = null) => {
    const current = ++request.current;
    try {
      const result = await pendingPaste(dismiss);
      if (current === request.current) {
        setItem(result);
        setFailed(false);
      }
    } catch {
      if (current === request.current) setFailed(true);
    }
  }, []);
  useTauriEvent(onDictationOutcome, (outcome) => {
    if (outcome.outcome === "failed") void refresh();
  });
  useEffect(() => {
    const read = () => { void refresh(); };
    read();
    window.addEventListener("focus", read);
    return () => { request.current += 1; window.removeEventListener("focus", read); };
  }, [refresh]);

  return <div className="unsaved-notices"><PendingMeetingDraft /><KeptRecording onTranscribed={() => { void refresh(); }} />{(item || failed) && <DictationRecovery key={item?.[0]} item={item} failed={failed} copy={copy} setCopy={setCopy} refresh={refresh} />}</div>;
}

function DictationRecovery({ item, failed, copy, setCopy, refresh }: {
  item: PendingItem;
  failed: boolean;
  copy: { id: number; ok: boolean } | null;
  setCopy: (value: { id: number; ok: boolean }) => void;
  refresh: (dismiss?: number) => Promise<void>;
}) {
  return (
    <aside className="interrupted-notice paste-recovery" aria-label="Dictation recovery">
      {item && <>
        <strong role="status">Your dictation wasn't pasted</strong>
        {item[2] && <p role="alert">{item[2]}</p>}
        <p>Kept in memory until you dismiss it or quit. Copy replaces your clipboard.</p>
        <details><summary>Show transcript</summary><p>{item[1]}</p></details>
        <div className="interrupted-notice-actions">
          <button type="button" className="secondary" onClick={async () => {
            try {
              await navigator.clipboard.writeText(item[1]);
              setCopy({ id: item[0], ok: true });
            } catch {
              setCopy({ id: item[0], ok: false });
            }
          }}>Copy transcript</button>
          <button type="button" onClick={() => { void refresh(item[0]); }}>Dismiss</button>
        </div>
        {copy?.id === item[0] && <p role="status">{copy.ok ? "Copied" : "Show the transcript and select the text to copy manually."}</p>}
      </>}
      {failed && <p role="alert">Couldn't check unsaved dictations. <button type="button" onClick={() => { void refresh(); }}>Retry</button></p>}
    </aside>
  );
}

/** A dictation whose transcription failed. Its audio is in memory and nowhere else. */
function KeptRecording({ onTranscribed }: { onTranscribed: () => void }) {
  const [item, setItem] = useState<[number, number] | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const request = useRef(0);
  const read = useCallback(async (discard: number | null = null) => {
    const current = ++request.current;
    try {
      const result = await keptRecording(discard);
      if (current !== request.current) return;
      setItem(result);
      setProblem(null);
    } catch {
      if (current === request.current) setProblem("Couldn't check for kept recordings.");
    }
  }, []);
  useTauriEvent(onDictationOutcome, (outcome) => {
    if (outcome.outcome === "failed") void read();
  });
  useEffect(() => {
    void read();
    return () => { request.current += 1; };
  }, [read]);
  if (!item) return null;
  const [id, milliseconds] = item;

  const retry = async () => {
    setBusy(true);
    setProblem(null);
    try {
      if (await retryRecording(id)) {
        onTranscribed();
        await read();
      } else {
        setProblem("No words were heard. Try another speech model, or discard the recording.");
      }
    } catch (error) {
      setProblem(typeof error === "string" ? error : "Couldn't transcribe the recording.");
    } finally {
      setBusy(false);
    }
  };

  return <aside className="interrupted-notice paste-recovery" aria-label="Recording recovery">
    <strong role="status">Couldn't transcribe your dictation</strong>
    <p>The recording ({recordingLength(milliseconds / 1000)}) is kept in memory until you transcribe it, discard it or quit. Try again uses the speech service chosen in Settings.</p>
    <div className="interrupted-notice-actions">
      <button type="button" className="secondary" disabled={busy} onClick={() => { void retry(); }}>{busy ? "Transcribing…" : "Try again"}</button>
      <button type="button" disabled={busy} onClick={() => { void read(id); }}>Discard recording</button>
    </div>
    {problem && <p role="alert">{problem}</p>}
  </aside>;
}

function PendingMeetingDraft() {
  const [item, setItem] = useState<[string, string] | null>(null);
  const [failed, setFailed] = useState(false);
  const [info, setInfo] = useState("");
  const request = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  const read = useCallback(async (dismiss: string | null = null) => {
    const current = ++request.current;
    try {
      const result = await pendingMeetingDraft(dismiss);
      if (current !== request.current) return;
      setItem(result);
      setFailed(false);
      if (dismiss || !result) setInfo("");
    } catch {
      if (current === request.current) setFailed(true);
    }
  }, []);
  useTauriEvent(onMeetingState, (state) => {
    window.clearTimeout(timer.current);
    if (state === "finishing") timer.current = window.setTimeout(() => { void read(); }, 600);
    else void read();
  });
  useTauriEvent(onMeetingProgress, (event) => {
    if (!event.progress || event.progress.stage === "saving-note" || event.progress.stage === "transcribing-recording") void read();
  });
  useEffect(() => {
    const focus = () => { void read(); };
    focus();
    window.addEventListener("focus", focus);
    return () => { request.current += 1; window.clearTimeout(timer.current); window.removeEventListener("focus", focus); };
  }, [read]);
  if (!item && !failed) return null;
  return <aside className="interrupted-notice paste-recovery" aria-label="Meeting draft recovery">
    {item && <>
      <strong role="status">Last meeting edit awaiting save</strong>
      <p>Copy your draft before quitting. Check Meetings for the saved note or recording recovery.</p>
      <details><summary>Show draft</summary><p>{item[1]}</p></details>
      <div className="interrupted-notice-actions">
        <button type="button" onClick={async () => {
          try { await navigator.clipboard.writeText(item[1]); setInfo("Copied"); }
          catch { setInfo("Show the draft and select the text to copy manually."); }
        }}>Copy draft</button>
        <button type="button" onClick={() => { void read(item[0]); }}>Dismiss copy</button>
      </div>
      {info && <p role="status">{info}</p>}
    </>}
    {failed && <p role="alert">Couldn’t check your draft. <button type="button" onClick={() => { void read(); }}>Retry</button></p>}
  </aside>;
}
