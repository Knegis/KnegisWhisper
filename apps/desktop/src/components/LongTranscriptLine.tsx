import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { TranscriptRow } from "../generated/ipc-types";
import { textParts, type FindMatch } from "../lib/transcriptFind";
import { wordAt, wordsMatchText } from "../lib/wordTiming";
import { lineTextParts, lineWordParts } from "../lib/transcriptWindows";
import type { TranscriptActions } from "./TranscriptSections";

/** An unusually long stored segment still has one row number and one selection. */
export function LongTranscriptLine({ row, found, currentMatch, active, stop, canPlay, actions }: {
  row: TranscriptRow; found: readonly FindMatch[] | undefined; currentMatch: number | null;
  active: boolean; stop: boolean; canPlay: boolean; actions: TranscriptActions;
}) {
  const matched = Boolean(found?.length);
  const timed = useMemo(() => canPlay && !matched && row.words.length > 0 && wordsMatchText(row.words, row.text), [canPlay, matched, row]);
  const parts = useMemo(() => timed ? lineWordParts(row.words) : [], [timed, row.words]);
  const textPartsOfRow = useMemo(() => timed ? [] : lineTextParts(row.text), [timed, row.text]);
  const [requested, setRequested] = useState(0);
  const [playingWord, setPlayingWord] = useState<number | null>(null);
  const [wordStop, setWordStop] = useState(0);
  const focusAfter = useRef<number | null>(null);
  const root = useRef<HTMLSpanElement>(null);
  const total = timed ? parts.length : textPartsOfRow.length;
  const page = Math.min(requested, Math.max(0, total - 1));
  const fragments = parts[page] ?? [];
  const hasWordStop = fragments.some(fragment => fragment.word === wordStop);
  const [from, to] = textPartsOfRow[page] ?? [0, 0];
  const current = currentMatch === null ? undefined : found?.find(match => match.ordinal === currentMatch);
  useLayoutEffect(() => {
    if (!current) return;
    const next = textPartsOfRow.findIndex(([lo, hi]) => current.start >= lo && current.start < hi);
    if (next >= 0) setRequested(next);
  }, [current, textPartsOfRow]);

  useEffect(() => {
    if (!active || !timed) { setPlayingWord(null); return; }
    let frame = 0, previous: number | null = null;
    const tick = () => {
      const seconds = actions.time();
      const word = seconds === null ? null : wordAt(row.words, seconds);
      if (word !== previous) {
        previous = word; setPlayingWord(word);
        if (word !== null) {
          const next = parts.findIndex(part => part[0]!.word <= word && part[part.length - 1]!.word >= word);
          if (next >= 0) setRequested(next);
        }
      }
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [active, timed, row.words, parts, actions]);

  useLayoutEffect(() => {
    if (focusAfter.current === null) return;
    root.current?.querySelector<HTMLElement>(`[data-word="${focusAfter.current}"]`)?.focus();
    focusAfter.current = null;
  }, [page,wordStop]);

  const localMatches = (found ?? []).filter(match => match.end > from && match.start < to)
    .map(match => ({ ...match, start: Math.max(0, match.start - from), end: Math.min(to, match.end) - from }));
  return <span className="transcript-text" ref={root}>
    {timed ? fragments.map(({word, text, space}, index) => <Fragment key={index}>
      {space && index > 0 ? " " : null}
      <span role="button" className={word === playingWord ? "transcript-word transcript-word-current" : "transcript-word"}
        data-word={word} tabIndex={stop && (word === wordStop || (index === 0 && !hasWordStop)) ? 0 : -1}
        onFocus={() => setWordStop(word)}
        onClick={event => {
          if (event.shiftKey) return;
          event.stopPropagation();
          const selected = window.getSelection();
          if (!selected || selected.isCollapsed) actions.playWord(row, row.words[word]!.start);
        }}
        onKeyDown={event => {
          if (event.key === "Enter" || event.key === " ") {
            if (!event.shiftKey) { event.preventDefault(); event.stopPropagation(); actions.playWord(row, row.words[word]!.start); }
            return;
          }
          if (!["Home","End","ArrowLeft","ArrowRight"].includes(event.key)) return;
          event.stopPropagation(); event.preventDefault();
          const target = event.key === "Home" ? 0 : event.key === "End" ? row.words.length - 1 : Math.max(0,Math.min(row.words.length - 1,word + (event.key === "ArrowLeft" ? -1 : 1)));
          if (target === word) return;
          const next = parts.findIndex(part => part[0]!.word <= target && part[part.length - 1]!.word >= target);
          if (next >= 0) { focusAfter.current = target; setWordStop(target); setRequested(next); }
        }}>{text}</span>
    </Fragment>) : textParts(row.text.slice(from,to),localMatches).map((part,i) => part.ordinal === null ? <Fragment key={i}>{part.text}</Fragment> :
      <mark key={i} className={part.ordinal === currentMatch ? "transcript-match transcript-match-current" : "transcript-match"}>{part.text}</mark>)}
    {total > 1 && <span className="transcript-pages" role="group" aria-label="Line text pages"
      onClick={event => event.stopPropagation()} onKeyDown={event => event.stopPropagation()}>
      <button type="button" disabled={page === 0} onClick={()=>setRequested(page-1)}>Previous part</button>
      <span>{page+1} / {total}</span>
      <button type="button" disabled={page+1 === total} onClick={()=>setRequested(page+1)}>Next part</button>
    </span>}
  </span>;
}
