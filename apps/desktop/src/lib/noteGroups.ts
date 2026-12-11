/**
 * The notes library's grouping: one group per folder, and the unfiled notes.
 * The view decides the order on screen (folders first, since 2026-09-26).
 *
 * Pure so the order can be tested without a screen. Both inputs keep the
 * order they arrive in — notes as the list command returns them (most
 * recently updated first), folders as the folder command returns them — and
 * a folder with nothing in it is still a group, or a folder someone has just
 * created would be invisible. A note whose folder no longer exists is
 * unfiled rather than lost; the database sets the reference to null when a
 * folder is deleted, so this is the same answer one reload later.
 */
import type { Folder, NoteCounts, NoteListItem } from "../generated/ipc-types.js";

export type FolderGroup<T = NoteListItem> = { folder: Folder; notes: T[] };
export type NoteGroups<T = NoteListItem> = { unfiled: T[]; folders: FolderGroup<T>[] };

export function groupNotesByFolder<T extends Pick<NoteListItem, "id" | "folderId">>(notes: readonly T[], folders: readonly Folder[]): NoteGroups<T> {
  const byFolder = new Map<number, T[]>(folders.map((folder) => [folder.id, []]));
  const unfiled: T[] = [];
  for (const note of notes) {
    const group = note.folderId === null ? undefined : byFolder.get(note.folderId);
    if (group) group.push(note);
    else unfiled.push(note);
  }
  return {
    unfiled,
    folders: folders.map((folder) => ({ folder, notes: byFolder.get(folder.id) ?? [] })),
  };
}

/**
 * Notes from more than one read of the library, as one list: each note once, most recently
 * updated first, as the list command orders them (KNEG-601). The first list wins for a note
 * read twice.
 */
export function mergeNoteLists<T extends Pick<NoteListItem, "id" | "updatedAt">>(...lists: readonly (readonly T[])[]): T[] {
  const byId = new Map<number, T>();
  for (const list of lists) for (const note of list) if (!byId.has(note.id)) byId.set(note.id, note);
  return [...byId.values()].sort((left, right) => (right.updatedAt ?? "").localeCompare(left.updatedAt ?? "") || right.id - left.id);
}

/** The library's own count of a folder's notes, or of the notes in none (`null`). */
export function groupCount(counts: NoteCounts | null, folderId: number | null, loaded: number): number {
  if (counts === null) return loaded;
  if (folderId === null) return counts.unfiled;
  return counts.folders.find((entry) => entry.folderId === folderId)?.count ?? 0;
}

/**
 * The groups showing fewer notes than they hold, which need a read of their own (KNEG-601).
 *
 * The library loads the most recently edited notes, so a folder whose notes are all older looked
 * empty. Only open folders are read; a closed one shows its count until it is opened.
 */
export function groupsToComplete<T>(groups: NoteGroups<T>, counts: NoteCounts | null, collapsed: ReadonlySet<number>): (number | null)[] {
  if (counts === null) return [];
  const short: (number | null)[] = groups.folders
    .filter(({ folder, notes }) => !collapsed.has(folder.id) && groupCount(counts, folder.id, notes.length) > notes.length)
    .map(({ folder }) => folder.id);
  if (counts.unfiled > groups.unfiled.length) short.push(null);
  return short;
}
