/**
 * Notes: the library in the list panel, and the open note beside it.
 *
 * The library is the panel `SplitView` draws on every page: New note and
 * Import, search, the folders with their notes indented under them, and the
 * notes in no folder. The title bar's list toggle shows and hides it, as it
 * does every other page's panel. While the library was a column on the right
 * of this page it had a toggle of its own, portalled into the title bar, and
 * a peek that opened it when the pointer reached the window's right edge;
 * both went with the column.
 *
 * Notes > Export (the `notes.export` surface) is reached two ways -- a
 * note's right-click menu in the library, and the open note's actions --
 * and both run `exportNote`, so there is one Export… and one "Written to".
 * That line and any failure sit at the top of the note rather than in the
 * panel, where a collapsed panel would hide them; "Written to" goes when
 * another note opens, so it never sits above a note it is not about.
 *
 * The panel's "Notes" is the page's `h1`, and `SplitView`'s `heading`
 * stands in for it while the panel is collapsed.
 *
 * Coming back to Notes from another page reopens the note that was open when
 * it was left (`lastOpenNoteId`); the first visit, and a visit after that note
 * has gone, opens the most recently edited one.
 *
 * Two states that look alike and are not: `hits === null` means nobody has
 * searched, and `hits === []` means somebody searched and nothing matched.
 * Collapsing them would show the full note list as though it were the result.
 *
 * People, under the folders and the notes in none, lists everyone named by
 * email on a note and how many notes each is on (KNEG-362). Pressing one
 * shows "Notes with" them in place of the tree, fetched from Rust, as search
 * hits replace it, with Show all notes to come back -- the hundred most
 * recently edited, as the library's own list is, and a line saying so when
 * they are on more. Like the search it is the panel's state, not a place:
 * opening a note from the list keeps it, and back and forward never return to
 * it. A search typed meanwhile shows its hits over it.
 *
 * Trash (KNEG-401), at the foot of the panel with how many notes it holds, is
 * the panel's third state. Delete moves a note there without asking -- "Moved
 * “X” to Trash." with Undo, above the note that opens in its place -- and
 * nothing leaves it on its own. Pressed, Trash lists its notes in place of the
 * tree, and the main area says what their recordings take, with Empty trash.
 * A note in Trash opens read-only (`TrashedNote`, never a workspace, so
 * nothing autosaves into it) with Restore and Delete forever, the two that
 * ask first being Delete forever and Empty trash. Every list here comes from
 * Rust, which leaves notes in Trash out of all of them; only `getNote` and
 * `getTrash` return one. So a note in Trash is reached only from Trash, or by
 * Back to where it was open, and either way it shows as in Trash.
 */

import { useLatest } from "../lib/useLatest";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent as ReactDragEvent,
} from "react";

import { createPortal, flushSync } from "react-dom";

import { askConfirm } from "../components/ConfirmDialog";
import { Icon } from "../components/Icon";
import { FolderSharing } from "../components/FolderSharing";
import { NoteWorkspace, type NoteWorkspaceHandle } from "../components/NoteWorkspace";
import { PanelAction, PanelItem, PanelSection } from "../components/Panel";
import { Row } from "../components/Row";
import { ListToggle, SplitView } from "../components/SplitView";
import { TrashedNote } from "../components/TrashedNote";
import {
  createFolder,
  createNote,
  deleteFolder,
  deleteNoteForever,
  emptyTrash,
  exportNoteToFile,
  EXPORT_FORMATS,
  getFolders,
  getNoteCounts,
  getNoteSummaries,
  getNote,
  getNoteSummaryMetadata,
  getPeoplePage,
  getTrash,
  restoreNote,
  searchNotes,
  setNoteFolder,
  trashNote,
  type ExportFormat,
  type Folder,
  type Note,
  type NoteListItem,
  type WorkspaceNote,
  type SearchHit,
} from "../lib/ipc";
import { parseStoredTime } from "../lib/dayGroups";
import { recentMeta } from "../lib/meetingView";
import { groupCount, groupNotesByFolder, groupsToComplete, mergeNoteLists } from "../lib/noteGroups";
import { noteCount, personLabel, readParticipants } from "../lib/people";
import { hitMeta } from "../lib/searchHit";
import { deleteForeverQuestion, emptyTrashQuestion, movedToTrash, trashedMeta, trashSpaceLine } from "../lib/trash";
import { carriesNote, draggedNoteId, folderChange, NOTE_DRAG_TYPE } from "../lib/noteDrag";
import { useNotesLibrary } from "../lib/useNotesLibrary";
import type { SummarySetupTarget } from "../lib/ipc";
import { acknowledgeInGroups, acknowledgeNote, noteHasPerson } from "../lib/noteList";
import { fromOpenList } from "../lib/openList";

function noteDate(value: string | null) {
  if (!value) return "Date unavailable";
  const date = parseStoredTime(value);
  return date === null ? value : new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(date);
}

/**
 * The note open when Notes was last left, for as long as the app is open. Held
 * here rather than in the component because the page unmounts whenever another
 * one opens, as the transcript column's choice is held in `NoteWorkspace.tsx`.
 * Never cleared: a note deleted since -- here or through the API -- is simply
 * not found on the way back, and the most recently edited one opens instead,
 * as it does for a note moved to Trash since.
 */
let lastOpenNoteId: number | null = null;

/** The most notes "Notes with" a person lists: as many as the library's own list, `notes_list`'s default. */
const PERSON_NOTES = 100;

/** Where focus goes once a Trash action has finished: see `focusAfter` in `Notes`. */
type FocusTarget = "undo" | "title" | "trash";

/**
 * The right-click menu's target: a note, or a folder heading. `fromButton` when the open note's
 * More opened it, so a second press of More closes it rather than reopening it (KNEG-377).
 */
type ContextMenu = { x: number; y: number; anchor: HTMLButtonElement; fromButton?: boolean } & ({ kind: "note"; note: NoteListItem | Note } | { kind: "folder"; folder: Folder } | { kind: "import" });

