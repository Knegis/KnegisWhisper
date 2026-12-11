import type { NoteListItem } from "./ipc.js";
import { readParticipants, trimSpace } from "./people.js";

export function noteHasPerson(note: NoteListItem, email: string): boolean {
  return readParticipants(note.participants).some(person => person.email !== null && trimSpace(person.email).replace(/[A-Z]/g, letter => letter.toLowerCase()) === email);
}

/** Replace committed metadata and keep the backend's newest-first cap. */
export function acknowledgeNote(notes: readonly NoteListItem[], saved: NoteListItem | null, id: number, limit: number): NoteListItem[] {
  const result = notes.filter(note => note.id !== id);
  if (saved && saved.trashedAt === null) result.push(saved);
  return result.sort((left, right) => (right.updatedAt ?? "").localeCompare(left.updatedAt ?? "") || right.id - left.id).slice(0, limit);
}

/**
 * A save's acknowledgement applied to the Notes library's per-group reads (KNEG-601), keyed by
 * folder id and `null` for the notes in none. The read of the note's own group gets the saved
 * metadata, added if it wasn't there; any other read that held it drops it. So a cached read can't
 * bring back what was there before the save, or lose a note that has left the newest hundred.
 */
export function acknowledgeInGroups(lists: ReadonlyMap<number | null, readonly NoteListItem[]>, saved: NoteListItem | null, id: number, limit: number): Map<number | null, readonly NoteListItem[]> {
  const home = saved?.folderId ?? null;
  return new Map([...lists].map(([key, list]) => {
    if (saved !== null && key === home) return [key, acknowledgeNote(list, saved, id, limit)];
    // A list the save doesn't touch is kept as it is, not copied.
    return [key, list.some(note => note.id === id) ? acknowledgeNote(list, null, id, limit) : list];
  }));
}
