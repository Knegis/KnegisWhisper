import { useCallback, useEffect, useRef, useState } from "react";
import type { LocalStatus, RecognitionStatus, ReviewPage } from "../../generated/ipc-types";
import { LANGUAGES } from "../../lib/controlBar";
import {
  getLocalStatus, getRecognition, startRecognition, cancelRecognition,
  reviewRecognition, acceptRecognition,
} from "../../lib/ipc";
import { jobMessage, modelOptions, reviewTime } from "../../lib/recognition";
import { message } from "../../lib/useRefresh";
import { Icon } from "../Icon";
import "./correction.css";

type Props = {
  noteId: number;
  disabled: boolean;
  initiallyOpen: boolean;
  flush: () => Promise<void>;
  onReplaced: () => Promise<void>;
};

export function Correction(props: Props) {
  const [open, setOpen] = useState(props.initiallyOpen);
  const opener = useRef<HTMLButtonElement>(null);
  return <>
    <button className="pill note-correction" type="button" disabled={props.disabled} ref={opener}
      aria-haspopup="dialog" onClick={() => setOpen(true)}>
      <Icon name="language" size={16} />Re-transcribe
    </button>
    {open && <Review {...props} close={() => {
      setOpen(false);
      opener.current?.focus();
    }} />}
  </>;
}

type Page = ReviewPage & { operation: string; offset: number };

