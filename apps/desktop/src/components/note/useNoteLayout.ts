import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type WorkspaceNote } from "../../lib/ipc";

export const TABS = ["notes", "transcript", "replay"] as const;
export type Tab = typeof TABS[number];
export const TAB_LABELS: Record<Tab, string> = { notes: "Notes", transcript: "Transcript", replay: "Replay" };

/**
 * The window width at and above which the transcript is a column beside the
 * note rather than a tab. Chosen beside the old rail, when at 1280 with the
 * list panel open the note kept about 590px beside the 340px column (1280
 * less the rail, the card's margin and border, and a narrower panel); any
 * narrower and the editor is squeezed below a readable measure to make room
 * for it. Without the rail the note has somewhat more room at the same width,
 * and the breakpoint has not been revisited.
 */
const WIDE = "(min-width: 1280px)";

/**
 * Whether the reader has hidden the transcript column, for as long as the app
 * is open. Held here rather than in the component because `Notes.tsx` mounts
 * a workspace per note: each note opens with the column as the last one left
 * it, as the list panel keeps its state from page to page (`App.tsx`).
 */
let columnHiddenChoice = false;

/**
 * What a switch between the two layouts carries across; see `NoteWorkspace`.
 * `anchor` is the reading position; `reading`, a plain offset down the note,
 * is kept for when the anchor itself was inside something that remounted.
 */
type Flip = {
  anchor: { element: Element; offset: number } | null;
  reading: number;
  focus: "notes-tab" | "selected-tab" | null;
};

/**
 * What the reader is looking at: the element at `edge`, the top of the note's
 * scroller, and how far below the edge it starts. Found the way scroll
 * anchoring finds its anchor -- the first child that reaches past the edge,
 * then the first of that one's children that does -- so hidden tab panels,
 * which have no height, are passed over. It stops at a block whose children
 * are inline: `<code>` inside a paragraph moves to another line when the
 * column changes width, and anchoring on it would move the paragraph.
 *
 * An element rather than a pixel offset, because the note does not remount
 * when the layout switches, it reflows: the same offset lands on different
 * text in a column of a different width, and by the time the media listener
 * runs the old layout has already reflowed at the new one.
 */
function readingAnchor(body: HTMLElement, edge: number): Flip["anchor"] {
  let element: Element = body;
  for (;;) {
    const next: Element | undefined = [...element.children].find(child => {
      if (getComputedStyle(child).display === "inline") return false;
      const rect = child.getBoundingClientRect();
      return rect.height > 0 && rect.bottom > edge;
    });
    if (!next) break;
    element = next;
  }
  return element === body ? null : { element, offset: element.getBoundingClientRect().top - edge };
}
/**
 * What remounts when the width is crossed, so that focus inside it would fall to `<body>`. Not
 * `.note-full-player`: Replay's player is in the note column in both layouts, and stays mounted.
 */
const MOVING = '.note-side, .note-mini-player, [role="tabpanel"][id$="-panel-transcript"]';

/**
 * Where the one player is drawn. `note` is the note column -- in full over Replay, and otherwise a
 * full player in Replay. `inline` is the narrow mini card below the stable transcript wrapper;
 * `side` is the wide transcript column's card.
 */
type PlayerSlot = "note" | "side" | "inline";
const playerSlotOf = (wide: boolean, tab: Tab): PlayerSlot => tab === "replay" ? "note" : wide ? "side" : "inline";

