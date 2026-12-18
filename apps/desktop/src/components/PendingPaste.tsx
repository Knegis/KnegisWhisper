import { useCallback, useEffect, useRef, useState } from "react";
import { onDictationOutcome, pendingPaste } from "../lib/ipc";
import { useTauriEvent } from "../lib/useTauriEvent";

/** Recovery belongs to the window, including hotkey finishes on other pages. */
export function PendingPaste() {
  const [item, setItem] = useState<[number, string] | null>(null);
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
    return () => { request.current++; window.removeEventListener("focus", read); };
  }, [refresh]);

  if (!item && !failed) return null;
  return (
    <aside className="interrupted-notice paste-recovery" aria-label="Dictation recovery">
      {item && <>
        <strong role="status">Couldn't paste your dictation</strong>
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
