import type { SearchHit, TranscriptRow } from "../generated/ipc-types.js";

export type FixtureSearchNote = { id: number; title: string; content: string };

/**
 * Search the live fixture notes with substrings, where Rust uses FTS5 words.
 * Named speaker hits come first: every query word must occur in the name or
 * the same row's text, and at least one must occur in the name. The first
 * matching row supplies the hit, marking the first query word in its text,
 * or showing its first 90 characters when only the name matches.
 * Remaining notes match the whole trimmed, lower-cased query in their content,
 * then title, then a row's text. Empty queries find nothing. Generated speaker
 * labels are not names. Each note appears once.
 * Rust orders speaker hits by when the note last changed and ranks the rest;
 * the fixture keeps list order within each group.
 */
export function fixtureSearch(
  notes: readonly FixtureSearchNote[],
  rowsOf: (noteId: number) => readonly TranscriptRow[],
  query: string,
): SearchHit[] {
  query = query.trim().toLowerCase();
  if (query === "") return [];
  const words = query.split(/\s+/);
  const named = (speaker: string | null) =>
    speaker !== null && !/^(You|Others|Unknown speaker|Speaker \d+)$/.test(speaker) ? speaker : null;
  const marked = (text: string, word: string) => {
    const at = text.toLowerCase().indexOf(word);
    return `${text.slice(Math.max(0, at - 35), at)}[${text.slice(at, at + word.length)}]${text.slice(at + word.length, at + word.length + 35)}`;
  };
  const hits: SearchHit[] = [];
  const found = new Set<number>();
  for (const note of notes) {
    const row = rowsOf(note.id).find((row) => {
      const name = named(row.speaker)?.toLowerCase();
      if (name === undefined) return false;
      const text = row.text.toLowerCase();
      return words.every((word) => name.includes(word) || text.includes(word))
        && words.some((word) => name.includes(word));
    });
    if (!row) continue;
    const word = words.find((word) => row.text.toLowerCase().includes(word));
    hits.push({
      id: note.id,
      title: note.title,
      snippet: word === undefined ? row.text.slice(0, 90) : marked(row.text, word),
      transcriptRow: { index: row.index, startSeconds: row.startSeconds, speaker: named(row.speaker) },
    });
    found.add(note.id);
  }
  for (const note of notes) {
    if (found.has(note.id)) continue;
    if (note.content.toLowerCase().includes(query)) {
      hits.push({ id: note.id, title: note.title, snippet: marked(note.content, query), transcriptRow: null });
    } else if (note.title.toLowerCase().includes(query)) {
      hits.push({ id: note.id, title: note.title, snippet: note.content.slice(0, 90), transcriptRow: null });
    } else {
      const row = rowsOf(note.id).find((row) => row.text.toLowerCase().includes(query));
      if (!row) continue;
      hits.push({
        id: note.id,
        title: note.title,
        snippet: marked(row.text, query),
        transcriptRow: { index: row.index, startSeconds: row.startSeconds, speaker: named(row.speaker) },
      });
    }
  }
  return hits;
}
