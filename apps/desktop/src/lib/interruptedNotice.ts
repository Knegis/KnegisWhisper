/**
 * What the window says, on any screen, about a meeting that was cut short.
 *
 * A meeting the application never saw end -- it crashed, or was closed, while
 * the meeting ran or was being saved -- may already have a note saved at Stop.
 * Its recording is still on this computer, offered under Recent on the Meetings page,
 * and until this existed that was the only place that said so: somebody who
 * opened Notes found no meeting and took it for deleted.
 *
 * Only `unfinished` recordings are raised here. A recording left with no note
 * on purpose -- a quiet room keeps its recording -- is offered on Meetings as
 * it always was, and would be a notice at every launch if it counted.
 *
 * Pure -- no React -- so it is tested (`tests/interruptedNotice.test.ts`).
 */
import type { RecoverableRecording } from "./ipc.js";

/** The sentence for the window's notice, or `null` when no meeting was cut short. */
export function interruptedNotice(recordings: readonly RecoverableRecording[]): string | null {
  const cut = recordings.filter((recording) => recording.unfinished);
  if (cut.length === 0) return null;
  const saved = cut.filter((recording) => recording.noteId !== null);
  const unsaved = cut.filter((recording) => recording.noteId === null);
  if (unsaved.length === 0) {
    return cut.length === 1
      ? "A meeting was cut short before its whole recording was transcribed. Its note holds what was saved when it stopped, and its recording is kept on this computer."
      : `${cut.length} meetings were cut short before their whole recordings were transcribed. Their notes hold what was saved when they stopped, and their recordings are kept on this computer.`;
  }
  if (saved.length > 0) {
    const notes = unsaved.some((recording) => recording.hasNotes);
    return `${cut.length} meetings were cut short before they finished saving: ${unsaved.length} with no note yet, ${saved.length} with a note that lacks the whole transcript. Their recordings${notes ? " and typed notes" : ""} are kept on this computer.`;
  }
  const notes = cut.some((recording) => recording.hasNotes);
  if (cut.length === 1) {
    return `A meeting was cut short before it was saved. Its recording${notes ? " and typed notes are" : " is"} kept on this computer.`;
  }
  return `${cut.length} meetings were cut short before they were saved. Their recordings${notes ? " and typed notes" : ""} are kept on this computer.`;
}

/** What an interrupted recording's row says under its name, on the Meetings page. */
/**
 * The one line Recent gives its recordings with no note (KNEG-575). They were
 * a card each, ahead of every saved meeting: twenty-four cards, on the profile
 * this was measured on, before the first meeting.
 */
export function unfinishedSummary(count: number): string {
  return count === 1 ? "1 unfinished recording" : `${count} unfinished recordings`;
}

/**
 * How many show as pills while a meeting has the page; the rest are a count.
 * On the page itself the list always waits behind Review, however few there
 * are, as the approved plan said (the owner, 2026-12-05).
 */
export const UNFINISHED_PILLS = 3;

export function interruptedMeta(recording: RecoverableRecording): string {
  if (recording.noteId !== null) return "Saved as a note · recording not added to it yet";
  return `Not a note yet · recording kept${recording.hasNotes ? " · typed notes kept" : ""}`;
}

/** The Meetings sentence for recordings left from earlier sessions. */
export function earlierRecordingsNotice(recordings: readonly RecoverableRecording[]): string {
  const n = recordings.length;
  const w = recordings.filter((recording) => recording.noteId === null).length;
  if (w === n) {
    return n === 1 ? "A recording from an earlier session has no note." : `${n} recordings from earlier sessions have no note.`;
  }
  if (w === 0) {
    return n === 1 ? "A recording from an earlier session is not in its note yet." : `${n} recordings from earlier sessions are not in their notes yet.`;
  }
  return `${n} recordings from earlier sessions are waiting: ${w} with no note, ${n - w} not in ${n - w === 1 ? "its note" : "their notes"} yet.`;
}