function Review({ noteId, disabled, close, flush, onReplaced }: Props & { close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [status, setStatus] = useState<RecognitionStatus | null>(null);
  const [local, setLocal] = useState<LocalStatus | null>(null);
  const [language, setLanguage] = useState("");
  const [model, setModel] = useState("");
  const [checked, setChecked] = useState(false);
  const [page, setPage] = useState<Page | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const gate = useRef(false);
  const sequence = useRef(0);
  const alive = useRef(true);
  const job = status?.job ?? null;
  const processing = job?.stage === "processing";
  const ready = job?.stage === "ready";
  const available = modelOptions(local, language);
  const chosen = available.find(item => model === item.id) ?? available[0];
  const retry = job?.stage === "interrupted" || job?.stage === "failed";

  const refresh = useCallback(async (setup = false) => {
    const read = ++sequence.current;
    try {
      const current = await getRecognition(noteId);
      if (sequence.current !== read) return;
      setStatus(current);
      if (current.job?.stage === "ready") {
        const first = await reviewRecognition(noteId, current.job.operation, 0);
        if (sequence.current === read) setPage({ ...first, offset: 0, operation: current.job.operation });
      } else {
        setPage(null);
      }
      if (setup && !current.unavailable && current.job?.stage !== "ready") {
        const models = await getLocalStatus();
        if (sequence.current === read) {
          setLocal(models);
          setLanguage(current.job?.language ?? "");
          setModel(current.job?.model ?? "");
        }
      }
    } catch (cause) {
      if (sequence.current === read) setError(message(cause));
    }
  }, [noteId]);

  useEffect(() => {
    const node = dialog.current!;
    alive.current = true;
    node.showModal();
    void refresh(true);
    return () => {
      alive.current = false;
      sequence.current += 1;
      node.close();
    };
  }, [refresh]);

  useEffect(() => {
    if (!processing || pending || error) return;
    const timer = setTimeout(() => { void refresh(); }, 1200);
    return () => clearTimeout(timer);
  }, [processing, status, refresh, pending, error]);

  async function act(work: () => Promise<void>) {
    if (gate.current) return;
    gate.current = true;
    sequence.current++;
    setPending(true);
    setError("");
    setChecked(false);
    try {
      await work();
    } catch (cause) {
      if (alive.current) setError(message(cause));
    } finally {
      if (alive.current) setPending(false);
      gate.current = false;
    }
  }
  const browse = (operation: string, offset: number) => void act(async () => {
    const next = await reviewRecognition(noteId, operation, offset);
    if (alive.current) setPage({ ...next, offset, operation });
  });
  const approve = () => {
    if (!checked || job?.stage !== "ready" || !page || page.operation !== job.operation) return;
    void act(async () => {
      await flush();
      if (!alive.current) return;
      try {
        await acceptRecognition(noteId, job.operation, job.deleteAfter, checked);
      } catch (cause) {
        const saved = await getRecognition(noteId).catch(() => null);
        if (saved?.job?.operation !== job.operation || saved.job.stage !== "succeeded") throw cause;
      }
      if (!alive.current) return;
      await refresh();
      try {
        await onReplaced();
      } catch {
        if (alive.current) setError("Transcript saved. Reopen this note to reload its timestamps and sources.");
      }
    });
  };

  return <dialog className="correction-dialog" aria-labelledby="recognition-title" ref={dialog}
    onCancel={event => { event.preventDefault(); if (!gate.current) close(); }}>
    <div className="correction-heading">
      <h2 id="recognition-title">Re-transcribe meeting</h2>
      <button type="button" className="pill" onClick={close} disabled={pending}>Close</button>
    </div>
    <p>Run speech recognition again on the entire recording, in the language people spoke. This doesn’t translate the text. Audio stays on this computer.</p>
    {!status && !error && <p role="status">Checking the recording…</p>}
    <p role="status" aria-atomic="true">{jobMessage(job)}</p>
    {status?.unavailable && <p className="caveat">{status.unavailable}</p>}
    {error && <div role="alert" className="error">{error} <button type="button" disabled={pending}
      onClick={() => void act(() => refresh(true))}>Refresh</button></div>}
    {processing && <p>You can close this window. Open Activity from Home to review the result later. Your current transcript stays in place.</p>}
    {status && !status.unavailable && !processing && !ready && !error && <>
      {local && <div className="correction-fields">
        <label>Spoken language
          <select value={language} disabled={disabled || pending} onChange={event => setLanguage(event.target.value)}>
            <option value="">Choose a language</option>
            {LANGUAGES.map(([code, name]) => <option key={code} value={code}>{name}</option>)}
          </select>
        </label>
        {chosen && <label>Local speech model
          <select value={chosen.id} disabled={disabled || pending} onChange={event => setModel(event.target.value)}>
            {available.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
          </select>
        </label>}
      </div>}
      {local && !chosen && <p className="caveat">Install a compatible local Whisper model in Settings → Transcription. Base supports all listed languages. KB Whisper is for Swedish.</p>}
      <p>Your current transcript stays in place until you review and accept a replacement.</p>
      {status.deleteAfter && <p className="caveat">Your meeting was set to delete audio after transcription. Accepting a replacement will delete the recording.</p>}
      <button className="primary" type="button" disabled={!language || !chosen || disabled || pending} onClick={() => {
        if (!chosen || !language) return;
        void act(async () => {
          await startRecognition(noteId, chosen.id, language, job?.operation ?? null);
          if (alive.current) await refresh();
        });
      }}>{retry ? "Retry transcription" : "Start transcription"}</button>
    </>}
    {job && ready && page?.operation === job.operation && <>
      <div className="correction-lines" tabIndex={0} role="region" aria-label="Proposed transcript" key={page.offset}>
        {page.rows.map((row, i) => <p key={i}><span>{reviewTime(row.start)}</span>{row.text}</p>)}
      </div>
      {(page.total > page.rows.length) && <div className="correction-nav">
        <button type="button" disabled={pending || !page.offset} onClick={() => browse(job.operation, Math.max(0, page.offset - 20))}>Previous</button>
        <span role="status">{page.offset + 1}{page.rows.length > 1 && "–" + (page.offset + page.rows.length)} of {page.total}</span>
        <button type="button" disabled={pending || page.offset + page.rows.length >= page.total}
          onClick={() => browse(job.operation, page.offset + page.rows.length)}>Next</button>
      </div>}
      <p>Personal notes and your summary will stay. Speaker labels, manual transcript edits and links to the old transcript won’t carry over. Any pending summary will stop.</p>
      <label className="correction-confirm">
        <input type="checkbox" checked={checked} disabled={disabled || pending || !!status?.unavailable || !!error}
          onChange={event => setChecked(event.target.checked)} />
        {job.deleteAfter ? "Replace the transcript and its edits, then delete the recording as requested." : "Replace the transcript, including any manual edits and speaker labels."}
      </label>
      <button className="primary" type="button" disabled={disabled || pending || !checked || !!error || !!status?.unavailable}
        onClick={approve}>{job.deleteAfter ? "Replace and delete audio" : "Replace transcript"}</button>
    </>}
    {job && (processing || ready || retry) && <button className="secondary" type="button" disabled={pending || disabled}
      onClick={() => void act(async () => {
        await cancelRecognition(noteId, job.operation);
        if (alive.current) await refresh(true);
      })}>{processing ? "Cancel transcription" : ready ? "Discard proposal" : "Dismiss"}</button>}
  </dialog>;
}
