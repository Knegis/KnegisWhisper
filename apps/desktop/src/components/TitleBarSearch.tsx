import { useEffect, useRef, useState } from "react";
import { getSetting, searchByMeaning, searchNotes, type MeaningHit, type SearchHit } from "../lib/ipc";
import { hitMeta, meaningOptions } from "../lib/searchHit";
import { Icon } from "./Icon";

/**
 * The title bar's search field: always drawn, focused by Ctrl+K (Cmd+K), and
 * cleared and left by Escape. It searches notes -- meetings among them, since
 * a recorded meeting is a note -- and nothing else, which is why the field
 * says "notes and meetings" and not dictations. `open` is whether the results
 * popup shows, not whether the field does.
 *
 * The popup opens when something is asked of it -- typing, ArrowDown, Ctrl+K,
 * or a click in the field -- and not when the field gains focus. The field is
 * always in the title bar now, on the way from the window buttons to the
 * page, so opening on focus dropped a popup over the page for everyone who
 * only tabbed past it. Ctrl+K focuses and selects the field; it and a click
 * show the results for a query already in it, and with the field empty leave
 * the popup to the first key, since there is nothing yet to show.
 * `aria-controls` names the results only while they exist: the listbox is
 * rendered inside the popup, and an id that points at nothing is an error
 * to anything reading it.
 */
