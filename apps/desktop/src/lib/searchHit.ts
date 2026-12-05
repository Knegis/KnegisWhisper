import type { SearchHit } from "../generated/ipc-types.js";
import { formatClock } from "./clock.js";

/**
 * What a search hit says under its title: the snippet, and before it when
 * the words were said when the hit is in a meeting transcript's row
 * ("12:40 · …"), on the player's clock (KNEG-406). A row with no time, or no
 * row, is the snippet alone; 0:00 would be a time nobody said it at.
 *
 * A row somebody named the speaker of says who ("12:40 · Anna: …"), so a
 * search for a name shows that the name is why the row was found (KNEG-538).
 */
export function hitMeta(hit: SearchHit): string {
  const row = hit.transcriptRow;
  const said = row?.speaker ? `${row.speaker}: ${hit.snippet}` : hit.snippet;
  const start = row?.startSeconds;
  return start === null || start === undefined ? said : `${formatClock(start)} · ${said}`;
}

/**
 * The lines found by meaning to list after the words' hits (KNEG-73): those a
 * words hit does not already point at, in their own order.
 */
export function meaningOptions<H extends { id: number; transcriptRow: { index: number } | null }, M extends { noteId: number; rowIndex: number }>(
  hits: readonly H[],
  meaning: readonly M[],
): M[] {
  const shown = new Set(hits.filter((hit) => hit.transcriptRow !== null).map((hit) => `${hit.id}:${hit.transcriptRow!.index}`));
  return meaning.filter((hit) => !shown.has(`${hit.noteId}:${hit.rowIndex}`));
}
