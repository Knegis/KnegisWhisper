/**
 * What the Change speaker form offers and asks for (KNEG-578): who is in the note, which lines a
 * move reaches, and who they go to. The rules a move is held to are Rust's
 * (`crates/notes-core/src/speaker_moves.rs`).
 *
 * Pure -- no React -- so it is tested (`tests/speakerMoves.test.ts`).
 */
import type { MovedLine, MoveTarget, TranscriptRow } from "../generated/ipc-types.js";
import { matchingSuggestions, normaliseSpeakerName } from "./speakerNames.js";

export type NoteSpeaker = { id: string; name: string; lines: number };

/** The speakers with lines in the note, in the order they first speak. "You", "Others" and a name typed on a line have no id, so nothing can be given to them. */
export function noteSpeakers(rows: readonly TranscriptRow[]): NoteSpeaker[] {
  const found = new Map<string, NoteSpeaker>();
  for (const { speaker, speakerId } of rows) {
    if (speakerId === null) continue;
    const seen = found.get(speakerId);
    if (seen) seen.lines += 1;
    else found.set(speakerId, { id: speakerId, name: speaker ?? speakerId, lines: 1 });
  }
  return [...found.values()];
}

/**
 * The speaker whose every line can be moved at once: the one who has all the chosen lines, and
 * others besides. This is how two labels for one person are merged, and how a line with no time,
 * which can't be selected, is reached.
 */
export function wholeSpeaker(rows: readonly TranscriptRow[], chosen: readonly TranscriptRow[]): NoteSpeaker | null {
  const id = chosen[0]?.speakerId ?? null;
  if (id === null || chosen.some(row => row.speakerId !== id)) return null;
  const speaker = noteSpeakers(rows).find(item => item.id === id);
  return speaker !== undefined && speaker.lines > chosen.length ? speaker : null;
}

/**
 * Who the form's field says. A pill is one speaker, whoever else shares the name; a typed name that
 * a speaker already has is that speaker. Null while it says nobody.
 */
export function moveTarget(value: string, picked: string | null, speakers: readonly NoteSpeaker[]): Exclude<MoveTarget, { kind: "detected" }> | null {
  if (picked !== null) return { kind: "speaker", id: picked };
  const name = normaliseSpeakerName(value);
  if (name === "") return null;
  const there = speakers.find(speaker => speaker.name.toLocaleLowerCase() === name.toLocaleLowerCase());
  return there ? { kind: "speaker", id: there.id } : { kind: "new", name };
}

/** Whether giving `lines` to `target` would change any of them. */
export function movesAny(lines: readonly TranscriptRow[], target: MoveTarget | null): boolean {
  if (target === null) return false;
  if (target.kind === "new") return lines.length > 0;
  return lines.some(row => target.kind === "detected" ? row.moved : row.speakerId !== target.id);
}

/** Names to offer for someone who is not in the note yet. */
export function newNameSuggestions(value: string, suggestions: readonly string[], speakers: readonly NoteSpeaker[]): string[] {
  const there = new Set(speakers.map(speaker => speaker.name.toLocaleLowerCase()));
  return matchingSuggestions("", value, suggestions.filter(name => !there.has(name.toLocaleLowerCase())));
}

/** The lines as they are shown, which Rust holds them to before it moves any. */
export function asShown(lines: readonly TranscriptRow[]): MovedLine[] {
  return lines.map(({ index, speakerId, text }) => ({ index, speakerId, text }));
}

export function lineCount(count: number): string {
  return count === 1 ? "1 line" : `${count} lines`;
}

/** What is said once it is done. */
export function movedSentence(count: number, target: MoveTarget, speakers: readonly NoteSpeaker[]): string {
  if (target.kind === "detected") return `Put ${lineCount(count)} back to the detected speaker.`;
  const name = target.kind === "new" ? target.name : speakers.find(speaker => speaker.id === target.id)?.name ?? target.id;
  return `Moved ${lineCount(count)} to ${name}.`;
}
