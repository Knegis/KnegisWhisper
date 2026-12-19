import { useId, useState } from "react";
import { LANGUAGES, languageLabel } from "../lib/controlBar";
import { changeMeetingLanguage, type MeetingStatus } from "../lib/ipc";
import { Icon } from "./Icon";
import { formatClock } from "../lib/clock";
import "./liveLanguage.css";

type Status = Pick<MeetingStatus, "sessionId" | "plan" | "liveLanguage" | "state">;
const spoken = (code: string) => languageLabel(code ? [code] : []);

/** Both windows get the effective change time from the recorder, never the UI clock. */
export function LiveLanguageControl({ status }: { status: Status }) {
  const hint = useId();
  const [sending, setSending] = useState<{ revision: number; code: string } | null>(null);
  const [error, setError] = useState<{ revision: number; text: string } | null>(null);
  const { sessionId, liveLanguage: live } = status;
  if (!sessionId || !live) return null;
  const unavailable = live.unavailable ?? (status.state === "recording" ? null : "Live transcription stopped.");
  const requested = live.requested ?? (sending?.revision === live.revision ? sending.code : null);
  const known = !live.current || LANGUAGES.some(([code]) => code === live.current);
  const change = async (code: string) => {
    if (unavailable || requested !== null || code === live.current) return;
    setError(null);
    setSending({ revision: live.revision, code });
    try { await changeMeetingLanguage(sessionId, live.revision, code); }
    catch (cause) {
      setSending(null);
      setError({ revision: live.revision, text: String(cause) });
    }
  };
  return <div className="live-language" data-tauri-drag-region="false">
    {live.warning && <span role="alert">{live.warning}</span>}
    {unavailable ? <details>
      <summary><Icon name="language" size={16} />{spoken(live.current)} · Why can’t I switch?</summary>
      <div>{unavailable} {status.plan?.deleteRecording
        ? "This meeting is set to delete the audio after a successful transcript. You can only re-transcribe while the audio is available."
        : "After saving, you can re-transcribe in Notes if the recording is available."}</div>
    </details> : <>
      <label>
        <Icon name="language" size={16} />
        <select aria-label="Spoken language for this meeting" aria-describedby={hint}
          value={requested ?? live.current} aria-disabled={requested !== null}
          onChange={event => { void change(event.currentTarget.value); }}>
          <option value="">Detect language</option>
          {!known ? <option value={live.current} disabled>{spoken(live.current)}</option> : null}
          {LANGUAGES.map(([code, name]) => <option key={code} value={code}>{name}</option>)}
        </select>
      </label>
      <span role="status" id={hint}>
        {requested !== null ? `Switching to ${spoken(requested)} after the current audio…` :
          live.revision > 0 ? `${spoken(live.current)} from ${formatClock(live.sinceSeconds)}` : "For this meeting"}
      </span>
      {error?.revision === live.revision ? <span role="alert">{error.text}</span> : null}
    </>}
  </div>;
}
