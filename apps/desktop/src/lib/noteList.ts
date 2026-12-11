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
 * A save's acknowledgement applied to the Notes library's per-group reads (KNEG-601): each list
 * that holds the note gets the saved metadata, so a cached read can't bring back what was there
 * before the save once the note has left the newest hundred. Lists without it are kept as they are.
 */
export function acknowledgeInGroups<K>(lists: ReadonlyMap<K, readonly NoteListItem[]>, saved: NoteListItem | null, id: number, limit: number): Map<K, NoteListItem[]> {
  return new Map([...lists].map(([key, list]) => [key, list.some(note => note.id === id) ? acknowledgeNote(list, saved, id, limit) : [...list]]));
}