export function Notes({ initialNoteId = null, openRequest = null, onOpenNote, onImport, onSummarySetup }: { initialNoteId?: number | null; openRequest?: { id: number; transcriptRow: number | null; summaryFocus?: boolean; recognitionFocus?: boolean } | null; onOpenNote?: (id: number, transcriptRow?: number) => void; onImport: () => void; onSummarySetup: (id: number, target: SummarySetupTarget) => void }) {
  const [context, setContext] = useState<ContextMenu | null>(null);
  const [shareFolder, setShareFolder] = useState<Folder | null>(null);
  const [shareImportRequest, setShareImportRequest] = useState(0);
  const shareTrigger = useRef<HTMLElement | null>(null);
  const contextRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!context || !contextRef.current) return;
    const menu = contextRef.current;
    const bounds = menu.getBoundingClientRect();
    menu.style.left = `${Math.max(8, Math.min(context.x, window.innerWidth - bounds.width - 8))}px`;
    menu.style.top = `${Math.max(8, Math.min(context.y, window.innerHeight - bounds.height - 8))}px`;
    menu.querySelector<HTMLButtonElement>("button")?.focus();
    // A press on the More button that opened it is left to that button's click, which closes it:
    // closing here, on pointerdown, would have the click open it again.
    const outside = (event: PointerEvent) => {
      const target = event.target as Node;
      if (menu.contains(target) || (context.fromButton && context.anchor.contains(target))) return;
      setContext(null);
    };
    // Escape in an open Export format or Move to folder list closes only that list.
    const escape = (event: KeyboardEvent) => { if (event.key === "Escape" && !fromOpenList(event.target)) { event.preventDefault(); setContext(null); context.anchor.focus(); } };
    const close = () => setContext(null);
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => { document.removeEventListener("pointerdown", outside); document.removeEventListener("keydown", escape); window.removeEventListener("resize", close); window.removeEventListener("blur", close); };
  }, [context]);
  const [libraryTool, setLibraryTool] = useState<"new-folder" | null>(null);
  const [folderName, setFolderName] = useState("");
  const searchGeneration = useRef(0);
  const toolRef = useRef<HTMLDivElement>(null);
  const newFolderButton = useRef<HTMLButtonElement>(null);
  useEffect(() => { toolRef.current?.querySelector<HTMLInputElement | HTMLSelectElement>("input, select")?.focus(); }, [libraryTool]);
  // A press anywhere but the open panel closes it, as the context menu closes. The New folder
  // button that opens it is left to its own click handler: this runs on pointerdown, before
  // click, and closing here first would make the button's toggle reopen what it was pressed to
  // close.
  useEffect(() => {
    if (!libraryTool) return;
    const outside = (event: PointerEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (toolRef.current?.contains(target) || target?.closest('[aria-controls="notes-library-tool-panel"]')) return;
      setLibraryTool(null);
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  }, [libraryTool]);

  // Which folders are closed in the library. Session state on purpose: a
  // setting would need a settings key and a screen, and a folder closed an
  // hour ago is not a preference worth that.
  const [collapsed, setCollapsed] = useState<Set<number>>(() => new Set());
  // Open the folder a note is being shown from, so a note reached by search,
  // by a link or by moving it is never selected inside a closed group.
  const reveal = useCallback((folderId: number | null) => {
    if (folderId === null) return;
    setCollapsed(prev => { if (!prev.has(folderId)) return prev; const next = new Set(prev); next.delete(folderId); return next; });
  }, []);

  const [peopleShown, setPeopleShown] = useState(50);
  const [peopleLoading, setPeopleLoading] = useState(false);
  const selectionGeneration = useRef(0);
  const load = useCallback(async () => {
    // The counts are read over every note: the list is only the newest hundred (KNEG-601). A
    // failed count is not a failed library; the folders then count what was loaded.
    const [notes, folders, people, trash, counts] = await Promise.all([getNoteSummaries(), getFolders(), getPeoplePage(), getTrash(), getNoteCounts().catch(() => null)]);
    return { notes, folders, people, trash, counts };
  }, []);

  const { data, error, guard, reload, fail, revision, beginUpdate, apply, isCurrent, clearError } = useNotesLibrary(load);

  // KNEG-601. An open folder, or the notes in none, holding more notes than the newest hundred
  // brought is read on its own, up to the list command's 500. Kept for one library revision:
  // a reload reads them again.
  // Each group's read stands alone: one that fails is shown with Retry and keeps nothing else back.
  type Completed = { revision: number; lists: Map<number | null, readonly NoteListItem[]>; failed: Set<number | null> };
  const [completed, setCompleted] = useState<Completed>(() => ({ revision: -1, lists: new Map(), failed: new Set() }));
  const current = useMemo<Completed>(() => completed.revision === revision
    ? completed
    : { revision, lists: new Map(), failed: new Set() }, [completed, revision]);
  // Reads in flight, by revision and group: a folder toggled meanwhile doesn't start them again or
  // throw their answers away. An answer for a revision that has passed is dropped.
  const pendingReads = useRef(new Set<string>());
  const liveRevision = useRef(revision);
  liveRevision.current = revision;
  useEffect(() => {
    if (!data) return;
    const short = groupsToComplete(groupNotesByFolder(data.notes, data.folders), data.counts, collapsed)
      .filter(key => !current.lists.has(key) && !current.failed.has(key) && !pendingReads.current.has(`${revision}:${key}`));
    for (const key of short) {
      const tag = `${revision}:${key}`;
      pendingReads.current.add(tag);
      void getNoteSummaries(key === null ? { unfiled: true, limit: 500 } : { folderId: key, limit: 500 })
        .then(list => ({ ok: true as const, list }), () => ({ ok: false as const }))
        .then(result => {
          pendingReads.current.delete(tag);
          if (!alive.current || liveRevision.current !== revision) return;
          setCompleted(prev => {
            const base = prev.revision === revision ? prev : { revision, lists: new Map(), failed: new Set() } as Completed;
            const lists = new Map(base.lists);
            const failed = new Set(base.failed);
            // A save made while this read was out is applied to its answer too.
            if (result.ok) {
              let list: readonly NoteListItem[] = result.list;
              for (const [savedId, saved] of acknowledged.current) list = acknowledgeInGroups(new Map([[key, list]]), saved, savedId, 500).get(key) ?? list;
              lists.set(key, list);
            } else failed.add(key);
            return { revision, lists, failed };
          });
        });
    }
  }, [data, revision, collapsed, current]);
  const retryGroup = (key: number | null) => setCompleted(prev => {
    const failed = new Set(prev.failed);
    failed.delete(key);
    return { ...prev, failed };
  });
  // The library as the page shows it: the newest notes, and what the groups read besides.
  const libraryNotes = useMemo(
    () => (data ? mergeNoteLists(data.notes, ...current.lists.values()) : []),
    [data, current],
  );
  useEffect(() => { setPeopleShown(50); }, [revision]);

  // The person the library is narrowed to (KNEG-362), by email, and their notes as Rust lists them:
  // found among every note rather than picked from the library's newest hundred, and, as the
  // library's own list is, at most a hundred, the most recently edited first -- each holds metadata only. Panel state, as the search is: a note opened from the list keeps it, and
  // navigation never comes back to it. Read again on every reload, so a person added to or removed
  // from a note shows here at once.
  const [personEmail, setPersonEmail] = useState<string | null>(null);
  const [personNotes, setPersonNotes] = useState<{ email: string; notes: NoteListItem[] } | null>(null);
  const personGeneration = useRef(0);
  const acknowledged = useRef(new Map<number, NoteListItem | null>());
  useEffect(() => {
    const generation = ++personGeneration.current;
    if (personEmail === null) { setPersonNotes(null); return; }
    void getNoteSummaries({ person: personEmail, limit: PERSON_NOTES })
      .then(found => {
        if (!alive.current || generation !== personGeneration.current) return;
        for (const [id, saved] of acknowledged.current) {
          found = acknowledgeNote(found, saved && noteHasPerson(saved, personEmail) ? saved : null, id, PERSON_NOTES);
        }
        setPersonNotes({ email: personEmail, notes: found });
      })
      .catch(cause => { if (alive.current && generation === personGeneration.current) fail(cause); });
  }, [personEmail, revision, fail]);

  // Trash (KNEG-401): panel state, as the person filter is, and never at the same time. A note
  // opened from it is a place, though: Back to it shows it read-only, Trash open or not.
  const [trashOpen, setTrashOpen] = useState(false);
  // "Moved “X” to Trash." with Undo, shown above the note open once the move was made, and gone as
  // soon as another opens. `reopen` when X was the open note, so Undo opens it again.
  const [moved, setMoved] = useState<{ id: number; title: string; reopen: boolean; shownWith: number | null } | null>(null);
  // Where focus goes once a Trash action has finished and the page has been read again. What had
  // focus -- a library row, a button of the note in Trash -- is gone by then, and focus would fall to
  // the page's body, behind the title bar and the library, with Undo out of a keyboard's reach. "undo":
  // the Undo beside "Moved to Trash"; "title": the open note's title, once its editor is ready and
  // the field enabled; "trash": Trash's page -- its "Choose a note" line, or, with nothing left to
  // choose, the line saying what Trash holds. A request per action, so the same target twice moves
  // focus twice. `from` is what had focus when the action was pressed: focus moves only while nothing
  // else has taken it since, so a person who put it somewhere while the action finished, or while the
  // title waited for its editor, keeps it there.
  const interaction = useRef(0);
  useEffect(() => {
    const advance = () => { interaction.current++; };
    document.addEventListener("pointerdown", advance, true); document.addEventListener("keydown", advance, true);
    return () => { document.removeEventListener("pointerdown", advance, true); document.removeEventListener("keydown", advance, true); };
  }, []);
  const [focusAfter, setFocusAfter] = useState<{ target: FocusTarget; from: Element | null; at: number } | null>(null);

  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [exportFormat, setExportFormat] = useState<ExportFormat>("txt");
  const [exportedTo, setExportedTo] = useState<string | null>(null);
  const [openNoteId, setOpenNoteId] = useState<number | null>(initialNoteId);
  const selectedNote = useLatest(openNoteId);
  const workspaceRef = useRef<NoteWorkspaceHandle>(null);
  const [requestedNote, setRequestedNote] = useState<WorkspaceNote | null>(null);
  /** Bumped by Reload note, so the workspace starts over from the stored version (KNEG-598). */
  const [reopened, setReopened] = useState(0);
  const initialSelectionDone = useRef(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  useEffect(() => {
    if (!data || initialSelectionDone.current) return;
    initialSelectionDone.current = true;
    if (initialNoteId !== null || openRequest) return;
    const token = ++selectionGeneration.current;
    const open = (note: WorkspaceNote) => { if (!alive.current || token !== selectionGeneration.current) return; setRequestedNote(note); reveal(note.folderId); setOpenNoteId(note.id); onOpenNote?.(note.id); };
    const fetch = (id: number) => { void getNote(id).then(note => { if (note && note.trashedAt === null) open(note); }).catch(fail); };
    const newest = () => { const first = data.notes.at(0); if (first) fetch(first.id); };
    const last = lastOpenNoteId;
    const listed = data.notes.find(note => note.id === last);
    if (listed) { fetch(listed.id); return; }
    if (last === null) { newest(); return; }
    // Not among the library's newest notes -- an older one opened from search -- so fetched, as an
    // open request is. Not opened once the page has gone: `onOpenNote` would navigate back to it.
    // Nor once it is in Trash (KNEG-401): coming back to Notes opens the newest note, as for one
    // deleted.
    void getNote(last).then(note => { if (!alive.current || token !== selectionGeneration.current) return; if (note && note.trashedAt === null) open(note); else newest(); }).catch(fail);
  }, [data, initialNoteId, openRequest, onOpenNote, reveal, fail]);
  useEffect(() => { if (openNoteId !== null) lastOpenNoteId = openNoteId; }, [openNoteId]);
  const mainRef = useRef<HTMLElement>(null);
  // Tried every 50 ms for up to 3 s: the title stays disabled until the editor beneath it is ready,
  // which the page is never told, and a note opened by navigation arrives a moment after the reload.
  // Given up as soon as focus is somewhere the action didn't leave it -- not on what was pressed, and
  // not fallen to the page's body when that went -- since then the person has put it there.
  useEffect(() => {
    if (focusAfter === null) return;
    const find = (): HTMLElement | null => {
      const main = mainRef.current;
      if (!main) return null;
      if (focusAfter.target === "undo") return main.querySelector<HTMLElement>(".notes-moved button");
      if (focusAfter.target === "title") return main.querySelector<HTMLElement>('.note-detail textarea[aria-label="Title"]:not(:disabled)');
      return main.querySelector<HTMLElement>(".trash-choose") ?? main.querySelector<HTMLElement>(".trash-space-line");
    };
    const untouched = () => {
      const active = document.activeElement;
      return active === null || active === document.body || active === focusAfter.from || !active.isConnected;
    };
    const cancel = () => { clearInterval(timer); };
    document.addEventListener("pointerdown", cancel);
    document.addEventListener("keydown", cancel);
    let tries = 0;
    const timer = setInterval(() => {
      if (!untouched()) { clearInterval(timer); return; }
      const element = find();
      if (element || ++tries > 60) {
        clearInterval(timer);
        element?.focus();
      }
    }, 50);
    return () => { clearInterval(timer); document.removeEventListener("pointerdown", cancel); document.removeEventListener("keydown", cancel); };
  }, [focusAfter]);
  const focusLater = (target: FocusTarget, from: Element | null) => setFocusAfter({ target, from, at: Date.now() });
  // A note opens at its top. The pane outlives the note inside it, so on its own it keeps the
  // previous note's offset, clamped against the new note's first layout before the editor has its
  // content: measured on 2026-09-26 at 122px in a 480px window. An open request used to call
  // scrollIntoView on the article instead, which parks it flush with the pane's edge, 21px past
  // the top padding. Layout timing, so the reset lands before the first paint. In a window wide
  // enough for the transcript column the note scrolls inside its own article instead, which is
  // keyed by note and so starts at the top by itself.
  useLayoutEffect(() => { if (mainRef.current) mainRef.current.scrollTop = 0; }, [openNoteId, openRequest]);
  // "Written to" is about the export just made, and it sits above the open note: once another
  // note opens it would read as that note's file. Layout timing, so it is gone before the new
  // note's first paint rather than one frame after.
  useLayoutEffect(() => { setExportedTo(null); }, [openNoteId]);
  // The selection token orders reads, while the draft revision also catches
  // typing in the same workspace during either the save or the read.
  const readWorkspace = useCallback(async (id: number, mode: "switch" | "reload", replace: (note: WorkspaceNote) => void) => {
    const token = ++selectionGeneration.current;
    const workspace = workspaceRef.current;
    const edit = workspace?.revision() ?? 0;
    // Reload discards the conflicted title and body only. The independently
    // edited summary must be saved before its editor can be unmounted.
    if (mode === "reload") await workspace?.flushSummary();
    else await workspace?.flush();
    if (!alive.current || token !== selectionGeneration.current) return;
    const note = await getNote(id);
    // Let NoteEditor publish any transaction queued in the same input turn.
    await Promise.resolve();
    if (!alive.current || token !== selectionGeneration.current) return;
    // A previous editor disappearing supersedes its request. When a first
    // editor mounts during library loading, only actual input blocks the swap.
    const current = workspaceRef.current;
    if (workspace && current !== workspace) return;
    if (!note) throw new Error("This note is no longer available.");
    // A hit in the current live note reveals a row without replacing its editors.
    const remount = mode === "reload" || id !== selectedNote.current || note.trashedAt !== null;
    if (remount && edit !== (current?.revision() ?? 0)) {
      throw new Error("Your draft is still open because you made more edits.");
    }
    // Commit the swap in this turn, before another input can be accepted.
    flushSync(() => { clearError(); replace(note); });
  }, [clearError, selectedNote]);
  useEffect(() => {
    if (!openRequest) return;
    let cancelled = false;
    void readWorkspace(openRequest.id, "switch", note => {
      if (cancelled) return;
      // A note in Trash -- Back to it -- shows read-only; a live one leaves Trash for the library.
      if (note.trashedAt === null) setTrashOpen(false);
      setRequestedNote(note); reveal(note.folderId); setQuery(""); setHits(null); setOpenNoteId(note.id);
    }).catch(e => { if (!cancelled) fail(e); });
    return () => { cancelled = true; };
  }, [openRequest, fail, reveal, readWorkspace]);

  const selectNote = (id: number, transcriptRow?: number) => readWorkspace(id, "switch", note => {
    if (note.trashedAt === null) setTrashOpen(false);
    setRequestedNote(note);
    setOpenNoteId(id);
    onOpenNote?.(id, transcriptRow);
  });
  useEffect(() => {
    const selected = selectedNote.current;
    if (selected === null) return;
    acknowledged.current.clear();
    const token = selectionGeneration.current;
    const update = beginUpdate();
    let cancelled = false;
    void getNote(selected).then(note => {
      // Refreshing the list after Move to Trash must not replace a retained
      // draft with the read-only Trash view. The editor offers recovery.
      if (note?.trashedAt !== null && workspaceRef.current?.unsaved()) return;
      if (!cancelled && alive.current && token === selectionGeneration.current && isCurrent(update)) setRequestedNote(note);
    }).catch(fail);
    return () => { cancelled = true; };
    // Selection already reads the document; only a structural reload needs another read.
  }, [revision, fail, beginUpdate, isCurrent, selectedNote]);

  const savedNote = useCallback(async (id: number, patch: { title?: string; content?: string }) => {
    clearError();
    const token = beginUpdate();
    try {
      const saved = await getNoteSummaryMetadata(id);
      if (!alive.current || !isCurrent(token)) return;
      apply(token, current => ({ ...current, notes: acknowledgeNote(current.notes, saved, id, 100) }));
      // A group's own read holds the note too, and must not bring back what was there before.
      setCompleted(prev => ({ ...prev, lists: acknowledgeInGroups(prev.lists, saved, id, 500) }));
      setRequestedNote(current => current?.id === id && saved ? { ...current, ...saved, ...patch } : current);
      acknowledged.current.set(id, saved);
      setPersonNotes(current => current ? {
        ...current,
        notes: acknowledgeNote(current.notes, saved && noteHasPerson(saved, current.email) ? saved : null, id, PERSON_NOTES),
      } : current);
      // Timestamp changes can change the newest name chosen for an email.
      if (saved && readParticipants(saved.participants).some(person => person.email !== null)) {
        const people = await getPeoplePage();
        if (isCurrent(token)) setPeopleShown(50);
        apply(token, current => ({ ...current, people }));
      }
      if (!isCurrent(token)) return;
      if (saved === null || saved.trashedAt !== null) { await reload(); if (saved !== null && saved.trashedAt !== null) { const full = await getNote(id); setRequestedNote(current => current?.id === id ? full : current); } }
    } catch (cause) { fail(new Error(`The note was saved, but its library entry could not be refreshed: ${String(cause)}`)); }
  }, [apply, beginUpdate, clearError, fail, isCurrent, reload]);

  // Trash pressed: the open note is saved first, as opening another is, since Trash's own page takes
  // the main area; pressed again, it is left as Show all notes leaves it.
  const toggleTrash = () => {
    if (trashOpen) { leaveTrash(); return; }
    void (async () => { await workspaceRef.current?.flush(); setPersonEmail(null); setTrashOpen(true); })().catch(fail);
  };
  // What opens once the open note has gone to or left Trash: nothing while Trash stays open, so its
  // page shows, and otherwise the newest note, as on a first visit. Returns the note opened.
  const openNewest = async (stayInTrash: boolean): Promise<number | null> => {
    const [newest] = stayInTrash ? [] : await getNoteSummaries({ limit: 1 });
    if (newest) { await selectNote(newest.id); return selectedNote.current; }
    if (workspaceRef.current?.unsaved()) return selectedNote.current;
    setOpenNoteId(null);
    return null;
  };
  // Leaving Trash -- Show all notes, Trash pressed again, a person pressed -- shows the library with a
  // note open: the one that was, while it is live, and the newest otherwise, so the page is never left
  // empty after Delete forever or Empty trash.
  const leaveTrash = () => {
    setTrashOpen(false);
    const open = data?.notes.find(note => note.id === openNoteId) ?? (requestedNote?.id === openNoteId ? requestedNote : null);
    if (open === null || open.trashedAt !== null) void openNewest(false).catch(fail);
  };
  // Runs a Trash action as `guard` runs any change -- the error in view, the page read again -- and
  // says whether it got to its end, so focus moves only after one that did.
  const finished = async (work: () => Promise<boolean>): Promise<boolean> => {
    let done = false;
    await guard(async () => { done = await work(); });
    return done;
  };
  // Delete (KNEG-401): to Trash, without a question -- Undo is beside the line that says so, and
  // focus goes to it. The open note is saved first, as a move is, and the newest note opens in its
  // place.
  const moveToTrash = (note: NoteListItem | Note) => {
    const from = document.activeElement;
    const interactionAtStart = interaction.current;
    void finished(async () => {
      const wasOpen = note.id === openNoteId;
      if (wasOpen) await workspaceRef.current?.flush();
      if (!(await trashNote(note.id))) return false;
      // Moving succeeded even if fresh input or a failed read prevented the
      // next selection. Keep the library and Undo in sync with that write.
      const shownWith = wasOpen ? await openNewest(false).catch(cause => {
        fail(cause);
        return selectedNote.current;
      }) : openNoteId;
      setMoved({ id: note.id, title: note.title, reopen: wasOpen, shownWith });
      return true;
    }).then(done => { if (done && interactionAtStart === interaction.current) focusLater("undo", from); });
  };
  const undoTrash = () => {
    if (moved === null) return;
    const from = document.activeElement;
    const interactionAtStart = interaction.current;
    const { id, reopen } = moved;
    setMoved(null);
    void finished(async () => {
      // If late edits kept this note open, the same editor must recover its
      // draft after the restore. A new selection would flush it as trashed.
      if ((await restoreNote(id)) && reopen && id !== selectedNote.current) await selectNote(id).catch(fail);
      return true;
    })
      .then(done => { if (done && interactionAtStart === interaction.current) focusLater("title", from); });
  };
  // Restore, from a note in Trash: it comes back to the library, open, in its folder -- or in none,
  // when its folder was deleted meanwhile -- with focus on its title.
  const restoreTrashed = (note: Note) => {
    const from = document.activeElement;
    const interactionAtStart = interaction.current;
    void finished(async () => {
      if (!(await restoreNote(note.id))) return false;
      setMoved(current => (current?.id === note.id ? null : current));
      setTrashOpen(false);
      const back = await getNote(note.id);
      if (back) { setRequestedNote(back); reveal(back.folderId); }
      return true;
    }).then(done => { if (done && interactionAtStart === interaction.current) focusLater("title", from); });
  };
  // Delete forever and Empty trash ask first, from what Trash holds now, so the question names the
  // recordings that would go. Inside Trash, focus goes to its page; reached by Back, to the note that
  // opens in its place.
  const deleteForever = (id: number) => {
    const inTrash = trashOpen;
    const from = document.activeElement;
    const interactionAtStart = interaction.current;
    void finished(async () => {
      const entry = (await getTrash()).notes.find(item => item.id === id);
      if (!entry || !(await askConfirm(deleteForeverQuestion(entry), { confirm: "Delete forever", destructive: true }))) return false;
      if (!(await deleteNoteForever(id))) return false;
      setMoved(current => (current?.id === id ? null : current));
      if (id === openNoteId) await openNewest(inTrash);
      return true;
    }).then(done => { if (done && interactionAtStart === interaction.current) focusLater(inTrash ? "trash" : "title", from); });
  };
  // Only the notes the question counted: one moved to Trash while it was open -- through the local
  // API, say -- isn't among them, and Rust leaves it in Trash.
  const emptyAll = () => {
    const from = document.activeElement;
    const interactionAtStart = interaction.current;
    void finished(async () => {
      const held = await getTrash();
      if (held.notes.length === 0 || !(await askConfirm(emptyTrashQuestion(held), { confirm: "Empty Trash", destructive: true }))) return false;
      try {
        await emptyTrash(held.notes.map(item => item.id));
      } catch (cause) {
        // Earlier per-note purges may have committed. Refresh even when the later one failed,
        // retaining the purge error if the refresh also fails.
        await reload().catch(() => undefined);
        if (interactionAtStart === interaction.current && openNoteId !== null) {
          const selected = await getNote(openNoteId).catch(() => undefined);
          if (selected === null) await openNewest(true).catch(fail);
        }
        throw cause;
      }
      const gone = (id: number | null) => held.notes.some(item => item.id === id);
      setMoved(current => (current !== null && gone(current.id) ? null : current));
      if (gone(openNoteId) && openNoteId !== null && await getNote(openNoteId) === null) await openNewest(true);
      return true;
    }).then(done => { if (done && interactionAtStart === interaction.current) focusLater("trash", from); });
  };
  const newNote = () => guard(async () => {
    await workspaceRef.current?.flush();
    const id = await createNote({ title: "Untitled note", content: "" });
    // Let guard refresh the library even if opening the new note failed.
    await selectNote(id).catch(cause => fail(new Error(`Created “Untitled note”. ${cause instanceof Error ? cause.message : String(cause)}`)));
  });
  // The one Export…, for the right-click menu and the open note's actions alike. Flushed first
  // when it is the open note, as selecting, moving and deleting are: the Export button sits
  // just above the editor, and a file written from the stored text would miss whatever was typed
  // in the last moment. Only then: the workspace holds the open note's edits and no other's, so
  // flushing for another note's export gains nothing, and a save of the open note that keeps
  // failing would block exporting a note it has nothing to do with.
  const exportNote = (id: number) => {
    void guard(async () => {
      if (id === openNoteId) await workspaceRef.current?.flush();
      const path = await exportNoteToFile(id, exportFormat);
      // `null` is a cancelled dialog, not a failure. Saying
      // "exported" for it would be a lie about a file that does
      // not exist.
      setExportedTo(path);
    });
  };
  // A note's menu, at the pointer for a right-click and under the button otherwise: the
  // keyboard's menu key, Shift+F10, and the open note's More.
  const openNoteMenu = (note: NoteListItem | Note, anchor: HTMLButtonElement, at?: { x: number; y: number }) => {
    const rect = anchor.getBoundingClientRect();
    setContext({ kind: "note", note, x: at?.x ?? rect.left, y: at?.y ?? rect.bottom, anchor });
  };
  // The open note's More: a toggle, as its `aria-expanded` says.
  const toggleMoreMenu = (note: Note, anchor: HTMLButtonElement) => {
    if (context?.fromButton && context.anchor === anchor) { setContext(null); return; }
    const rect = anchor.getBoundingClientRect();
    setContext({ kind: "note", note, x: rect.left, y: rect.bottom, anchor, fromButton: true });
  };

  // Filing by drag and drop, and by the right-click menu, through one move.
  // `drag` is the note in the air, whose folder decides whether the "No folder"
  // strip is offered; `dropTarget` is the group under the pointer: a folder id,
  // null for the strip, undefined for none.
  const [drag, setDrag] = useState<{ noteId: number; folderId: number | null } | null>(null);
  const [dropTarget, setDropTarget] = useState<number | null | undefined>(undefined);
  // Trash as somewhere to drop a note: the same move as Delete, with its Undo.
  const [trashDrop, setTrashDrop] = useState(false);
  const moveNote = useCallback((note: NoteListItem | Note, folderId: number | null) => {
    reveal(folderId);
    // Flushed first: the workspace may hold an unsaved edit of this very note,
    // and the reload after the move would show the stored text over the typed one.
    void guard(async () => { await workspaceRef.current?.flush(); await setNoteFolder(note.id, folderId); });
  }, [guard, reveal]);
  const dropHandlers = (target: number | null) => ({
    onDragOver: (event: ReactDragEvent<HTMLElement>) => {
      if (!carriesNote(event.dataTransfer.types)) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "move";
      setDropTarget(target);
    },
    onDragLeave: (event: ReactDragEvent<HTMLElement>) => {
      if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
      setDropTarget(current => (current === target ? undefined : current));
    },
    onDrop: (event: ReactDragEvent<HTMLElement>) => {
      const id = draggedNoteId(event.dataTransfer);
      if (id === null) return;
      event.preventDefault();
      setDropTarget(undefined);
      setDrag(null);
      const note = libraryNotes.find(item => item.id === id);
      if (note && folderChange(note.folderId, target)) moveNote(note, target);
    },
  });

  // The transcript row an open request asks for (KNEG-406), one object per
  // request: the workspace shows each once, so a hit chosen again -- a new
  // request -- shows its row again. Before the early return, as a hook.
  const revealRow = useMemo(
    () => (openRequest?.transcriptRow == null ? null : { noteId: openRequest.id, index: openRequest.transcriptRow }),
    [openRequest],
  );

  if (!data) {
    return (
      <SplitView label="Notes library" panel={<div className="notes-actions"><ListToggle place="panel" /></div>}>
        <section className="notes-main" aria-label="Note editor">
          <h1 className="sr-only">Notes</h1>
          <div className="notes-notices">{error ? <p className="error">{error}</p> : <p className="muted">Loading…</p>}</div>
        </section>
      </SplitView>
    );
  }

  const { folders, people: peopleRead, trash, counts } = data;
  const notes = libraryNotes;
  // The 500 a single read returns, when a group holds more (KNEG-601).
  const cutOff = (folderId: number | null, shown: number) => {
    const total = groupCount(counts, folderId, shown);
    return total > shown ? <p className="panel-note">{`Showing the ${shown} most recently edited of ${total} notes. Search finds the rest.`}</p> : null;
  };
  const people = peopleRead.slice(0, peopleShown);
  const morePeople = peopleRead.length > peopleShown;
  const openNote = requestedNote?.id === openNoteId ? requestedNote : null;
  // A note in Trash, reached from Trash or by Back, opens read-only.
  const trashedView = openNote !== null && openNote.trashedAt !== null
    ? <TrashedNote key={openNote.id} note={openNote} entry={trash.notes.find(item => item.id === openNote.id) ?? null}
        onRestore={() => restoreTrashed(openNote)} onDeleteForever={() => deleteForever(openNote.id)} />
    : null;
  const movedLine = moved !== null && moved.shownWith === openNoteId ? movedToTrash(moved.title) : null;
  const groups = groupNotesByFolder(notes, folders);
  // The person the library is narrowed to, by the name the People list gives them -- their email
  // once no note names them any more.
  const person = personEmail === null ? null : (people.find((item) => item.email === personEmail) ?? null);
  const personName = person !== null ? personLabel(person) : (personEmail ?? "");
  const personList = personEmail !== null && personNotes?.email === personEmail ? personNotes.notes : null;
  const now = new Date();
  const renderEntry = (note: NoteListItem) => {
    // The Meetings list's meta line, "26 aug · 31 min", so a meeting reads the same in both places.
    const meta = recentMeta(note.createdAt, note.audioDurationSeconds, now).toLowerCase();
    return (
      <PanelItem key={note.id} className="notes-entry" titleClassName="notes-entry-title"
        title={note.title} {...(meta === "" ? {} : { meta })} current={openNoteId === note.id}
        // The title, which a long one loses to the ellipsis, and the full creation time the meta line shortens.
        tooltip={`${note.title}\n${noteDate(note.createdAt)}`}
        onClick={() => { void selectNote(note.id).catch(fail); }}
        draggable data-dragging={drag?.noteId === note.id || undefined}
        onDragStart={event => { event.dataTransfer.setData(NOTE_DRAG_TYPE, String(note.id)); event.dataTransfer.effectAllowed = "move"; setDrag({ noteId: note.id, folderId: note.folderId }); }}
        onDragEnd={() => { setDrag(null); setDropTarget(undefined); setTrashDrop(false); }}
        onContextMenu={event => { event.preventDefault(); openNoteMenu(note, event.currentTarget, { x: event.clientX, y: event.clientY }); }}
        onKeyDown={event => { if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { event.preventDefault(); openNoteMenu(note, event.currentTarget); } }}
        aria-haspopup="dialog" />
    );
  };

  // Everyone named by email on a note, with how many notes they are on (KNEG-362). Pressing one
  // narrows the library to their notes; pressing it again, or Show all notes, brings the tree back.
  const showMorePeople = async () => {
    if (peopleLoading) return;
    setPeopleLoading(true);
    const token = beginUpdate();
    try {
      const next = await getPeoplePage(51, peopleShown);
      if (isCurrent(token)) { apply(token, current => ({ ...current, people: [...current.people.slice(0, peopleShown), ...next] })); setPeopleShown(count => count + 50); }
    } catch (cause) { if (isCurrent(token)) fail(cause); }
    finally { setPeopleLoading(false); }
  };
  const peopleSection = people.length === 0 ? (
    <div className="panel-section">
      <h2 className="panel-label">people</h2>
      <p className="panel-note">No people yet. Add someone to a note, under its title.</p>
    </div>
  ) : (
    <PanelSection label="people">
      <div className="notes-people">
      {people.map((item) => {
        const pressed = personEmail === item.email;
        return (
          <button key={item.email} type="button" className="notes-person" aria-pressed={pressed}
            // The address behind a name, and the whole of either when the row cuts it off.
            title={item.name === null ? item.email : `${item.name}\n${item.email}`}
            onClick={() => { if (trashOpen) leaveTrash(); setPersonEmail(pressed ? null : item.email); }}>
            <span className="notes-person-name">{personLabel(item)}</span>
            <span className="notes-folder-count"><span aria-hidden="true">{item.noteCount}</span><span className="sr-only">, {noteCount(item.noteCount)}</span></span>
          </button>
        );
      })}
      </div>
      {morePeople && <button type="button" className="panel-inline" disabled={peopleLoading} onClick={() => { void showMorePeople(); }}>{peopleLoading ? "Loading people…" : "Show more people"}</button>}
    </PanelSection>
  );
  // In place of the tree while a person is pressed, as search hits are: their notes, fetched from
  // Rust, and the way back.
  const personSection = (
    <>
      <PanelSection label={`notes with ${personName}`}>
        <PanelAction icon="back" label="Show all notes" onClick={() => setPersonEmail(null)} />
        {personList?.map(renderEntry)}
      </PanelSection>
      {personList === null ? <p className="panel-note" role="status">Loading…</p>
        : personList.length === 0 ? <p className="panel-note">{`No notes with ${personName}.`}</p>
        // The count beside their name is every note they are on; the list stops at a hundred. Only
        // at the cap: just after a reload the count can be a step ahead of a list being read again.
        : personList.length >= PERSON_NOTES && person !== null && person.noteCount > personList.length ? <p className="panel-note">{`Showing the ${personList.length} most recently edited of ${person.noteCount} notes.`}</p>
        : null}
    </>
  );
  // At the foot of the panel, under People: Trash and how many notes it holds (KNEG-401). Pressed,
  // its notes replace the tree, as a person's do, most recently deleted first.
  const trashEntry = (
    <PanelSection label={null}>
      <button type="button" className="notes-trash" aria-pressed={trashOpen} data-drop-target={trashDrop || undefined}
        title="Deleted notes, kept until you empty Trash" onClick={toggleTrash}
        onDragOver={event => {
          if (!carriesNote(event.dataTransfer.types)) return;
          event.preventDefault();
          event.dataTransfer.dropEffect = "move";
          setTrashDrop(true);
        }}
        onDragLeave={event => {
          if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
          setTrashDrop(false);
        }}
        onDrop={event => {
          const id = draggedNoteId(event.dataTransfer);
          if (id === null) return;
          event.preventDefault();
          setTrashDrop(false);
          setDropTarget(undefined);
          setDrag(null);
          const note = notes.find(item => item.id === id);
          if (note) moveToTrash(note);
        }}>
        <Icon name="trash" size={16} />
        <span className="notes-trash-label">Trash</span>
        <span className="notes-folder-count"><span aria-hidden="true">{trash.notes.length}</span><span className="sr-only">, {noteCount(trash.notes.length)}</span></span>
      </button>
    </PanelSection>
  );
  const trashSection = (
    <>
      <PanelSection label="trash">
        <PanelAction icon="back" label="Show all notes" onClick={leaveTrash} />
        {trash.notes.map((item) => (
          <PanelItem key={item.id} className="notes-trashed" titleClassName="notes-entry-title" title={item.title}
            meta={trashedMeta(item, now)} current={openNoteId === item.id} tooltip={item.title}
            onClick={() => { void selectNote(item.id).catch(fail); }} />
        ))}
      </PanelSection>
      {trash.notes.length === 0 ? <p className="panel-note">Trash is empty.</p> : null}
    </>
  );

  const panel = (
    <>
      <div className="panel-surface" data-surface="notes.export">
        <div className="notes-actions">
          <PanelAction icon="plus" label="New note" onClick={() => { void newNote(); }} />
          {/* One Import, with what can be imported in its menu: two import pills beside New note wrapped the row. A second press closes it, as More does. */}
          <button type="button" className="panel-action" aria-haspopup="dialog" aria-expanded={context?.kind === "import"} onClick={event => {
            const anchor = event.currentTarget;
            if (context?.kind === "import") { setContext(null); return; }
            const rect = anchor.getBoundingClientRect();
            setContext({ kind: "import", x: rect.left, y: rect.bottom + 4, anchor, fromButton: true });
          }}>
            <span className="panel-action-label">Import</span>
          </button>
          <ListToggle place="panel" />
        </div>
        <label className="panel-search">
          <Icon name="search" size={16} />
          {/* Not "Search notes and meetings": that is the title bar's field, and two fields of one name cannot be told apart in a screen reader's list of fields. */}
          <input type="search" aria-label="Filter the library" placeholder="Filter the library" value={query} onChange={event => {
            const next = event.target.value;
            setQuery(next);
            const generation = ++searchGeneration.current;
            if (!next.trim()) { setHits(null); return; }
            void searchNotes(next, 20).then(value => { if (generation === searchGeneration.current) setHits(value); }).catch(fail);
          }} />
        </label>

        {hits === null ? null : hits.length === 0 ? (
          <p className="panel-note">{`Nothing matches "${query}"`}</p>
        ) : (
          <PanelSection label={`${hits.length} match${hits.length === 1 ? "" : "es"}`}>
            {hits.map((hit) => (
              <PanelItem key={hit.id} className="notes-hit" title={hit.title} meta={hitMeta(hit)} tooltip={hit.title}
                current={openNoteId === hit.id} onClick={() => { void selectNote(hit.id, hit.transcriptRow?.index).catch(fail); }} />
            ))}
          </PanelSection>
        )}

        {hits !== null ? null : personEmail !== null ? (
          <>
            {personSection}
            {peopleSection}
            {trashEntry}
          </>
        ) : trashOpen ? (
          <>
            {trashSection}
            {peopleSection}
            {trashEntry}
          </>
        ) : (
          <>
            <div className="panel-section">
              <div className="notes-folders-head">
                <h2 className="panel-label">folders</h2>
                <button ref={newFolderButton} type="button" className="panel-tool" aria-label="New folder" title="New folder" aria-expanded={libraryTool === "new-folder"} aria-controls="notes-library-tool-panel" onClick={() => setLibraryTool(value => value === "new-folder" ? null : "new-folder")}>
                  <Icon name="folderPlus" size={16} />
                </button>
                <button type="button" className="panel-tool" aria-label="Expand all folders" title="Expand all folders" disabled={folders.length === 0} onClick={() => setCollapsed(new Set())}>
                  <Icon name="expandAll" size={16} />
                </button>
                <button type="button" className="panel-tool" aria-label="Collapse all folders" title="Collapse all folders" disabled={folders.length === 0} onClick={() => setCollapsed(new Set(folders.map(folder => folder.id)))}>
                  <Icon name="collapseAll" size={16} />
                </button>
              </div>
              <div id="notes-library-tool-panel" ref={toolRef} onKeyDown={event => { if (event.key === "Escape") { setLibraryTool(null); newFolderButton.current?.focus(); } }}>
                {libraryTool === "new-folder" && <form className="notes-tool-panel" onSubmit={event => { event.preventDefault(); if (!folderName.trim()) return; void guard(async () => { await createFolder(folderName.trim()); setFolderName(""); setLibraryTool(null); }); }}>
                  <input aria-label="Folder name" placeholder="Folder name" value={folderName} onChange={event => setFolderName(event.target.value)} />
                  <button type="submit" className="pill" disabled={!folderName.trim()}>Create folder</button>
                </form>}
              </div>
              {notes.length === 0 && folders.length === 0 ? (
                <p className="panel-note">
                  No notes yet. Create a note, record a meeting, or import a recording.
                </p>
              ) : (
                <div className="panel-list">
                  {groups.folders.map(({ folder, notes: filed }) => {
                    const open = !collapsed.has(folder.id);
                    return (
                      <section key={folder.id} className="notes-folder" data-drop-target={dropTarget === folder.id || undefined} {...dropHandlers(folder.id)}>
                        <div className="notes-folder-actions"><button type="button" className="notes-folder-toggle" aria-expanded={open} aria-controls={`notes-folder-${folder.id}`} aria-haspopup="dialog"
                          onClick={() => setCollapsed(prev => { const next = new Set(prev); if (next.has(folder.id)) next.delete(folder.id); else next.add(folder.id); return next; })}
                          onContextMenu={event => { event.preventDefault(); setContext({ kind: "folder", folder, x: event.clientX, y: event.clientY, anchor: event.currentTarget }); }}
                          onKeyDown={event => { if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { event.preventDefault(); const rect = event.currentTarget.getBoundingClientRect(); setContext({ kind: "folder", folder, x: rect.left, y: rect.bottom, anchor: event.currentTarget }); } }}>
                          <span className="notes-folder-chevron"><Icon name={open ? "chevronDown" : "chevronRight"} size={24} /></span>
                          <Icon name="folder" size={16} />
                          <span className="notes-folder-name" title={folder.name}>{folder.name}</span>
                          <span className="notes-folder-count"><span className="sr-only">, </span>{groupCount(counts, folder.id, filed.length)}<span className="sr-only">{groupCount(counts, folder.id, filed.length) === 1 ? " note" : " notes"}</span></span>
                        </button>
                        <button type="button" className="notes-folder-more" aria-label={`Actions for folder ${folder.name}`} aria-haspopup="dialog" onClick={event => { const rect = event.currentTarget.getBoundingClientRect(); setContext({ kind: "folder", folder, x: rect.left, y: rect.bottom, anchor: event.currentTarget }); }}><Icon name="more" /></button></div>
                        <div id={`notes-folder-${folder.id}`} className="notes-folder-notes" hidden={!open}>
                          {filed.length ? filed.map(renderEntry) : groupCount(counts, folder.id, 0) > 0 && !current.lists.has(folder.id) ? (current.failed.has(folder.id) ? null : <p className="notes-folder-empty">Loading this folder's notes…</p>) : <p className="notes-folder-empty">No notes in this folder.</p>}
                          {current.failed.has(folder.id) ? <p className="notes-folder-empty">Couldn't read this folder's notes. <button type="button" onClick={() => retryGroup(folder.id)}>Retry</button></p> : null}
                          {filed.length ? cutOff(folder.id, filed.length) : null}
                        </div>
                      </section>
                    );
                  })}
                  {/* The strip sits just above the unfiled notes, below the folders: a note dragged out
                      of a folder starts above it, so its appearance moves nothing under the pointer. */}
                  {drag && drag.folderId !== null && folders.length > 0 && (
                    <div className="notes-drop-unfiled" data-drop-target={dropTarget === null || undefined} {...dropHandlers(null)}>No folder</div>
                  )}
                </div>
              )}
            </div>
            {(groups.unfiled.length > 0 || groupCount(counts, null, 0) > 0) && <PanelSection label="not in a folder">
              {groups.unfiled.map(renderEntry)}
              {current.failed.has(null)
                ? <p className="panel-note">Couldn't read the rest of the notes in no folder. <button type="button" onClick={() => retryGroup(null)}>Retry</button></p>
                : groupCount(counts, null, groups.unfiled.length) > groups.unfiled.length && !current.lists.has(null) ? <p className="panel-note">Loading the rest…</p> : cutOff(null, groups.unfiled.length)}
            </PanelSection>}
            {/* Under the whole tree, so the folders and the notes in none stay together (ruling, KNEG-362). */}
            {peopleSection}
            {trashEntry}
          </>
        )}
      </div>
    </>
  );

  return (
    <SplitView label="Notes library" panel={panel} toggleInMain={!trashOpen && trashedView === null && openNote !== null}>
      <section className="notes-main" aria-label="Note editor" ref={mainRef}>
        {/* Always drawn, empty when there is nothing to say, so what comes into it -- a failure, "Moved
            to Trash", "Written to" -- is announced: a live region added already filled often is not. */}
        <div className="notes-notices" role="status">
          {error ? <p className="error">{error}</p> : null}
          {movedLine !== null ? <p className="notes-moved">{movedLine} <button type="button" onClick={undoTrash}>Undo</button></p> : null}
          {exportedTo ? <Row label="Written to" value={exportedTo} /> : null}
        </div>
        {trashOpen ? (
          <>
            <h1 className="sr-only">Trash</h1>
            {/* Trash's page (KNEG-401): what its recordings take, and Empty trash. Nothing empties it on its own. */}
            <div className="trash-space">
              <p className="trash-space-line" tabIndex={-1}>{trashSpaceLine(trash)}</p>
              <p className="muted">Deleted notes stay in Trash, with their recordings, until you empty it.</p>
              <button type="button" disabled={trash.notes.length === 0} onClick={emptyAll}>Empty trash</button>
            </div>
            {trashedView ?? (trash.notes.length === 0 ? null : <p className="trash-choose muted" tabIndex={-1}>Choose a note in Trash to see it, restore it or delete it forever.</p>)}
          </>
        ) : trashedView !== null ? (
          <>
            <h1 className="sr-only">Trash</h1>
            {trashedView}
          </>
        ) : (openNote ? (
          <NoteWorkspace
            focusSummary={openRequest?.id === openNote.id && openRequest.summaryFocus === true}
            focusRecognition={openRequest?.id === openNote.id && openRequest.recognitionFocus === true}
            onSummarySetup={async target => { await workspaceRef.current?.flush(); onSummarySetup(openNote.id, target); }}
            key={`${openNote.id}:${reopened}`}
            ref={workspaceRef}
            note={openNote}
            revealRow={revealRow?.noteId === openNote.id ? revealRow : null}
            reload={reload}
            reopen={drop => guard(() => readWorkspace(openNote.id, "reload", fresh => {
              drop();
              setRequestedNote(fresh);
              setReopened(value => value + 1);
            }))}
            onSaved={savedNote}
            onExport={() => exportNote(openNote.id)}
            onMore={anchor => toggleMoreMenu(openNote, anchor)}
            moreOpen={context?.fromButton === true && context.kind === "note" && context.note.id === openNote.id}
          />
        ) : (
          <div className="notes-empty">
            <div className="notes-empty-art" aria-hidden="true"><span /><span /><span /></div>
            <div className="notes-empty-body">
              <h1 className="notes-empty-title title-ink">Your writing space</h1>
              <p className="notes-empty-sub">Choose a note or meeting from the list, or start a new note.</p>
              <div className="notes-empty-actions">
                <button type="button" className="primary" onClick={() => { void newNote(); }}>New note</button>
                <button type="button" className="notes-empty-import" onClick={onImport}>Import audio or video</button>
              </div>
            </div>
          </div>
        ))}
      </section>
      {context && createPortal(<div ref={contextRef} className="notes-context-menu" role="dialog" aria-label={context.kind === "note" ? `Actions for ${context.note.title}` : context.kind === "folder" ? `Actions for folder ${context.folder.name}` : "Import"} style={{ left: context.x, top: context.y }} onContextMenu={event => event.preventDefault()} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget) && !(context.fromButton && event.relatedTarget === context.anchor)) setContext(null); }}>
        {context.kind === "note" ? <>
                <button
                  type="button"
                  onClick={() => {
                    setContext(null);
                    exportNote(context.note.id);
                  }}
                >
                  Export…
                </button>
                {/* To Trash, without a question: Undo is beside the line that says so (KNEG-401). */}
                <button type="button" onClick={() => { setContext(null); moveToTrash(context.note); }}>
                  Move to Trash
                </button>
        <div className="row">
          <span className="row-label">Export format</span>
          <span className="row-value controls">
            <select aria-label="Export format"
              value={exportFormat}
              onChange={(e) => {
                setExportFormat(e.target.value as ExportFormat);
              }}
            >
              {EXPORT_FORMATS.map((f) => (
                <option key={f} value={f}>
                  {f}
                </option>
              ))}
            </select>
          </span>
        </div>

        <div className="row">
          <span className="row-label">Move to folder</span>
          <span className="row-value">
            <select aria-label="Move to folder" value={context.note.folderId ?? ""} onChange={event => {
              const note = context.note;
              const folderId = event.target.value === "" ? null : Number(event.target.value);
              setContext(null);
              moveNote(note, folderId);
            }}>
              <option value="">No folder</option>
              {folders.map(folder => <option key={folder.id} value={folder.id}>{folder.name}</option>)}
            </select>
          </span>
        </div>
        </> : context.kind === "import" ? <>
          <button type="button" onClick={() => { setContext(null); onImport(); }}>Audio or video</button>
          <button type="button" onClick={() => { shareTrigger.current = context.anchor; setContext(null); setShareImportRequest(value => value + 1); }}>Shared folder…</button>
        </> : <><button type="button" onClick={() => { shareTrigger.current = context.anchor; setShareFolder(context.folder); setContext(null); }}>Share folder…</button><button type="button" onClick={() => {
          const { folder } = context;
          setContext(null);
          // Deleting a folder never deletes a note: the database sets the
          // note's folder to null, so the confirmation says so.
          void guard(async () => {
            if (!(await askConfirm(`Delete folder “${folder.name}”? Its notes are kept and become unfiled.`, { confirm: "Delete folder", destructive: true }))) return;
            await deleteFolder(folder.id);
          });
        }}>Delete folder</button></>}
      </div>, document.body)}
      <FolderSharing folder={shareFolder} trigger={shareTrigger.current} importRequest={shareImportRequest} close={() => setShareFolder(null)} flush={async () => { await workspaceRef.current?.flush(); }} imported={async folderId => { await workspaceRef.current?.flush(); await reload(); reveal(folderId); setQuery(""); setHits(null); setPersonEmail(null); const notes = await getNoteSummaries({ folderId, limit: 1 }); if (notes[0]) await selectNote(notes[0].id); }} />
    </SplitView>
  );
}