export function TitleBarSearch({ onOpenNote, onOpenMeaningSettings }: { onOpenNote: (id: number, transcriptRow?: number) => void; onOpenMeaningSettings: () => void }) {
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [hits, setHits] = useState<SearchHit[]>([]);
  // Search by meaning (KNEG-73): asked beside the words, listed after them, and nothing while it is off.
  const [meaning, setMeaning] = useState<MeaningHit[]>([]);
  const [meaningLoading, setMeaningLoading] = useState(false);
  // Why a meaning search failed, so the popup can say so rather than read as "nothing similar"
  // (KNEG-633); and whether search by meaning is off, read once each time the popup opens, so
  // someone who would want it learns where it is (KNEG-634).
  const [meaningFailed, setMeaningFailed] = useState<string | null>(null);
  const [meaningOff, setMeaningOff] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    // Text fields also match :focus-visible after a click. Keep the search
    // pills' outline for keyboard navigation, including Ctrl+K in either pane.
    const outside = (event: PointerEvent) => {
      delete document.documentElement.dataset.searchKeyboard;
      if (event.target instanceof Node && !root.current?.contains(event.target)) setOpen(false);
    };
    const shortcut = (event: KeyboardEvent) => {
      if (event.key === "Tab") document.documentElement.dataset.searchKeyboard = "";
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "k") {
        document.documentElement.dataset.searchKeyboard = "";
        event.preventDefault(); input.current?.focus(); input.current?.select();
        // The field's own value, not `query`: this listener is registered once, and would read the first render's.
        if (input.current?.value.trim()) setOpen(true);
      }
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", shortcut);
    return () => {
      delete document.documentElement.dataset.searchKeyboard;
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", shortcut);
    };
  }, []);
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    void getSetting("search.semantic").then(value => { if (!cancelled) setMeaningOff(value !== true); }).catch(() => { if (!cancelled) setMeaningOff(false); });
    return () => { cancelled = true; };
  }, [open]);
  useEffect(() => {
    let cancelled = false;
    setHits([]); setMeaning([]); setActive(0); setError(null); setMeaningFailed(null);
    if (!open || !query.trim()) { setLoading(false); setMeaningLoading(false); return; }
    setLoading(true);
    setMeaningLoading(query.trim().length >= 3);
    const meaningRequest = new AbortController();
    const timer = window.setTimeout(() => {
      void searchNotes(query.trim(), 8).then(value => { if (!cancelled) setHits(value); })
        .catch(e => { if (!cancelled) setError(String(e)); })
        .finally(() => { if (!cancelled) setLoading(false); });
      // Its failure is not the words' failure: the words' results stay, and the popup says the
      // meaning half didn't run (KNEG-633). Off or not installed is an empty answer, not a failure.
      if (query.trim().length >= 3) {
        void searchByMeaning(query.trim(), 5, meaningRequest.signal).then(value => { if (!cancelled) setMeaning(value); })
          .catch((cause: unknown) => { if (!cancelled) { setMeaning([]); setMeaningFailed(cause instanceof Error ? cause.message : String(cause)); } })
          .finally(() => { if (!cancelled) setMeaningLoading(false); });
      }
    }, 180);
    return () => { cancelled = true; window.clearTimeout(timer); meaningRequest.abort(); };
  }, [query, open]);
  // Lines found by meaning that the words already found are not listed twice.
  const extra = meaningOptions(hits, meaning);
  const options = hits.length + extra.length;
  // A hit in a meeting transcript opens the note at its row (KNEG-406).
  const choose = (hit: SearchHit) => { onOpenNote(hit.id, hit.transcriptRow?.index); setOpen(false); input.current?.blur(); };
  const chooseMeaning = (hit: MeaningHit) => { onOpenNote(hit.noteId, hit.rowIndex); setOpen(false); input.current?.blur(); };
  const optionId = (index: number) => index < hits.length ? `titlebar-hit-${hits[index]!.id}` : `titlebar-meaning-${extra[index - hits.length]!.noteId}-${extra[index - hits.length]!.rowIndex}`;
  // No `title` on the field: the trailing hint already says Ctrl+K, and the
  // window's tooltip would open under the field exactly where the results do.
  return <div className="titlebar-search" ref={root} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false); }}>
    <Icon name="search" size={16} />
    <input ref={input} type="search" role="combobox" aria-label="Search notes and meetings" placeholder="Search notes and meetings" aria-keyshortcuts="Control+K Meta+K"
      value={query} aria-expanded={open} aria-controls={open ? "titlebar-search-results" : undefined} aria-autocomplete="list"
      aria-activedescendant={open && active < options ? optionId(active) : undefined}
      onClick={() => { if (query.trim()) setOpen(true); }}
      onChange={event => { setQuery(event.target.value); setHits([]); setLoading(!!event.target.value.trim()); setOpen(true); }}
      onKeyDown={event => {
        if (event.key === "Escape") { event.preventDefault(); setQuery(""); setOpen(false); input.current?.blur(); }
        // ArrowDown opens a closed popup, as a combobox's does; the arrows move through the
        // results once it is open. ArrowUp on a closed one opens nothing.
        if (event.key === "ArrowDown" && !open) { event.preventDefault(); setOpen(true); }
        else if ((event.key === "ArrowDown" || event.key === "ArrowUp") && open) {
          event.preventDefault();
          setActive(value => options ? (value + (event.key === "ArrowDown" ? 1 : -1) + options) % options : 0);
        }
        if (event.key === "Enter" && open && active < options) {
          event.preventDefault();
          if (active < hits.length) choose(hits[active]!); else chooseMeaning(extra[active - hits.length]!);
        }
      }} />
    <span className="titlebar-search-key" aria-hidden="true">ctrl k</span>
    {open && <div className="titlebar-search-popup">
      <div className="titlebar-search-status" role="status">{!query.trim() ? "Search titles, notes, transcripts and speaker names" : loading ? "Searching…" : error ? "Search unavailable" : hits.length ? `${hits.length} result${hits.length === 1 ? "" : "s"}` : extra.length ? "No notes with these words" : meaningLoading ? "Searching…" : "No matching notes"}</div>
      {error && <p className="error" role="alert">{error}</p>}
      <div id="titlebar-search-results" role="listbox" aria-label="Matching notes">
        {hits.map((hit, index) => <button type="button" role="option" aria-selected={index === active} id={`titlebar-hit-${hit.id}`} key={hit.id}
          onMouseDown={event => event.preventDefault()} onMouseEnter={() => setActive(index)} onClick={() => choose(hit)}>
          <strong>{hit.title || "Untitled note"}</strong><span>{hitMeta(hit)}</span>
        </button>)}
        {extra.length > 0 ? <div className="titlebar-search-group" role="presentation">Closest in meaning</div> : null}
        {extra.map((hit, offset) => {
          const index = hits.length + offset;
          return <button type="button" role="option" aria-selected={index === active} id={optionId(index)} key={`${hit.noteId}-${hit.rowIndex}`}
            onMouseDown={event => event.preventDefault()} onMouseEnter={() => setActive(index)} onClick={() => chooseMeaning(hit)}>
            <strong>{hit.title || "Untitled note"}</strong><span>{hit.text}</span>
          </button>;
        })}
        {meaningLoading && !loading && hits.length === 0 ? <div className="titlebar-search-status">Searching by meaning…</div> : null}
      </div>
      {meaningFailed !== null ? <p className="titlebar-search-note" title={meaningFailed}>Closest in meaning unavailable: {meaningFailed}</p>
        : meaningOff && query.trim().length >= 3 && !loading ? <button type="button" className="titlebar-search-note titlebar-search-hint"
          onMouseDown={event => event.preventDefault()} onClick={() => { setOpen(false); onOpenMeaningSettings(); }}
          // Escape leaves the search from here too, as it does from the field.
          onKeyDown={event => { if (event.key === "Escape") { event.preventDefault(); setQuery(""); setOpen(false); event.currentTarget.blur(); } }}>
          Search by meaning is off. Turn it on in Settings › Local text models.
        </button> : null}
    </div>}
  </div>;
}
