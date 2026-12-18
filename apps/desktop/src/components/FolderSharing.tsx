import { useCallback, useEffect, useRef, useState } from "react";
import {
  folderSharePreview, folderShareExport, folderSharePickImport, folderShareStatus,
  folderShareImport, folderShareCancel, folderShareDismiss, folderShareShowExport,
  type Folder, type ShareOptions, type SharePreview, type ShareStatus,
} from "../lib/ipc";
import { ShareScope } from "./ShareScope";
import { contentChoices, presets, sharingActive, sharingBytes, sharingSelection, sharingStage } from "../lib/folderSharing";
import "./FolderSharing.css";

type Props = { folder: Folder | null; trigger: HTMLElement | null; importRequest: number; close: () => void; flush: () => Promise<void>; imported: (folderId: number) => Promise<void> };

export function FolderSharing({ folder, trigger, importRequest, close, flush, imported }: Props) {
  const [loaded, setPreview] = useState<(SharePreview & { folderId: number }) | null>(null);
  const preview = loaded?.folderId === folder?.id ? loaded : null;
  const folderId = useRef(folder?.id);
  folderId.current = folder?.id;
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [options, setOptions] = useState<ShareOptions>(presets["Summary only"]);
  const [status, setStatus] = useState<ShareStatus | null>(null);
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [minimized, setMinimized] = useState(false);
  const finished = useRef<string | null>(null);
  const importStarted = useRef(0);
  const dialog = useRef<HTMLDialogElement>(null);
  const opener = useRef<HTMLElement | null>(null);
  const callbacks = useRef({ imported, close, flush });
  callbacks.current = { imported, close, flush };
  const fail = useCallback((cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause)), []);
  const run = useCallback(async (action: () => Promise<unknown>) => {
    setError(null); setPending(true);
    try { await action(); } catch (cause) { fail(cause); } finally { setPending(false); }
  }, [fail]);
  useEffect(() => {
    setOptions(presets["Summary only"]);
    setSelected(new Set());
    if (!folder) { setPreview(null); return; }
    let live = true;
    setError(null); setPreview(null); setMinimized(false);
    void folderSharePreview(folder.id).then(value => {
      if (!live) return;
      setPreview({ ...value, folderId: folder.id });
      setSelected(new Set(value.notes.map(note => note.id)));
    }).catch(cause => { if (live) fail(cause); });
    return () => { live = false; };
  }, [folder, fail]);
  useEffect(() => {
    if (!importRequest || importStarted.current === importRequest) return;
    importStarted.current = importRequest;
    setMinimized(false);
    void run(async () => { await folderSharePickImport(); setStatus(await folderShareStatus()); });
  }, [importRequest, run]);
  const poll = useCallback(async () => {
    try {
      const value = await folderShareStatus();
      setStatus(value);
      if (value?.stage === "succeeded" && value.folderId !== null && finished.current !== value.operationId) {
        finished.current = value.operationId;
        await callbacks.current.imported(value.folderId);
      }
    } catch (cause) { fail(cause); }
  }, [fail]);
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const tick = async () => { if (!live) return; await poll(); if (live) timer = setTimeout(() => { void tick(); }, 500); };
    void tick();
    return () => { live = false; clearTimeout(timer); };
  }, [poll]);
  useEffect(() => { if (status?.stage === "awaiting-confirmation") setName(status.preview?.folderName ?? "Shared folder"); }, [status?.operationId, status?.stage, status?.preview?.folderName]);
  const visible = (folder !== null || status !== null || pending || error !== null) && !(minimized && status && sharingActive(status.stage) && status.stage !== "awaiting-confirmation");
  useEffect(() => {
    const node = dialog.current;
    if (!node) return;
    if (visible && !node.open) {
      opener.current = trigger ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
      node.showModal();
    } else if (!visible && node.open) { node.close(); }
  }, [visible, trigger]);
  const dismiss = async () => {
    if (status && sharingActive(status.stage)) { await folderShareCancel(status.operationId); await poll(); return; }
    if (status) await folderShareDismiss(status.operationId);
    setStatus(null); setPreview(null); setError(null); callbacks.current.close();
  };
  const exportReady = folder !== null && preview !== null && !status;
  const importReady = status?.stage === "awaiting-confirmation";
  const done = status !== null && !sharingActive(status.stage);
  const selection = sharingSelection(preview?.notes ?? [], options, selected);
  const saveSnapshot = async () => {
    if (!folder || !preview || selection.missing || !selection.ids.length) return;
    await callbacks.current.flush();
    if (folderId.current !== folder.id) return;
    const fresh = await folderSharePreview(folder.id);
    if (folderId.current !== folder.id) return;
    if (fresh.folderName !== preview.folderName || JSON.stringify(fresh.notes) !== JSON.stringify(preview.notes)) {
      setPreview({ ...fresh, folderId: folder.id });
      setOptions(presets["Summary only"]);
      setSelected(new Set());
      throw new Error("The folder changed. Review the updated notes and choose what to include again.");
    }
    await folderShareExport(folder.id, selection.ids, selection.effective);
    setStatus(await folderShareStatus());
    callbacks.current.close();
  };
  return <dialog ref={dialog} className="folder-sharing" aria-labelledby="folder-sharing-title" onClose={() => {
    const from = opener.current;
    // Resizing can hide the list panel while the dialog is open. The hidden panel stays
    // focusable for the .4s it slides shut (`.list-panel[hidden]` in styles.css delays
    // `visibility: hidden`), so a button in it would take focus and then drop it to the
    // page. So ask whether the opener is hidden instead of trying it.
    if (from && !from.closest("[hidden]")) from.focus();
    if (document.activeElement !== from) document.querySelector<HTMLButtonElement>('button[aria-controls="list-panel"]')?.focus();
  }} onCancel={event => { event.preventDefault(); if (!pending && status?.stage !== "saving") void run(dismiss); }}>
    <h2 id="folder-sharing-title">{status?.direction === "import" ? "Import shared folder" : folder || status?.direction === "export" ? "Share folder" : "Folder sharing"}</h2>
    <div className="folder-sharing-body">
    {folder && !status && <>
      <p>Recipients get a snapshot. Later changes stay on your computer.</p>
      {!preview && !error && <p role="status">Reading folder…</p>}
      {preview && <ShareScope preview={preview} options={options} pending={pending} selection={selection}
        selected={selected} setSelected={setSelected} setOptions={setOptions} />}
    </>}
    {importReady && status.preview && <>
      <p>Imports a separate copy. Existing folders and notes won’t change.</p>
      <label className="folder-sharing-name">Folder name<input autoFocus value={name} maxLength={1024} onChange={event => setName(event.target.value)} /></label>
      <p>{status.preview.notes.length} notes · {sharingBytes(status.preview.totalBytes)}</p>
      <p>Recordings will use {sharingBytes(status.preview.notes.reduce((total, note) => total + note.recordingBytes, 0))} of disk space.</p>
      <p>Includes: {contentChoices.filter(([key]) => status.preview?.options[key]).map(([, label]) => label).join(", ") || "Titles, dates and participants only"}.</p>
      <div className="folder-sharing-notes">{status.preview.notes.map(note => <p key={note.id}>{note.title || "Untitled note"}</p>)}</div>
      <p>If that folder name exists, a number will be added.</p>
    </>}
    {status && !importReady && <div role="status" aria-live="polite"><p>{sharingStage(status.stage)}</p>{sharingActive(status.stage) && status.bytesProcessed > 0 && <p>{sharingBytes(status.bytesProcessed)} processed</p>}{status.stage === "succeeded" && status.direction === "import" && <p>{status.preview ? `${status.preview.notes.length} ${status.preview.notes.length === 1 ? "note" : "notes"} imported.` : "Folder imported."}</p>}{status.savedTo && <p className="folder-sharing-path">Saved to {status.savedTo}</p>}</div>}
    {(error || status?.error) && <p role="alert">{error ?? status?.error}</p>}
    </div>
    <div className="folder-sharing-actions">
      {exportReady && <button type="button" className="primary" disabled={pending || !selection.ids.length || selection.missing} onClick={() => void run(saveSnapshot)}>Save sharing file…</button>}
      {importReady && <button type="button" className="primary" disabled={pending || !name.trim()} onClick={() => { void run(async () => { await folderShareImport(status.operationId, name); await poll(); }); }}>Import folder</button>}
      {status?.savedTo && <button type="button" onClick={() => { void run(() => folderShareShowExport(status.operationId)); }}>Show in folder</button>}
      {status && sharingActive(status.stage) && !importReady && <button type="button" disabled={pending} onClick={() => setMinimized(true)}>Keep working</button>}
      <button type="button" disabled={pending || status?.stage === "saving" || status?.stage === "cancelling"} onClick={() => { void run(dismiss); }}>{done || (!status && !exportReady) ? "Close" : "Cancel"}</button>
    </div>
  </dialog>;
}
