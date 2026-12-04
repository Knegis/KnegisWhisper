import type { TranscriptRow } from "../generated/ipc-types.js";
import type { TranscriptSection } from "./transcriptLayout.js";

export type TranscriptWindow = { first: number; last: number };

/** Budget both cheap short lines and expensive wrapped text or timed-word controls. */
export function transcriptWindows(rows: readonly TranscriptRow[]): TranscriptWindow[] {
  const windows: TranscriptWindow[] = [];
  let chars = 0, words = 0, count = 0;
  for (const row of rows) {
    if (count === 0 || count >= 128 || chars + row.text.length > 32768 || words + row.words.length > 768) {
      windows.push({ first: row.index, last: row.index });
      chars = 0; words = 0; count = 0;
    }
    const current = windows[windows.length - 1]!;
    current.last = row.index;
    chars += row.text.length;
    words += row.words.length;
    count++;
  }
  return windows;
}

export function windowForRow(windows: readonly TranscriptWindow[], index: number): number {
  let low = 0, high = windows.length;
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (windows[mid]!.last < index) low = mid + 1; else high = mid;
  }
  const page = windows[low];
  return page && page.first <= index ? low : -1;
}

/** Slice the original layout so section and turn keys survive page boundaries. */
export function visibleSections(sections: readonly TranscriptSection[], window: TranscriptWindow): TranscriptSection[] {
  const result: TranscriptSection[] = [];
  for (const section of sections) {
    const turns = [];
    for (const turn of section.turns) {
      const first = turn.rows[0]?.index, last = turn.rows.at(-1)?.index;
      if (first === undefined || last === undefined || last < window.first || first > window.last) continue;
      if (first >= window.first && last <= window.last) turns.push(turn);
      else turns.push({ ...turn, rows: turn.rows.filter(row => row.index >= window.first && row.index <= window.last) });
    }
    if (turns.length) result.push({ ...section, turns });
  }
  return result;
}

const PART_CHARS = 8192;
export function lineTextParts(text: string): [number, number][] {
  const parts: [number, number][] = [];
  for (let from = 0; from < text.length;) {
    let to = Math.min(text.length, from + PART_CHARS);
    const unit = text.charCodeAt(to);
    if (unit >= 0xdc00 && unit <= 0xdfff) to--;
    parts.push([from,to]);
    from=to;
  }
  return parts;
}

type WordPiece = {word:number; text:string; space:boolean};
export function lineWordParts(words: readonly {text:string}[]): WordPiece[][] {
  const pages: WordPiece[][] = [];
  let page: WordPiece[] = [], chars=0;
  for (const [word, value] of words.entries()) {
    for (const [from,to] of lineTextParts(value.text)) {
      const text = value.text.slice(from,to);
      if (page.length && (page.length >= 128 || chars + text.length + 1 > PART_CHARS)) {
        pages.push(page); page=[]; chars=0;
      }
      page.push({word,text,space:from === 0});
      chars+=text.length+1;
    }
  }
  if (page.length) pages.push(page);
  return pages;
}
