import { NoteSaver } from "../../lib/noteSave";
import { writeCode } from "../../lib/writeError";
import { getNote } from "../../lib/ipc";
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getNoteMetadataForPeople, restoreNote, updateNote, type WorkspaceNote } from "../../lib/ipc";
import { useAutosave, type AutosaveStatus } from "../../lib/useAutosave";
import { message } from "../../lib/useRefresh";
import { askConfirm } from "../ConfirmDialog";
import { type SummaryPaneHandle } from "../SummaryPane";
import { useUnsavedWork } from "../SettingsDrafts";
import type { CloseRequestedEvent } from "@tauri-apps/api/window";
import { listenUntilDisposed } from "../../lib/tauriEvents";
import { ReadScope } from "../../lib/readScope";

type Patch = { title: string; content: string };

export function useNoteDraft(note: WorkspaceNote, onSaved: (id: number, patch: Partial<Patch>) => Promise<void>) {
  const [error, setError] = useState<string | null>(null);
  const [blocked, setBlocked] = useState<"trashed" | "deleted" | "restored" | null>(null);
  const blockedRef = useRef(blocked);
  const [existence] = useState(() => new ReadScope());
  const [draftNotice, setDraftNotice] = useState<string | null>(null);
  useEffect(() => {
    let disposed = false; let inFlight = false;
    const read = async () => {
      if (disposed || inFlight || document.visibilityState === "hidden") return;
      inFlight = true;
      try {
        const valid = existence.next();
        const metadata = await getNoteMetadataForPeople(note.id);
        if (disposed || !valid()) return;
        if (!metadata || metadata.trashedAt !== null) {
          const next = metadata ? "trashed" : "deleted";
          blockedRef.current = next; setBlocked(next);
        } else if (blockedRef.current === "trashed") { blockedRef.current = "restored"; setBlocked("restored"); }
      } catch { /* A failed read is not proof of deletion; writes retain backend checks. */ }
      finally { inFlight = false; }
    };
    const timer = setInterval(() => { void read(); }, 2000);
    const focused = () => { void read(); };
    window.addEventListener("focus", focused); document.addEventListener("visibilitychange", focused);
    return () => { disposed = true; clearInterval(timer); window.removeEventListener("focus", focused); document.removeEventListener("visibilitychange", focused); };
  }, [note.id, existence]);
  const [saver] = useState(() => new NoteSaver(note, {
    read: () => getNote(note.id),
    write: request => updateNote(note.id, request),
  }));
  const draft = useRef({ title: note.title, content: note.content });
  const [title, setTitle] = useState(note.title);
  const [empty, setEmpty] = useState(false);
  const [ready, setReady] = useState(false);
  const [seed, setSeed] = useState({ content: note.content, generation: 0 });
  const summaryRef = useRef<SummaryPaneHandle>(null);
  // The summary pane saves on its own; the toolbar's line covers both (KNEG-398).
  const [summarySave, setSummarySave] = useState<AutosaveStatus>("idle");
  const [changedElsewhere, setChangedElsewhere] = useState(false);
  const [reloading, setReloading] = useState(false);
  const overwrite = useRef(false);
  const save = useCallback(async (patch: Partial<Patch>) => {
    if (blockedRef.current) throw new Error("This note is read-only. Restore it before saving.");
    const replace = overwrite.current;
    overwrite.current = false;
    try {
      const confirmed = await saver.save(patch, replace);
      setChangedElsewhere(false);
      if (Object.keys(confirmed).length) await onSaved(note.id, confirmed);
    } catch (cause) {
      const code = writeCode(cause);
      setChangedElsewhere(code === "conflict");
      if (code === "trashed" || code === "missing") {
        const next = code === "trashed" ? "trashed" : "deleted";
        existence.invalidate();
        blockedRef.current = next;
        setBlocked(next);
      }
      throw cause;
    }
  }, [note.id, onSaved, saver, existence]);
  const autosave = useAutosave<Patch>({ save, paused: blocked !== null, onFailureWithNewerEdit: () => saver.needsReadBack() });
  const copyDraft = () => {
    const text = `# ${draft.current.title}\n\n${draft.current.content}\n\n${summaryRef.current?.draft() ?? ""}`;
    void navigator.clipboard.writeText(text).then(() => setDraftNotice("Draft copied")).catch(cause => setError(message(cause)));
  };
  const { schedule, hasPending, flush: flushChanges } = autosave;
  const normalizeTitle = useCallback(() => {
    if (blockedRef.current) return;
    const normalized = draft.current.title.trim() || "Untitled note";
    if (normalized !== draft.current.title) {
      draft.current.title = normalized; setTitle(normalized);
      // The pending patch already carries the trimmed title; blur (including showModal) must not retry a failed draft (KNEG-587).
      if (!hasPending()) schedule({ title: normalized, content: draft.current.content });
    }
  }, [hasPending, schedule]);
  const flush = useCallback(async () => {
    normalizeTitle(); await flushChanges(); await summaryRef.current?.flush();
  }, [normalizeTitle, flushChanges]);
  useUnsavedWork({
    label: `Note “${title.trim() ? title : "Untitled note"}”`,
    dirty: () => autosave.hasPending() || summaryRef.current?.unsaved() === true,
    settle: async () => { await autosave.settle(); await summaryRef.current?.settle(); },
    save: flush,
    discard: () => { autosave.discard(); summaryRef.current?.discardDraft(); },
  }, autosave.status, summarySave);
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let active = true;
    let closing = false;
    let pending = false;
    const stop = listenUntilDisposed<CloseRequestedEvent>(
      handler => getCurrentWindow().onCloseRequested(handler),
      async event => {
        if (closing) return;
        event.preventDefault();
        if (pending) return;
        pending = true;
        try {
          await flush();
          if (!active) return;
          closing = true;
          await getCurrentWindow().close();
        } catch (cause) {
          closing = false;
          if (active) setError(message(cause));
        } finally { pending = false; }
      },
      cause => setError(message(cause)),
    );
    return () => { active = false; stop(); };
  }, [flush]);

  const restore = async () => {
    try {
      if (!await restoreNote(note.id)) throw new Error("The note could not be restored.");
      existence.invalidate();
      blockedRef.current = "restored";
      setBlocked("restored");
    } catch (cause) { setError(message(cause)); }
  };
  const retaining = useRef(false);
  useEffect(() => {
    if (blocked === null && retaining.current) {
      retaining.current = false;
      void flush().catch(cause => setError(message(cause)));
    }
  }, [blocked, flush]);
  const retain = () => {
    if (blockedRef.current !== "restored") return;
    existence.invalidate();
    blockedRef.current = null;
    setBlocked(null);
    autosave.schedule({ ...draft.current });
    retaining.current = true;
  };
  const discard = async () => {
    if (!await askConfirm("Discard the unsaved draft? Copy it first if you want to keep it.", { confirm: "Discard draft", destructive: true })) return;
    autosave.discard();
    summaryRef.current?.discardDraft();
    setDraftNotice("Unsaved draft discarded. You can open another note.");
  };
  return { title, setTitle, draft, saver, seed, setSeed, ready, setReady, empty, setEmpty, blocked,
    draftNotice, copyDraft, restore, retain, discard, error, setError, autosave, flush, normalizeTitle,
    changedElsewhere, setChangedElsewhere, reloading, setReloading, overwrite, summaryRef, summarySave, setSummarySave };
}