export function useNoteLayout(note: Pick<WorkspaceNote, "id" | "hasTranscript">) {
  const [tab, setTab] = useState<Tab>("notes");
  const articleRef = useRef<HTMLElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [windowWide, setWindowWide] = useState(() => window.matchMedia(WIDE).matches);
  const [columnHidden, setColumnHidden] = useState(columnHiddenChoice);
  // Read by the media listener, which is subscribed once per note, and set as the button is pressed.
  const columnHiddenNow = useRef(columnHidden);
  const hasTranscript = note.hasTranscript;
  const hasTranscriptNow = useRef(hasTranscript);
  useLayoutEffect(() => { hasTranscriptNow.current = hasTranscript; }, [hasTranscript]);
  // The layout, rather than the width: a window at the width with the column hidden lays the note
  // out as a narrower one does, Transcript tab and all, and so does a note with no transcript.
  const wide = windowWide && !columnHidden && hasTranscript;
  // The layout on screen, which the media listener reads: by the time it runs, `query.matches`
  // already describes the width being moved to.
  const renderedWide = useRef(wide);
  const flip = useRef<Flip | null>(null);
  // How far down the note the reader is, in either layout. Narrower than the width the note
  // scrolls in `Notes.tsx`' `.notes-main`, below any notice above it; wide, in its own column.
  const readingOffset = useCallback((inWide: boolean) => {
    const body = bodyRef.current;
    if (!body) return 0;
    if (inWide) return body.scrollTop;
    const main = body.closest<HTMLElement>(".notes-main");
    return main ? main.getBoundingClientRect().top - body.getBoundingClientRect().top : 0;
  }, []);
  // The reading position as of the note's last scroll, kept up to date rather than measured when
  // the width is crossed: by the time the media listener runs, the old layout has already reflowed
  // at the new width, and Chromium's own scroll anchoring has moved it to suit that half-way
  // layout. An ordinary resize that reflows the note scrolls it too, through that anchoring, so it
  // is recorded like any other scroll.
  const lastReading = useRef<Pick<Flip, "anchor" | "reading">>({ anchor: null, reading: 0 });
  useEffect(() => {
    const main = articleRef.current?.closest<HTMLElement>(".notes-main");
    if (!main) return;
    let frame = 0;
    const record = () => {
      frame = 0;
      const body = bodyRef.current;
      if (!body) return;
      const scroller = renderedWide.current ? body : main;
      lastReading.current = { anchor: readingAnchor(body, scroller.getBoundingClientRect().top), reading: readingOffset(renderedWide.current) };
    };
    // Recorded a frame later, never in the event. Animation-frame callbacks run after media-query
    // change events in a rendering update, so a scroll that the crossing itself caused is recorded
    // after the listener has already taken the reading from before it.
    const scrolled = (event: Event) => {
      if (event.target !== main && event.target !== bodyRef.current) return;
      if (!frame) frame = requestAnimationFrame(record);
    };
    main.addEventListener("scroll", scrolled, { capture: true, passive: true });
    return () => { main.removeEventListener("scroll", scrolled, { capture: true }); cancelAnimationFrame(frame); };
  }, [readingOffset]);
  // What the reader was doing, taken before a switch of layout renders; see `Flip`.
  const takeFlip = useCallback((): Flip => {
    const article = articleRef.current;
    const active = document.activeElement;
    return {
      ...lastReading.current,
      focus: active?.id === `note-${note.id}-tab-transcript` ? "notes-tab"
        : active instanceof Element && article?.contains(active) && active.closest(MOVING) ? "selected-tab"
        : null,
    };
  }, [note.id]);
  useEffect(() => {
    const query = window.matchMedia(WIDE);
    const change = () => {
      const next = query.matches && !columnHiddenNow.current && hasTranscriptNow.current;
      // Taken on every change that moves the layout and cleared on one that does not, never kept
      // from an earlier one: two changes before a render leave the layout where it was, and the next
      // real switch must not carry a stale snapshot. With the column hidden, crossing the width
      // moves nothing.
      flip.current = next === renderedWide.current ? null : takeFlip();
      setWindowWide(query.matches);
      if (!next && articleRef.current?.querySelector(".transcript")?.contains(document.activeElement)) setTab("transcript");
      if (next) setTab(current => current === "transcript" ? "notes" : current);
    };
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, [takeFlip]);
  // The column's button. The same switch of layout as crossing the width, carried across the same way.
  const setColumn = useCallback((hide: boolean) => {
    flip.current = takeFlip();
    columnHiddenChoice = hide; columnHiddenNow.current = hide;
    setColumnHidden(hide);
    if (!hide) setTab(current => current === "transcript" ? "notes" : current);
  }, [takeFlip]);
  // The button moves the column over a moment (`data-column`, `styles.css`). Opening lays out at
  // once and the column grows into it. Closing is the other way about: the layout stays while the
  // column shrinks, and switches when that is over -- switched first, there would be no column
  // left to shrink.
  const [columnMove, setColumnMove] = useState<"opening" | "closing" | null>(null);
  const columnMoveNow = useRef(columnMove);
  columnMoveNow.current = columnMove;
  const endColumnMove = useCallback(() => {
    const move = columnMoveNow.current;
    if (move === null) return;
    columnMoveNow.current = null;
    if (move === "closing") setColumn(true);
    setColumnMove(null);
  }, [setColumn]);
  // The animation's end is what finishes a move. This is for an end that never comes: a column
  // taken off screen mid-move, by the window narrowing or the note's transcript going.
  useEffect(() => {
    if (columnMove === null) return;
    const late = window.setTimeout(endColumnMove, 700);
    return () => window.clearTimeout(late);
  }, [columnMove, endColumnMove]);
  const toggleColumn = () => {
    if (columnMove !== null) return;
    if (!columnHidden && wide) { setColumnMove("closing"); return; }
    const opening = columnHidden;
    setColumn(!columnHidden);
    if (opening) setColumnMove("opening");
  };
  // The reading position and focus, before the new layout is painted.
  useLayoutEffect(() => {
    renderedWide.current = wide;
    const carried = flip.current;
    flip.current = null;
    const body = bodyRef.current;
    const main = body?.closest<HTMLElement>(".notes-main");
    if (!carried || !body || !main) return;
    // `.notes-main` stops scrolling in the wide layout, but an element with `overflow: hidden`
    // keeps an offset it was given, and would hold the note up out of sight.
    if (wide) main.scrollTop = 0;
    const scroller = wide ? body : main;
    const anchor = carried.anchor;
    if (anchor && body.contains(anchor.element) && anchor.element.getClientRects().length > 0) {
      scroller.scrollTop += anchor.element.getBoundingClientRect().top - scroller.getBoundingClientRect().top - anchor.offset;
    } else if (wide) {
      body.scrollTop = carried.reading;
    } else {
      main.scrollTop += body.getBoundingClientRect().top - main.getBoundingClientRect().top + carried.reading;
    }
    const article = articleRef.current;
    const active = document.activeElement;
    // The Transcript tab goes to `display: none`, which does not always move focus off it at
    // once; anything else that remounted has already dropped focus to `<body>`.
    if (carried.focus === "notes-tab") document.getElementById(`note-${note.id}-tab-notes`)?.focus();
    else if (carried.focus === "selected-tab" && (active === document.body || !article?.contains(active))) {
      article?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus();
    }
  }, [wide, note.id]);
  const playerSlot = playerSlotOf(wide, tab);
  const shown: readonly Tab[] = wide ? TABS.filter(value => value !== "transcript") : TABS;
  // The card's height as `--player-h` on the article, for the transcript beside or under it to
  // keep its last line clear of the card (KNEG-448). Written straight onto the element rather
  // than into state, so a resize renders nothing and cannot move the player (KNEG-377). Attached
  // only to the slot holding the floating card -- the column's foot, or the mini player -- and
  // the variable goes with that slot.
  const observePlayer = useCallback((slot: HTMLDivElement | null) => {
    if (slot === null) return;
    const observer = new ResizeObserver(([entry]) => {
      const height = entry?.borderBoxSize[0]?.blockSize ?? slot.offsetHeight;
      articleRef.current?.style.setProperty("--player-h", `${height}px`);
    });
    observer.observe(slot, { box: "border-box" });
    return () => {
      observer.disconnect();
      articleRef.current?.style.removeProperty("--player-h");
    };
  }, []);
  // The one player is rendered once, into an element of its own, and the slot on screen holds
  // that element (KNEG-488). Rendered in each slot instead, it was mounted afresh on every move --
  // a tab switch, a crossing of the width, hiding the column -- and its new `<audio>` loaded from
  // nothing, resuming from the old player's position after a gap: up to 150 ms between two
  // playing 50 ms samples in headless Edge, where a kept element shows about 60. A media element
  // moved from one parent to another within a task keeps playing; it is paused only if it is
  // still out of the document when the browser next looks.
  const [playerHost] = useState(() => {
    const host = document.createElement("div");
    host.className = "player-host";
    return host;
  });
  // A paused player can be hidden on Notes. On the first Transcript
  // commit the source effect may jump to a search hit before ResizeObserver
  // delivers the player's new height. Reserve it before that first jump.
  useLayoutEffect(() => {
    if (tab !== "transcript" || playerSlot !== "inline") return;
    const slot = playerHost.parentElement;
    if (slot && articleRef.current?.contains(slot)) {
      articleRef.current.style.setProperty("--player-h", `${slot.getBoundingClientRect().height}px`);
    }
  }, [playerHost, playerSlot, tab]);
  const holdPlayer = useCallback((slot: HTMLDivElement | null) => {
    if (slot !== null && playerHost.parentNode !== slot) slot.appendChild(playerHost);
  }, [playerHost]);
  const holdObservedPlayer = useCallback((slot: HTMLDivElement | null) => {
    holdPlayer(slot);
    return observePlayer(slot);
  }, [holdPlayer, observePlayer]);
  return { tab, setTab, articleRef, bodyRef, wide, windowWide, hasTranscript, columnHidden,
    columnMove, endColumnMove, toggleColumn, renderedWide, playerSlot, playerHost, holdPlayer, holdObservedPlayer, shown };
}
