import { forwardRef, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { NoteEditor } from "./NoteEditor";
import { askConfirm } from "./ConfirmDialog";
import { processingFor } from "../lib/processing";
import { ProcessingDisclosure } from "./ProcessingDisclosure";
import { getProcessingStatus, type ProcessingStatus, getNoteSummary, getSummaryReadiness, generateNoteSummary, cancelNoteSummary, updateNoteSummary, exportNoteSummary, onNoteSummaryChanged, type SummaryState, type SummaryReadiness, type SummarySetupTarget } from "../lib/ipc";
import { summaryProgressText } from "../lib/summaryProgress";
import { summaryModelName } from "../lib/meetingView";
import { useAutosave, type AutosaveStatus } from "../lib/useAutosave";
import { SummarySaver } from "../lib/summarySave";
import { listenUntilDisposed } from "../lib/tauriEvents";

import { RecapItems } from "./RecapItems";
import { canFollowSource } from "../lib/meetingRecap";

export type SummaryPaneHandle = { flush: () => Promise<void>; draft: () => string; discardDraft: () => void; unsaved: () => boolean; settle: () => Promise<void> };
/**
 * `onSaveStatus` hears this pane's autosave status as it changes, so the note
 * toolbar's "Saved" can cover the summary too (KNEG-398). Pass a stable
 * function, such as a state setter.
 */
export const SummaryPane = forwardRef<SummaryPaneHandle, {
  noteId: number;
  visible: boolean;
  hasTranscript: boolean | null;
  focusOnReady: boolean;
  onSetup: (target: SummarySetupTarget) => Promise<void>;
  onSource: (row: number) => void;
  onSaveStatus?: (status: AutosaveStatus) => void;
  onEdit: () => void;
  readOnly?: boolean;
  source: object;
  onState: (summary: SummaryState | null) => void;
}>(function SummaryPane({
  noteId, visible, hasTranscript, focusOnReady, onSetup, onSource, onSaveStatus, onEdit, readOnly = false, source, onState,
}, ref) {
  const actionRef = useRef<HTMLButtonElement>(null);
  const focusedReturn = useRef(false);
  const [state, setState] = useState<SummaryState | null>(null);
  // The transcript derives section headings from the very same revision.
  useEffect(() => onState(state), [onState, state]);
  const current = useRef<SummaryState | null>(null);
  const dirty = useRef(false);
  const summaryDraft = useRef("");
  const editVersion = useRef(0);
  const operation = useRef(0);
  const readSequence = useRef(0);
  const running = useRef(false);
  const saveFailure = useRef<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editorKey, setEditorKey] = useState(0);
  const [pending, setPending] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [processing, setProcessing] = useState<ProcessingStatus | null>(null);
  const [readiness, setReadiness] = useState<SummaryReadiness | null>(null);
  const [readinessError, setReadinessError] = useState<string | null>(null);
  const readinessGeneration = useRef(0);
  useEffect(() => {
    if (focusOnReady && visible && state !== null && (readiness !== null || readinessError !== null) && hasTranscript !== null && !focusedReturn.current) {
      focusedReturn.current = true;
      actionRef.current?.focus();
    }
  }, [focusOnReady, visible, state, readiness, readinessError, hasTranscript]);
  const refreshReadiness = useCallback(async () => {
    const generation = ++readinessGeneration.current;
    try {
      const [next, report] = await Promise.all([getSummaryReadiness(), getProcessingStatus()]);
      if (generation === readinessGeneration.current) setProcessing(report);
      if (generation === readinessGeneration.current) { setReadiness(next); setReadinessError(null); }
      return next;
    } catch (cause) {
      if (generation === readinessGeneration.current) { setProcessing(null); setReadiness(null); setReadinessError(String(cause)); }
      throw cause;
    }
  }, []);
  useEffect(() => {
    if (!visible) return;
    void refreshReadiness().catch(() => undefined);
    const timer = setInterval(() => { if (!document.hidden) void refreshReadiness().catch(() => undefined); }, 2000);
    return () => { readinessGeneration.current += 1; clearInterval(timer); };
  }, [visible, refreshReadiness]);
  // Every save writes the latest editor value against what storage was last seen to hold, and
  // judges the reply; a lost reply is read back before anything settles (plan 1 T2, `summarySave.ts`).
  const saver = useMemo(() => new SummarySaver<SummaryState>({
    update: (revision, content) => updateNoteSummary(noteId, revision, content),
    read: () => getNoteSummary(noteId),
  }, () => summaryDraft.current), [noteId]);
  /** Show a stored state: a different text recreates the editor from it. */
  const show = useCallback((next: SummaryState) => {
    if (current.current?.content !== next.content) { saver.rebase(next); setEditorKey(key => key + 1); }
    else saver.confirm(next);
    current.current = next; summaryDraft.current = next.content ?? ""; setState(next);
  }, [saver]);
  const save = useCallback(async () => {
    if (current.current === null) return;
    try { await saver.save(); saveFailure.current = null; }
    catch (cause) { saveFailure.current = cause instanceof Error ? cause.message : String(cause); throw cause; }
    finally {
      const confirmed = saver.confirmed;
      if (confirmed !== null && confirmed !== current.current) { current.current = confirmed; setState(confirmed); }
    }
    dirty.current = !saver.settles(summaryDraft.current);
  }, [saver]);
  const autosave = useAutosave<{ content: string }>({ save, paused: readOnly, onFailureWithNewerEdit: () => saver.continuesAfterFailure() });
  useEffect(() => { onSaveStatus?.(autosave.status); }, [autosave.status, onSaveStatus]);
  const { flush: flushChanges, discard: discardChanges } = autosave;
  const flush = useCallback(async () => { await flushChanges(); if (saveFailure.current) throw new Error(saveFailure.current); }, [flushChanges]);
  const reload = useRef<(() => Promise<void>) | null>(null);
  const discardDraft = useCallback(() => {
    ++editVersion.current;
    discardChanges(); saver.discard(); dirty.current = false; saveFailure.current = null;
    // The editor goes back to the stored text, and storage is read again in case it moved on.
    if (current.current !== null) { saver.rebase(current.current); summaryDraft.current = current.current.content ?? ""; setEditorKey(key => key + 1); }
    void reload.current?.();
  }, [discardChanges, saver]);
  useImperativeHandle(ref, () => ({ flush, draft: () => summaryDraft.current, discardDraft, unsaved: autosave.hasPending, settle: autosave.settle }), [flush, discardDraft, autosave.hasPending, autosave.settle]);
  useEffect(() => {
    let active = true;
    const load = async () => {
      // A refresh begun before an edit or a completed save, or older than what is confirmed,
      // must not bring back old text.
      const read = ++readSequence.current;
      const edits = editVersion.current, token = saver.refreshToken();
      try {
        const next = await getNoteSummary(noteId);
        if (!active || read !== readSequence.current || dirty.current || edits !== editVersion.current || !saver.accepts(token, next)) return;
        show(next);
      } catch (cause) { if (active && read === readSequence.current) setError(String(cause)); }
    };
    reload.current = load;
    const stop = listenUntilDisposed(onNoteSummaryChanged, id => {
      if (id === noteId) void load();
    }, cause => setError(String(cause)));
    return () => {
      active = false;
      operation.current += 1;
      running.current = false;
      reload.current = null;
      stop();
    };
  }, [noteId, saver, show]);
  useEffect(() => {
    // A changed source can invalidate links and section headings without
    // sending a summary event. Hidden tabs still need that one read.
    void reload.current?.();
    if (!visible) return () => { readSequence.current += 1; };
    const refresh = () => { if (!document.hidden) void reload.current?.(); };
    const timer = setInterval(refresh, 2000);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      readSequence.current += 1;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, [source, visible]);
  const run = async (action: (fresh: (reply?: SummaryState) => boolean) => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    const id = ++operation.current;
    ++readSequence.current;
    setPending(true); setError(null); setNotice(null);
    try {
      await flush();
      const edits = editVersion.current;
      const token = saver.refreshToken();
      const fresh = (reply?: SummaryState) => id === operation.current && edits === editVersion.current
        && !dirty.current && !autosave.hasPending() && !autosave.isSaving()
        && (!reply || saver.accepts(token, reply));
      if (fresh()) await action(fresh);
    } catch (cause) {
      if (id === operation.current) setError(String(cause));
    } finally {
      if (id === operation.current) { running.current = false; setPending(false); }
    }
  };
  const cancel = () => run(async fresh => {
    await cancelNoteSummary(noteId);
    if (!fresh()) return;
    const next = await getNoteSummary(noteId);
    if (fresh(next)) { ++readSequence.current; show(next); }
  });
  const generate = () => run(async fresh => {
    const ready = await refreshReadiness();
    if (!fresh()) return;
    if (ready.state === "needs-setup") { await onSetup(ready.target); return; }
    const latest = await getNoteSummary(noteId);
    if (!fresh(latest)) return;
    const replace = latest.edited || latest.legacy;
    if (replace && !(await askConfirm("Replace your edited summary? The current version will stay until the new summary succeeds.", { confirm: "Replace summary" }))) return;
    if (!fresh(latest)) return;
    const retry = latest.status === "failed" || latest.status === "interrupted";
    const next = await generateNoteSummary(noteId, latest.revision, replace, retry);
    if (fresh(next)) { ++readSequence.current; show(next); }
  });
  const followSource = (row: number) => {
    if (!state) return;
    void run(async fresh => {
      const latest = await getNoteSummary(noteId);
      if (!fresh()) return;
      if (canFollowSource(state, latest, row)) { onSource(row); return; }
      void reload.current?.();
      setNotice("The transcript or summary changed. Check the latest version before following this source.");
    });
  };
  const busy = state?.status === "queued" || state?.status === "processing";
  const needsSetup = !busy && readiness?.state === "needs-setup";
  return <section className="summary-pane" hidden={!visible} aria-label="AI summary" onClickCapture={event => {
    const link = (event.target as HTMLElement).closest<HTMLAnchorElement>('a[href^="#summary-source-"]');
    if (!link) return;
    event.preventDefault(); event.stopPropagation();
    if (state?.outdated) return;
    const source = state?.references.find(item => `#summary-source-${item.id}` === link.getAttribute("href"));
    if (source) followSource(source.rowIndex);
  }}>
    {!busy && <ProcessingDisclosure value={processingFor("summary", processing)} />}
    <div className="summary-toolbar controls">
      <button ref={actionRef} type="button" className="primary" data-summary-action disabled={readOnly || pending || busy || !state || hasTranscript !== true || (readiness === null && readinessError === null)} onClick={() => {
        if (readinessError) void refreshReadiness().catch(() => undefined);
        else void generate();
      }}>{readinessError ? "Retry setup check" : needsSetup ? "Set up summaries" : state?.status === "failed" || state?.status === "interrupted" ? "Retry summary" : state?.content ? "Regenerate summary" : "Generate summary"}</button>
      {busy && <button type="button" disabled={readOnly || pending} onClick={() => { void cancel(); }}>Cancel</button>}
      {state?.content !== null && state && <>
        <button type="button" disabled={pending} onClick={() => { void run(async fresh => {
          const latest = await getNoteSummary(noteId);
          if (!fresh()) return;
          if (!latest.content || current.current?.revision !== latest.revision || current.current.content !== latest.content) {
            void reload.current?.();
            setNotice("The summary changed. Review it before copying.");
            return;
          }
          if (latest.outdated && !await askConfirm("The transcript changed. Copy this older summary anyway?", { confirm: "Copy older summary" })) return;
          if (!fresh()) return;
          await navigator.clipboard.writeText(latest.content);
          setNotice("Summary copied");
        }); }}>Copy</button>
        <button type="button" disabled={pending} onClick={() => { void run(async () => { const path = await exportNoteSummary(noteId, "md"); if (path) setNotice(`Exported to ${path}`); }); }}>Export Markdown</button>
        <button type="button" disabled={pending} onClick={() => { void run(async () => { const path = await exportNoteSummary(noteId, "txt"); if (path) setNotice(`Exported to ${path}`); }); }}>Export text</button>
      </>}
    </div>
    <p role="status" className="muted">{!state ? "Loading summary…" : summaryProgressText(state) ?? "Summaries use your saved transcript."}</p>
    {!busy && state?.content && <p className="muted">{state.edited ? "Edited summary · source links are navigation aids" : state.legacy ? "Imported summary · source references unavailable" : `AI summary · ${state.language ?? "language unknown"}${state.model ? ` · by ${summaryModelName(state.model)}` : ""}`}</p>}
    {hasTranscript === null ? <p className="muted">Loading saved transcript…</p> : !hasTranscript ? <p className="muted">This note needs a saved transcript with speech before a summary can be generated.</p> : needsSetup && readiness?.state === "needs-setup" ? <p className="muted">{readiness.reason}</p> : null}
    {readinessError && <p className="error" role="alert">Couldn’t check summary setup: {readinessError}</p>}
    {/* The people are part of what a summary was made from, and since KNEG-362 they can change after it. */}
    {state?.outdated && <p className="warn">The transcript, the people or the speakers' names changed since this summary was made. Regenerate it to update it and its source links.</p>}
    {(error || state?.error) && <p className="error" role="alert">{error ?? state?.error}</p>}
    {notice && <p role="status">{notice}</p>}
    {autosave.status === "failed" && <p className="error" role="alert">Couldn’t save summary: {autosave.error} <button type="button" disabled={readOnly} onClick={() => { saver.requestRetry(); void autosave.retry().catch(() => undefined); }}>Retry save</button>{" "}
      <button type="button" onClick={() => { void navigator.clipboard.writeText(summaryDraft.current).then(() => setNotice("Draft copied")).catch(() => setNotice("Select the text in the editor and copy it manually.")); }}>Copy draft</button>
    </p>}
    {state?.content && !state.outdated && !state.legacy && state.references.length > 0 && <details className="recap-preview">
      <summary>Review decisions and next steps</summary>
      <RecapItems summary={state} onSource={followSource} />
      <p className="muted">Edit the summary below to correct details before copying or sharing.</p>
    </details>}
    {state?.content != null && <NoteEditor readOnly={readOnly} key={editorKey} noteId={noteId} summary initialContent={state.content} onReady={text => saver.ready(text)} onChange={content => {
      // Every change, an undo included, is the latest value. One that storage already holds,
      // with no write in flight and the last outcome known, cancels what is queued (X-5).
      onEdit();
      summaryDraft.current = content; editVersion.current += 1;
      if (!autosave.isSaving() && saver.settles(content)) { autosave.markSaved(); dirty.current = false; saveFailure.current = null; return; }
      dirty.current = true; autosave.schedule({ content });
    }} />}
  </section>;
});
