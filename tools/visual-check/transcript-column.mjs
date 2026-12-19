#!/usr/bin/env node
/**
 * Measures, against dev fixtures, the transcript column beside a note in a
 * wide window as the M6 redesign draws it (KNEG-448). The ids are the plan's,
 * grouped by what they measure rather than in the order they run: 1, 11, 13,
 * 14 and 16 are the column's header, sections, turns, rename and hover, 2 and
 * 3 the player card, 4, 8 and 12 the click model (a press plays from a line,
 * Shift selects a range the card offers to play, one tab stop with the arrow
 * keys between lines), 5, 6, 7, 17, 18 and 19 Follow (the card's chip keeps
 * the playing line in view until the person scrolls, and gives way to a search
 * hit's row; the transcript coming on screen brings the line back; closing a
 * section that is not playing is the app's scroll, not the person's; 20, a key
 * typed in Find while a glide runs does not leave its line short; 21, a touch
 * drag on the mini card moves neither the transcript nor Follow), 9 and 10 Find in this transcript (the head's search button opens
 * a find bar that marks the matches and moves between them without playing; a
 * playing line that matches shows its marks rather than its words), and 15 a
 * meeting of 1,500 lines, injected in place of the fixture's, playing without
 * a long task.
 *
 * Fixture note 106, "Roadmap review — long transcript"
 * (`apps/desktop/src/lib/devFixtures.ts`, its rows in `lib/fixtureTranscript.ts`):
 * a 690 s recording, which the fixtures serve as a playable WAV of that
 * length, and a transcript in three five-minute sections starting at 0, 300
 * and 600 s. The player ticks the scrubber where every section after the
 * first starts.
 *
 * Each check starts from a fresh load at 1440x900 on Notes with note 106
 * opened from the library (13 also at 1000x720 on the Transcript tab), and
 * measures in both colour schemes: `prefers-color-scheme` emulated over CDP,
 * which is what the stylesheet reads (`styles.css`,
 * `@media (prefers-color-scheme: light)`), with `data-theme` set on the root
 * to match. Presses are real CDP pointer presses. Edge runs with
 * `--mute-audio`, and a count of `play()` calls is installed before the
 * page's own code runs, as `transcript-search.mjs` installs it.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, press, reload, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const isMain = isEntryPoint(import.meta.url);

const EDGE_ARGS = []; // launchEdge mutes every run (KNEG-594).
const NAV_PILL = "button.nav-pill";
const WIDE = { width: 1440, height: 900 };
const TITLE = "Roadmap review — long transcript";
const SCHEMES = ["dark", "light"];
const CARD = ".note-side .note-side-player";
/** Note 106's recording, and where its second and third sections start (`lib/fixtureTranscript.ts`). */
const DURATION = 690;
const SECTION_STARTS = [300, 600];
/** The card's distance from the column's left, right and bottom edges. */
const INSET = 0;
const INSET_TOLERANCE = 0.5;
const PLAY_SIZE = 44;
/** The card's corners (`.note-side-player`) and its solid fill (`.recording-player`, #3b3628), the same in both schemes. */
const CARD_RADIUS = "30px";
const CARD_FILL = "rgb(59, 54, 40)";
/** How far a tick's centre may sit from where the thumb would at that time. */
const MARK_TOLERANCE = 1;
const SKIP_FROM = 100;
const SKIP_TOLERANCE = 0.1;
const CLOCK = /^\d+:\d\d \/ \d+:\d\d$/;
const NARROW = { width: 1000, height: 720 };
const SIDE_BODY = ".note-side .note-side-body";
/**
 * Note 106 as `transcriptSections(longTranscriptRows())` lays it out (`lib/transcriptLayout.ts`
 * over `lib/fixtureTranscript.ts`), computed in node from the compiled `.test-build` on
 * 2026-10-12: three sections of 26, 19 and 9 lines, in 19, 14 and 8 turns.
 * `tests/fixtureTranscript.test.ts` pins the same titles and counts, so a change to the fixture
 * fails there before it fails here.
 */
const SECTIONS = [
  { title: "0:00 – 5:00", lines: 26 },
  { title: "5:00 – 10:00", lines: 19 },
  { title: "10:00 – 11:30", lines: 9 },
];
const LINES = 54;
const TURNS = 41;
const MARKER = 6;
/** How far claim 13 scrolls the transcript before reading where its head is. */
const HEAD_SCROLL = 600;
const HEAD_TOLERANCE = 1;
/** Claim 3's second part plays from here: inside "Tack alla för idag" (648 to 656 s), in the last section. */
const PLAY_FROM = 650;
/** Claim 11 renames the second turn's speaker, Jonas, whose first line starts at 0:22. */
const RENAME_NAME = "Jonas";
/** Claim 16 hovers line 2, "Vi går igenom tre saker…" (6 to 14 s), which has no word timings. */
const HOVER_LINE = 1;
const LOADING = "Loading transcript and recording…";
/** How long claim 14 holds `note_transcript_rows` back. */
const ROWS_DELAY_MS = 4000;
const NOTE_ID = 106;
/** Claim 4 presses line 4, "Bygget går igenom…" (22 to 30 s, Jonas's turn), which has no word timings. */
const CLICK_LINE = 3;
const CLICK_SPEAKER = "Jonas";
/** How far from a line's start the recording may be once it plays from it. */
const LANDING_TOLERANCE = 0.3;
/** Claim 8 selects lines 6 to 8, across three turns: Jonas 41–50 s, Maja 53–60 s, Speaker 3 63–72 s. */
const RANGE_FROM = 5;
const RANGE_TO = 7;
const RANGE_LINES = [5, 6, 7];
/** How far from the selection's end its playback may stop. */
const STOP_TOLERANCE = 0.25;
/** Claim 8 plays its selection at this speed, so the 31 s it spans take about 16. */
const RANGE_RATE = "2";
/** Note 106's one untimed line (line 40, Maja's "Det är i alla fall…") and the lines either side of it. */
const BEFORE_UNTIMED = 38;
const UNTIMED = 39;
const AFTER_UNTIMED = 40;
/** How many Tabs claim 12 may press walking through the transcript: it holds 3 toggles, 41 turn names and the line stops. */
const TAB_LIMIT = 150;
/**
 * Claim 12 then pauses the recording here, inside line 43 (9:20 to 9:30, in the second section),
 * from a fresh load with nothing selected or focused: the tab stop is the line at the player's
 * time (`lastStartedLine`), not line 1.
 */
const PAUSED_AT = 565;
const PAUSED_LINE = 42;
/** CDP's modifier bit for Shift. */
const SHIFT = 8;
const KEY_CODES = { Escape: 27, Enter: 13, Tab: 9, ArrowDown: 40, ArrowUp: 38, PageDown: 34, Backspace: 8 };
/**
 * Claims 5 and 6 start playback with a press on line 25, "Den tar jag, jag har skrivit om hälften."
 * (Jonas, 4:35 to 4:45), the second-last line of the first section. The press brings it to the
 * foot of the visible band, so the lines after it start below the band.
 */
const FOLLOW_LINE = 24;
/** The speed claims 5 to 7 play at, so the line changes they wait on come twice as fast. */
const FOLLOW_RATE = "2";
/** How long after a line starts playing claims 5 to 7 read where it stands: time for a smooth scroll it set off to end. */
const SETTLE_MS = 800;
/** How many line changes after the pressed line claim 5 watches. */
const FOLLOW_CHANGES = 2;
/** How far up claim 6's real wheel scrolls the column. */
const WHEEL = 400;
/** How far the playing line's centre may sit from the visible band's once Follow is pressed again. */
const CENTRE_TOLERANCE = 40;
/** Claim 7 plays from here, inside line 26 (4:49 to 4:58), so playback crosses into the second section at 5:02. */
const CROSS_FROM = 295;
const SECOND_SECTION = SECTIONS[1].title;
/** The section claim 19 closes below the playing line. */
const THIRD_SECTION = SECTIONS[2].title;
/** How long into a glide claim 20 types its space: well inside a smooth scroll of over a thousand pixels. */
const GLIDE_KEY_MS = 80;
/** How far claim 21's touch drags move, upwards: far enough to scroll the transcript a good way when it scrolls at all. */
const TOUCH_DRAG = 150;
/** How far claim 21 drags the scrubber by touch, and how far on the recording must then be. */
const SCRUB_DRAG = 150;
const SCRUB_MIN_S = 20;
/** The first line of the second section: line 27, "Då går vi vidare…" (5:02). */
const SECOND_SECTION_FIRST = SECTIONS[0].lines;
/**
 * Claim 17 searches for a word only line 4 says, "Bygget går igenom på alla tre plattformarna…"
 * (0:22), with the player paused at 9:20, inside line 43 (9:20 to 9:30), far from it.
 */
const HIT_QUERY = "plattformarna";
const HIT_ROW = 3;
const HIT_FROM = 560;
const MINI = ".note-detail .note-mini-player";
const FIND_BUTTON = ".note-side .transcript-head button.transcript-find";
/**
 * What claims 9 and 10 find (`lib/fixtureTranscript.ts`, counted in `tests/fixtureTranscript.test.ts`):
 * "möte" is in line 22 (3:56, the first section), in "Mötet" in line 45 (9:42, the second) and in
 * line 50 (10:41, the third, timed word by word); "mote" is only in "remote", in line 43 (9:20).
 */
const FIND_QUERY = "möte";
const FIND_UPPER = "MÖTE";
const FIND_BARE = "mote";
/** The text a mark shows for "möte" and "MÖTE" (the line's own letters: "Möte" inside "Mötet"), and for "mote". */
const FIND_TEXTS = ["möte", "Möte"];
const FIND_BARE_TEXTS = ["mote"];
const FIND_LINES = [21, 44, 49];
const FIND_BARE_LINES = [42];
const FIND_BUTTONS = ["Previous match", "Next match", "Close find"];
/** Claim 10 plays line 50, "Perfekt, då ses vi nästa möte…" (10:41, about 5 s of words), at this speed, so it is still playing when Find closes. */
const FIND_PLAYING = 49;
const FIND_RATE = "0.75";
/** How soon after Find closes claim 10 expects one of the playing line's words lit again. */
const RELIGHT_MS = 500;
/**
 * Claim 15's long meeting (`injectLongTranscript`): this many rows in place of note 106's own,
 * 5 s apart from 0 s, so they reach 7,500 s, which `blockSecondsFor` cuts into 600 s sections --
 * the column draws a page at a time (`transcriptWindows`: at most 128 lines). The first page
 * holds lines 1 to 128 in two sections, "0:00 – 10:00" (120 lines) and the first 8 of
 * "10:00 – 20:00". The recording is still the 690 s one, so only the first 138 lines can play.
 */
const LONG_ROWS = 1500;
const LONG_PAGE_LINES = 128;
const LONG_PAGE_SECTIONS = 2;
const LONG_PAGE_LABEL = `Lines 1–${LONG_PAGE_LINES} of ${LONG_ROWS}`;
/**
 * Claim 15 presses line 61 (300 s), timed word by word, so the word loop runs too. From the top
 * of the column the press brings it to the foot of the visible band, so the next line (305 s)
 * starts below the band and Follow has to scroll to it inside the watched window.
 */
const LONG_LINE = 60;
const LONG_RATE = "2";
/** How long claim 15 watches for long tasks while the long meeting plays. */
const LONG_WATCH_MS = 6000;
/** The longest a task may run while it plays: the Long Tasks API reports tasks over 50 ms; one over 100 ms is a visible stall. */
const LONG_TASK_LIMIT = 100;
/** The task claim 15 runs on purpose after the window, which its observer must report, so a window with none is believed. */
const LONG_CONTROL_MS = 120;
/** How many one-timeupdate render counts claim 15 takes at most, looking for one within a line and one across a line change. */
const RENDER_SAMPLES = 20;

/** Counts `play()` from before the app's own code runs (as `transcript-search.mjs` does). */
const COUNT_PLAYS = `(() => {
  window.__plays = 0;
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function (...args) { window.__plays += 1; return play.apply(this, args); };
})();`;

const noteOpen = `(() => { const input = document.querySelector('.note-detail textarea[aria-label="Title"]'); return Boolean(input) && !input.disabled && input.value === ${JSON.stringify(TITLE)}; })()`;
const near = (value, expected, tolerance) => typeof value === "number" && Math.abs(value - expected) <= tolerance;
const round = (value) => (typeof value === "number" ? Math.round(value * 100) / 100 : value);
const noPlayingLine = "!document.querySelector('.note-detail .transcript-rows li[aria-current=\"true\"]')";

/** A fresh load at `size` on Notes with note 106 opened from the library; `stub` runs before it opens. */
async function loadNote(cdp, size, stub = null) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { ...size, deviceScaleFactor: 1, mobile: false });
  await reload(cdp);
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  if (stub) await stub();
  await cdp.evaluate(snippets.clickText(NAV_PILL, "Notes"));
  await waitFor(cdp, "Boolean(document.querySelector('.list-panel .notes-entry'))", "the Notes library");
  await cdp.evaluate(snippets.openNotesEntry(TITLE));
  await waitFor(cdp, noteOpen, `note "${TITLE}" to open`);
}

/** A fresh load at 1440x900 with note 106 open, its transcript in the column and its recording's length known. */
async function openNote(cdp) {
  await loadNote(cdp, WIDE);
  await waitFor(
    cdp,
    `Boolean(document.querySelector('.note-side .transcript-rows li')) && (document.querySelector(${JSON.stringify(`${CARD} audio`)})?.readyState ?? 0) >= 1`,
    "the transcript column and the recording's metadata",
  );
  // The player renders its ticks once `loadedmetadata` has given it the length.
  await delay(250);
}

/** Draws the page in `scheme`: the emulated media feature, and `data-theme` to match. */
async function useScheme(cdp, scheme) {
  await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
  const drawn = await cdp.evaluate(snippets.markColorScheme(scheme));
  await delay(100);
  return drawn;
}

/** A real pointer press at the centre of the first `selector` reading `text` (any, for null), which must be on screen. */
async function pressAt(cdp, selector, text = null) {
  const point = await cdp.evaluate(snippets.centerOfText(selector, text));
  await pressPoint(cdp, point, selector);
}

/** A real pointer press at `point`, which must be on screen. */
async function pressPoint(cdp, point, what) {
  const size = await cdp.evaluate("({ width: innerWidth, height: innerHeight })");
  if (point.x < 0 || point.y < 0 || point.x > size.width || point.y > size.height) {
    throw new Error(`${what} is off screen at ${JSON.stringify(point)}`);
  }
  await press(cdp, point);
}

/** A real pointer move to `point`, with no press. */
async function hover(cdp, point) {
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: point.x, y: point.y });
  await delay(150);
}

/** A real key press of `name` (one of `KEY_CODES`), with CDP's `modifiers`, then `settle` ms. */
async function key(cdp, name, { modifiers = 0, settle = 150 } = {}) {
  const base = { key: name, code: name, windowsVirtualKeyCode: KEY_CODES[name], modifiers };
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", ...base });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  await delay(settle);
}

/** A real key press: Escape. */
async function escape(cdp) {
  await key(cdp, "Escape");
}

/** Real key presses that type `text` into whatever has focus, a character at a time, as a keyboard does. */
async function typeKeys(cdp, text, settle = 40) {
  for (const character of text) {
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: character, text: character, unmodifiedText: character });
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: character });
    await delay(settle);
  }
}

/** Real Backspaces, `count` of them, into whatever has focus. */
async function backspaces(cdp, count) {
  for (let at = 0; at < count; at += 1) await key(cdp, "Backspace", { settle: 40 });
}

/** Whether the open find bar's count shows `shown`, for a wait: the field's query is searched a moment after it is typed. */
const findShows = (shown) => `(${snippets.findBarState()}).shown === ${JSON.stringify(shown)}`;

/**
 * Whether the open find bar has searched `query` itself, for a wait after typing it: the field
 * reads `query`, the count shows `shown` (a string, or a RegExp the count must match) and every
 * mark's text is one of `texts`. A letter typed before the last can meet the count alone -- in
 * note 106 "möt" finds the same three lines as "möte", and "mot" the same one as "mote" -- and the
 * query is searched a moment after it is typed (`useDeferredValue`), so the marks are what show
 * which query was searched.
 */
const findSettledOn = (query, shown, texts) => `(() => {
  const bar = ${snippets.findBarState()};
  const marks = [...document.querySelectorAll('.note-detail .transcript mark.transcript-match')].map((mark) => mark.textContent);
  return bar.input?.value === ${JSON.stringify(query)}
    && ${shown instanceof RegExp ? `${shown}.test(bar.shown ?? '')` : `bar.shown === ${JSON.stringify(shown)}`}
    && marks.length > 0 && marks.every((text) => ${JSON.stringify(texts)}.includes(text));
})()`;

/** Whether every mark a `findMarksState` read holds reads one of `texts`. */
const marksRead = (state, texts) => state.marks.length > 0 && state.marks.every((mark) => texts.includes(mark.text));

/** The lines a `findMarksState` read has marks in, each once, in order. */
const markLines = (state) => [...new Set(state.marks.map((mark) => mark.line))];

/** A real wheel at `point`, `deltaY` pixels (negative scrolls up), after moving the pointer there. */
async function wheel(cdp, point, deltaY) {
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: point.x, y: point.y });
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseWheel", x: point.x, y: point.y, deltaX: 0, deltaY });
}

/** A real drag with the left button held, from `from` to `to` in `steps` moves, as a person selects text. */
async function drag(cdp, from, to, steps = 8) {
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: from.x, y: from.y });
  await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: from.x, y: from.y, button: "left", buttons: 1, clickCount: 1 });
  for (let step = 1; step <= steps; step += 1) {
    const x = from.x + ((to.x - from.x) * step) / steps;
    const y = from.y + ((to.y - from.y) * step) / steps;
    await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "left", buttons: 1 });
    await delay(16);
  }
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: to.x, y: to.y, button: "left", buttons: 0, clickCount: 1 });
  await delay(150);
}

/**
 * `scroller`'s `scrollTop` once it has held still for three reads 100 ms apart -- a smooth scroll
 * or a wheel's animation having ended -- or the last read after `timeout`.
 */
async function scrollSettled(cdp, scroller, timeout = 3_000) {
  const until = Date.now() + timeout;
  let last = null;
  let still = 0;
  while (Date.now() < until) {
    const now = await cdp.evaluate(`document.querySelector(${JSON.stringify(scroller)})?.scrollTop ?? null`);
    if (last !== null && now !== null && Math.abs(now - last) < 0.5) {
      still += 1;
      if (still >= 3) return now;
    } else {
      still = 0;
    }
    last = now;
    await delay(100);
  }
  return last;
}

/** One line `watchPlayingLines` recorded, judged against the visible band of claim 5: under the head's bottom, over the card's top. */
function bandLine(change) {
  const at = change.settled;
  return {
    index: change.index,
    scrollTopAtStart: round(change.scrollTop),
    scrollTop: round(at.scrollTop),
    top: round(at.top),
    bottom: round(at.bottom),
    headBottom: round(at.headBottom),
    cardTop: round(at.cardTop),
    current: at.current,
    follow: at.follow,
    inBand: at.drawn && at.headBottom !== null && at.top >= at.headBottom - 0.5 && at.bottom <= at.cardTop + 0.5,
  };
}

/**
 * Types `query` into the title bar's search and chooses the result for `title`, as
 * `transcript-search.mjs` does: the hit selects that note's transcript row and shows it (KNEG-406).
 */
async function chooseSearchHit(cdp, query, title) {
  await cdp.evaluate("(() => { const field = document.querySelector('.titlebar-search input'); field.focus(); field.select(); return true; })()");
  await cdp.send("Input.insertText", { text: query });
  await waitFor(cdp, "document.querySelectorAll('#titlebar-search-results [role=option]').length > 0", `results for ${query}`);
  const chosen = await cdp.evaluate(`(() => {
    const item = [...document.querySelectorAll('#titlebar-search-results [role=option]')].find((element) => element.textContent.includes(${JSON.stringify(title)}));
    item?.click();
    return Boolean(item);
  })()`);
  if (!chosen) throw new Error(`No search result for ${title}`);
}

/** The open note's recording, wherever its one player is drawn, is playing. */
const notePlaying = "(() => { const audio = document.querySelector('.note-detail audio'); return Boolean(audio) && !audio.paused; })()";

/** The time as the card's clock and the selection's label write it, m:ss (`lib/clock.ts`). */
const clock = (seconds) => `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;

/** Whether the card's recording is playing. */
const playingNow = `(() => { const audio = document.querySelector(${JSON.stringify(`${CARD} audio`)}); return Boolean(audio) && !audio.paused && audio.readyState >= 3; })()`;

/**
 * From a real press on the column's label, real Tabs (at most `TAB_LIMIT`) into the transcript and
 * out of it: every place focus landed, whether it entered and left, and the lines it landed on.
 */
async function tabThrough(cdp) {
  await pressAt(cdp, ".note-side .transcript-head .transcript-label");
  const walk = [];
  let entered = false;
  let left = false;
  for (let step = 0; step < TAB_LIMIT; step += 1) {
    await key(cdp, "Tab", { settle: 30 });
    const place = await cdp.evaluate(snippets.focusPlace());
    walk.push(place);
    if (place.inTranscript) entered = true;
    else if (entered) { left = true; break; }
  }
  return { walk, entered, left, lines: walk.filter((place) => place.line >= 0).map((place) => place.line) };
}

/** Moves focus to transcript line `index` from the page, as a step before a real key press. */
const focusLine = (index) => `(() => { const line = document.querySelectorAll('.note-detail .transcript .transcript-rows li')[${index}]; line?.focus(); return document.activeElement === line; })()`;

/** A real press in line `index`'s left padding (`linePadPoint`), which must land on the line itself and on screen. */
async function pressLine(cdp, index, modifiers = 0) {
  const point = await cdp.evaluate(snippets.linePadPoint(index));
  if (!point.onLine) throw new Error(`line ${index + 1}'s left padding is not the line at ${JSON.stringify(point)}`);
  const size = await cdp.evaluate("({ width: innerWidth, height: innerHeight })");
  if (point.x < 0 || point.y < 0 || point.x > size.width || point.y > size.height) {
    throw new Error(`line ${index + 1} is off screen at ${JSON.stringify(point)}`);
  }
  await press(cdp, point, { modifiers });
  return point;
}

/**
 * Runs `act` -- a press or a key that should play from somewhere -- and says what it did: how
 * many `play()` calls it made, where the recording landed once it played (`watchLanding`), and
 * the lines afterwards.
 */
async function played(cdp, act) {
  const before = await cdp.evaluate("window.__plays ?? null");
  await cdp.evaluate(snippets.watchLanding(CARD));
  await act();
  const landed = await waited(cdp, "(window.__landing?.playingAt ?? null) !== null", "the recording to play", 5_000);
  const landing = await cdp.evaluate(snippets.landingRecord());
  const after = await cdp.evaluate("window.__plays ?? null");
  return {
    landed,
    seeked: round(landing?.seeked ?? null),
    playingAt: round(landing?.playingAt ?? null),
    plays: typeof before === "number" && typeof after === "number" ? after - before : null,
    lines: await cdp.evaluate(snippets.lineModelState()),
  };
}

/** A zoomed screenshot of the card in `CARD`, `name`d, at 3x. */
async function cardShot(cdp, out, name) {
  const card = await cdp.evaluate(`(() => { const rect = document.querySelector(${JSON.stringify(CARD)}).getBoundingClientRect(); return { left: rect.left, top: rect.top, width: rect.width, height: rect.height }; })()`);
  await cdp.screenshot(resolve(out, name), { clip: { x: card.left - INSET, y: card.top - INSET, width: card.width + 2 * INSET, height: card.height + 2 * INSET }, scale: 3 });
  return name;
}

/** Pauses whatever plays in the card and waits for no line to be the playing one. */
async function stopPlaying(cdp) {
  await cdp.evaluate(`document.querySelector(${JSON.stringify(`${CARD} audio`)})?.pause()`);
  await waitFor(cdp, noPlayingLine, "no line to be playing", 3_000);
}

/** A fresh load at 1000x720 with note 106 open on its Transcript tab, opened with a real press. */
async function openNarrowTranscript(cdp) {
  await loadNote(cdp, NARROW);
  await pressAt(cdp, ".note-detail [role=\"tab\"]", "Transcript");
  await waitFor(
    cdp,
    "Boolean(document.querySelector('.note-detail [role=\"tabpanel\"]:not([hidden]) .transcript-rows li'))",
    "the Transcript tab's lines",
  );
}

/** The recording in the card once any seek has ended. */
async function settledTime(cdp) {
  await waitFor(cdp, `!${snippets.recordingAt(CARD)}.seeking`, "the seek to end", 3_000);
  return cdp.evaluate(snippets.recordingAt(CARD));
}

/** One scheme's card, judged: the expected tick centres beside the measured ones, and what failed. */
function judgeCard(state) {
  const range = state.range;
  const expectedMarks = range ? SECTION_STARTS.map((start) => round(range.left + 5 + (range.width - 10) * (start / DURATION))) : null;
  const playCentre = state.play ? state.play.top + state.play.height / 2 : null;
  const rowCentre = state.controls ? state.controls.top + state.controls.height / 2 : null;
  const parts = {
    inset: near(state.inset.left, INSET, INSET_TOLERANCE) && near(state.inset.right, INSET, INSET_TOLERANCE) && near(state.inset.bottom, INSET, INSET_TOLERANCE),
    border: state.borderWidths.every((width) => width === "0px"),
    radius: state.radii.every((radius) => radius === CARD_RADIUS),
    background: state.fill === CARD_FILL,
    play: state.play !== null && near(state.play.width, PLAY_SIZE, 0.5) && near(state.play.height, PLAY_SIZE, 0.5),
    playCentred: near(playCentre, rowCentre ?? Number.NaN, 0.5),
    skips: state.back && state.forward,
    clock: CLOCK.test(state.clock ?? ""),
    select: state.selects === 1,
    duration: near(state.duration, DURATION, 0.5),
    marks: expectedMarks !== null && state.marks.length === SECTION_STARTS.length
      && state.marks.every((mark, at) => near(mark.centre, expectedMarks[at], MARK_TOLERANCE)),
  };
  return {
    expectedMarks,
    playCentre: round(playCentre),
    rowCentre: round(rowCentre),
    failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
    matches: Object.values(parts).every(Boolean),
  };
}

/** Waits as `waitFor` does, but answers whether the wait held rather than throwing, so a claim keeps what it measured. */
async function waited(cdp, expression, description, timeout) {
  try {
    await waitFor(cdp, expression, description, timeout);
    return true;
  } catch {
    return false;
  }
}

/** What claim 1 needs of one scheme's column, judged part by part. */
function judgeColumn(state) {
  const head = state.head;
  const parts = {
    sticky: head !== null && head.position === "sticky" && head.top === "0px",
    heading: head !== null && head.headings.length === 1 && head.headings[0].text === "transcript",
    find: head !== null && head.buttons.length === 1 && head.buttons[0].label === "Find in transcript" && head.buttons[0].disabled === false,
    sections: state.toggles.length === SECTIONS.length && state.toggles.every((toggle, at) => toggle.expanded === "true"
      && toggle.title === SECTIONS[at].title && toggle.count === `${SECTIONS[at].lines} lines`),
    turns: state.markers.length === TURNS,
    lines: state.lines === LINES,
    noRowPlays: state.rowPlays === 0,
    weight: state.heavy.length === 0,
  };
  return { failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name), matches: Object.values(parts).every(Boolean) };
}

const SETUP_NOTE = "Each check starts from a fresh load at 1440x900 on Notes with fixture note 106 opened from the library, its transcript in the side column and its 690 s recording's metadata loaded, and measures in both schemes (prefers-color-scheme emulated over CDP, data-theme set to match). Presses are real CDP pointer presses.";

// Run the same measurement with and without motion. In a narrow window
// the player begins reserving space only when the Transcript tab mounts.
export async function measureSearchHit(cdp, out, reduced) {
  if (reduced) {
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: COUNT_PLAYS });
    // The mini player starts hidden and ResizeObserver can report its new
    // height after the first reveal. Exercise that ordering on every runner.
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: `(() => {
      const Observer = window.ResizeObserver;
      window.ResizeObserver = class extends Observer {
        constructor(callback) {
          super((entries, observer) => {
            if (!entries.some(entry => entry.target.matches(".note-mini-player") && entry.contentRect.height > 0)) {
              callback(entries, observer);
              return;
            }
            window.__deferredPlayer = true;
            requestAnimationFrame(() => requestAnimationFrame(() => callback(entries, observer)));
          });
        }
      };
    })()` });
  }
  const schemes = {};
  const screenshots = [];
  for (const scheme of SCHEMES) {
    await cdp.send("Emulation.setEmulatedMedia", { features: [
      { name: "prefers-color-scheme", value: scheme },
      { name: "prefers-reduced-motion", value: reduced ? "reduce" : "no-preference" },
    ] });
    await loadNote(cdp, NARROW);
    const drawn = await cdp.evaluate(snippets.markColorScheme(scheme));
    await waitFor(cdp, "(document.querySelector('.note-detail audio')?.readyState ?? 0) >= 1", "the recording's metadata");
    await cdp.evaluate(snippets.pauseRecordingAt(MINI, HIT_FROM));
    await waitFor(cdp, `(() => { const at = ${snippets.recordingAt(MINI)}; return at.paused && !at.seeking && Math.abs(at.time - ${HIT_FROM}) < 0.01; })()`, `the recording paused at ${HIT_FROM} s`);
    await delay(300);
    const playsBefore = await cdp.evaluate("window.__plays ?? null");
    await chooseSearchHit(cdp, HIT_QUERY, TITLE);
    await waited(cdp, "document.querySelector('.note-detail [role=\"tab\"][aria-selected=\"true\"]')?.textContent.trim() === 'Transcript'", "the Transcript tab", 5_000);
    // Past the two frames the transcript waits on coming on screen, and any scroll after them.
    await delay(600);
    await scrollSettled(cdp, ".notes-main");
    const tab = await cdp.evaluate("document.querySelector('.note-detail [role=\"tab\"][aria-selected=\"true\"]')?.textContent.trim() ?? null");
    const lines = await cdp.evaluate(snippets.lineModelState());
    const row = await cdp.evaluate(snippets.lineBandState(".notes-main", HIT_ROW));
    const follow = await cdp.evaluate(snippets.followChipState(MINI));
    const plays = (await cdp.evaluate("window.__plays ?? null")) - playsBefore;
    const shot = `17-search-hit-${scheme}-1000x720.png`;
    await cdp.screenshot(resolve(out, shot));
    screenshots.push(shot);
    const parts = {
      onTranscript: tab === "Transcript",
      selected: JSON.stringify(lines.selected) === JSON.stringify([HIT_ROW]),
      inView: row.inBand,
      followOn: follow.pressed === "true",
      noPlay: playsBefore !== null && plays === 0,
      playerMeasured: !reduced || await cdp.evaluate("window.__deferredPlayer === true"),
    };
    schemes[scheme] = {
      drawn,
      tab,
      selected: lines.selected,
      row: { ...row, top: round(row.top), bottom: round(row.bottom), offset: round(row.offset), band: { top: round(row.band.top), bottom: round(row.band.bottom) } },
      follow: follow.pressed,
      plays,
      failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
      matches: Object.values(parts).every(Boolean),
    };
  }
  return {
    measured: { schemes },
    matches: SCHEMES.every((scheme) => schemes[scheme].matches),
    screenshots,
  };
}

export async function runTranscriptColumn(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  let browser;
  let cdp;
  try {
    browser = await launchEdge({ ...options, out, extraArgs: EDGE_ARGS });
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: COUNT_PLAYS });
    const report = createReport({
      url: options.url,
      edgeVersion: browser.version.Browser ?? browser.version,
      edgeArgs: EDGE_ARGS,
      fixtureBannerRemoved: true,
      timestamp: new Date().toISOString(),
      measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window",
    });

    /** Runs one check; a step that throws is the check measured false, with the card as it was. */
    const check = async ({ id, claim, expectation }, run) => {
      try {
        const result = await run();
        addCheck(report, { id, claim, expectation, note: SETUP_NOTE, ...result });
      } catch (error) {
        let card = null;
        try { card = await cdp.evaluate(snippets.playerCardState()); } catch { /* no card to read */ }
        addCheck(report, { id, claim, expectation, measured: { failedAt: error.message, card }, matches: false, note: SETUP_NOTE });
      } finally {
        await cdp.send("Emulation.setEmulatedMedia", { features: [] }).catch(() => undefined);
      }
    };

    // 1. A plain sticky header, then sections and turns.
    await check({
      id: "1",
      claim: "The column has a plain header and is grouped into sections and turns.",
      expectation: [
        "in each scheme: .transcript-head is position: sticky at top 0px and holds exactly one heading, reading \"transcript\",",
        "and exactly one button, aria-label \"Find in transcript\", enabled; exactly",
        `${SECTIONS.length} button.transcript-section-toggle, each aria-expanded="true", titled ${SECTIONS.map((section) => `"${section.title}"`).join(", ")}`,
        `and counting ${SECTIONS.map((section) => `"${section.lines} lines"`).join(", ")} (transcriptSections(longTranscriptRows()));`,
        `${TURNS} .transcript-turn-head; ${LINES} lines; no .transcript-play`,
        "(a per-line Play button) anywhere in .note-side; over .note-side .transcript",
        "and every element in it except controls (button, input, select, textarea, mark, .transcript-word), no computed font-weight above 400",
      ].join(" "),
    }, async () => {
      await openNote(cdp);
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        const state = await cdp.evaluate(snippets.transcriptColumnState());
        schemes[scheme] = { drawn, ...judgeColumn(state), state };
        const shot = `01-column-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 2. The player is a card floating in the column.
    await check({
      id: "2",
      claim: "The player in the transcript column is a solid card at the column's foot.",
      expectation: [
        `in each scheme: .note-side-player flush (±${INSET_TOLERANCE}) with .note-side's left, right and bottom edges,`,
        `no border, a ${CARD_RADIUS} radius`,
        `on all four corners and a solid ${CARD_FILL} fill; inside it a ${PLAY_SIZE}x${PLAY_SIZE} button[aria-label="Play"] whose centre is`,
        "within 0.5px of its .recording-controls row's, button[aria-label=\"Back 15 seconds\"] and button[aria-label=\"Forward 15 seconds\"],",
        "a .recording-clock reading m:ss / m:ss, exactly one select, and exactly 2 .recording-mark whose centres sit within",
        `${MARK_TOLERANCE}px of 5px + (range width - 10px) x 300/690 and x 600/690 from the range input's left; the recording ${DURATION}s long;`,
        "a button.follow-chip reading \"Follow\", aria-pressed=\"true\" (on by default), its computed background the resolved --mint;",
        "the two schemes resolve different --bg. Then, paused at 100 s, Forward 15 seconds lands on 115 and Back 15 seconds on 100 (±0.1 s)",
      ].join(" "),
    }, async () => {
      await openNote(cdp);
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        const state = await cdp.evaluate(snippets.playerCardState());
        const judged = judgeCard(state);
        const follow = await cdp.evaluate(snippets.followChipState(CARD));
        const followOn = follow.present && follow.text === "Follow" && follow.pressed === "true" && follow.drawn?.background === follow.mint;
        if (!followOn) judged.failed.push("follow");
        judged.matches = judged.matches && followOn;
        schemes[scheme] = { drawn, ...judged, follow, state };
        const shot = `02-card-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        const zoom = `02-card-${scheme}-zoom.png`;
        const { left, top, width, height } = state.card;
        await cdp.screenshot(resolve(out, zoom), { clip: { x: left - INSET, y: top - INSET, width: width + 2 * INSET, height: height + 2 * INSET }, scale: 3 });
        screenshots.push(shot, zoom);
      }
      const card = schemes.dark.state;
      let skip = null;
      if (card.back && card.forward) {
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, SKIP_FROM));
        await waitFor(cdp, `(() => { const at = ${snippets.recordingAt(CARD)}; return at.paused && !at.seeking && Math.abs(at.time - ${SKIP_FROM}) < 0.01; })()`, `the recording paused at ${SKIP_FROM} s`);
        await pressAt(cdp, `${CARD} button[aria-label="Forward 15 seconds"]`);
        const forward = await settledTime(cdp);
        await pressAt(cdp, `${CARD} button[aria-label="Back 15 seconds"]`);
        const back = await settledTime(cdp);
        skip = { forward: { time: round(forward.time), paused: forward.paused }, back: { time: round(back.time), paused: back.paused } };
      }
      const skipped = skip !== null && near(skip.forward.time, SKIP_FROM + 15, SKIP_TOLERANCE) && near(skip.back.time, SKIP_FROM, SKIP_TOLERANCE)
        && skip.forward.paused && skip.back.paused;
      const schemesDiffer = schemes.dark.state.resolved.bg !== schemes.light.state.resolved.bg;
      return {
        measured: { schemes, schemesDiffer, skip },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches) && schemesDiffer && skipped,
        screenshots,
      };
    });

    // 3. Scrolled to its end, the transcript's last line clears the card; and so does a line the
    // column scrolls into view because it started playing.
    await check({
      id: "3",
      claim: "The last transcript line is never hidden behind the card, and nor is the line the column scrolls to as it plays.",
      expectation: [
        "in each scheme, with .note-side-body scrolled to its end (scrollTop within 1px of its maximum): the last .transcript-rows li's bottom",
        `edge is at or above the card's top edge. Then, scrolled back to the top, the recording paused at ${PLAY_FROM} s and the card's`,
        "Play pressed: the line marked aria-current, which the column scrolled to (scrollTop above 0), has its bottom edge at or",
        "above the card's top edge and its top edge at or below the bottom of the column's .transcript-head (the scroller's top",
        "when there is no head)",
      ].join(" "),
    }, async () => {
      await openNote(cdp);
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        const scrolled = await cdp.evaluate(snippets.scrollSideToEnd());
        await delay(200);
        const state = await cdp.evaluate(snippets.lastLineState());
        const atEnd = near(state.scrollTop, state.maxScroll, 1) && state.maxScroll > 0;
        const floats = state.cardTop < state.scroller.bottom;
        const clear = state.lastBottom <= state.cardTop;
        const shot = `03-end-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);

        // The line playing, scrolled to by the column itself (`TranscriptPanel`'s active-line scroll).
        const scrolledFrom = await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTop`);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, PLAY_FROM));
        await settledTime(cdp);
        // The setup scroll releases Follow (KNEG-454), a moment after it: wait for that before restoring it.
        // In the second scheme the column is already at its end, so the scroll to the end moves nothing and this scroll is the first to release Follow.
        if (scrolledFrom > 1) await waited(cdp, `document.querySelector(${JSON.stringify(`${CARD} .follow-chip`)})?.getAttribute('aria-pressed') === 'false'`, "the setup scroll to release Follow", 2_000);
        if ((await cdp.evaluate(snippets.followChipState(CARD))).pressed !== "true") await pressAt(cdp, `${CARD} .follow-chip`);
        await pressAt(cdp, `${CARD} button[aria-label="Play"]`);
        const started = await waited(cdp, "Boolean(document.querySelector('.note-side .transcript-rows li[aria-current=\"true\"]'))", "a line to play", 5_000);
        await delay(700);
        const line = await cdp.evaluate(snippets.playingLineState());
        const playShot = `03-playing-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, playShot));
        screenshots.push(playShot);
        await stopPlaying(cdp);
        const playing = {
          started,
          ...line,
          top: round(line.top),
          bottom: round(line.bottom),
          clearTop: round(line.clearTop),
          cardTop: round(line.cardTop),
          gapToCard: line.bottom === null ? null : round(line.cardTop - line.bottom),
          scrolledTo: line.scrollTop > 0,
          aboveCard: line.bottom !== null && line.bottom <= line.cardTop,
          belowHead: line.top !== null && line.top >= line.clearTop,
        };
        playing.matches = started && playing.scrolledTo && playing.aboveCard && playing.belowHead;
        schemes[scheme] = {
          drawn,
          scrolled,
          ...state,
          lastBottom: round(state.lastBottom),
          cardTop: round(state.cardTop),
          gap: round(state.cardTop - state.lastBottom),
          atEnd,
          floats,
          clear,
          playing,
          matches: atEnd && clear && playing.matches,
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 4. A press on a line plays from its start, selects it alone, and names its speaker on the card.
    await check({
      id: "4",
      claim: "Clicking a line plays from its start.",
      expectation: [
        `in each scheme, from a fresh load with nothing played: a real press in line ${CLICK_LINE + 1}'s left padding (linePadPoint: on the line`,
        `itself, not a word) makes exactly 1 play() call; once the recording plays (the first animation frame playing after its seek) it is`,
        `within ${LANDING_TOLERANCE}s of the line's start; that line is the only aria-selected="true" line; and the card's .player-header`,
        `names "${CLICK_SPEAKER}", the line's speaker, beside its 6x6px marker in the resolved --band. Pressed again about 1s later: exactly 1`,
        `more play() call, the recording back within ${LANDING_TOLERANCE}s of the line's start and playing, and that line still the only one selected.`,
        "Then, paused, a real drag inside that line's text (the left button pressed 2px into its first line box, moved up to 160px along it",
        "and released, lineTextDrag) leaves a text selection that reaches the line and makes no play() call",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        const rows = await cdp.evaluate(snippets.noteTranscriptRows(NOTE_ID));
        const start = rows[CLICK_LINE].startSeconds;
        const first = await played(cdp, () => pressLine(cdp, CLICK_LINE));
        const header = await cdp.evaluate(snippets.cardHeaderState(CARD));
        const shot = `04-click-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot, await cardShot(cdp, out, `04-card-speaker-${scheme}-zoom.png`));
        await delay(1000);
        const second = await played(cdp, () => pressLine(cdp, CLICK_LINE));
        await stopPlaying(cdp);
        // Selecting a quote to copy it is not asking to listen (KNEG-448, Task 7's review).
        const playsBeforeDrag = await cdp.evaluate("window.__plays ?? null");
        const across = await cdp.evaluate(snippets.lineTextDrag(CLICK_LINE));
        await drag(cdp, across.from, across.to);
        const selectedText = await cdp.evaluate(snippets.textSelectionState());
        const dragPlays = (await cdp.evaluate("window.__plays ?? null")) - playsBeforeDrag;
        await delay(300);
        await cdp.evaluate("(() => { document.querySelector('.note-side .note-side-player audio')?.pause(); getSelection()?.removeAllRanges(); return true; })()");
        const only = (lines) => JSON.stringify(lines.selected) === JSON.stringify([CLICK_LINE]);
        const parts = {
          onePlay: first.plays === 1,
          landed: first.landed && near(first.playingAt, start, LANDING_TOLERANCE),
          onlySelected: only(first.lines),
          speaker: header.speaker === CLICK_SPEAKER,
          marker: header.marker !== null && near(header.marker.width, MARKER, 0.01) && near(header.marker.height, MARKER, 0.01) && header.marker.fill === "rgb(255, 255, 255)",
          againPlays: second.plays === 1,
          againLanded: second.landed && near(second.playingAt, start, LANDING_TOLERANCE),
          stillSelected: only(second.lines),
          dragOnText: across.onText,
          dragSelected: !selectedText.collapsed && selectedText.text.length > 0 && selectedText.lines.includes(CLICK_LINE),
          dragNoPlay: dragPlays === 0,
        };
        schemes[scheme] = {
          drawn,
          start,
          first,
          header,
          second,
          drag: { from: across.from, to: across.to, onText: across.onText, selected: selectedText, plays: dragPlays },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 5. While Follow is on, each line that starts playing is in view.
    await check({
      id: "5",
      claim: "Following keeps the playing line in view.",
      expectation: [
        `in each scheme, from a fresh load, at ${FOLLOW_RATE}x: a real press in line ${FOLLOW_LINE + 1}'s left padding (4:35, brought to the foot of the band by`,
        `linePadPoint) plays it, and then, for it and each of the next ${FOLLOW_CHANGES} lines to become aria-current="true" (watchPlayingLines, read`,
        `${SETTLE_MS} ms after each starts): the line is drawn, its top at or below the bottom of the column's .transcript-head and its bottom at or`,
        "above the card's top (±0.5px), and the card's button.follow-chip is aria-pressed=\"true\". The column scrolled for at least one of the",
        "new lines (its settled scrollTop differs from the line before's), so the lines did not start in view",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, FOLLOW_RATE));
        const first = await played(cdp, () => pressLine(cdp, FOLLOW_LINE));
        await cdp.evaluate(snippets.watchPlayingLines(SIDE_BODY, CARD, SETTLE_MS));
        const crossed = await waited(
          cdp,
          `(window.__playingLines?.changes ?? []).filter((change) => change.settled !== null).length >= ${FOLLOW_CHANGES + 1}`,
          `${FOLLOW_CHANGES} line changes`,
          30_000,
        );
        const record = await cdp.evaluate(snippets.playingLinesRecord(true));
        const shot = `05-following-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        await stopPlaying(cdp);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        const lines = (record?.changes ?? []).filter((change) => change.settled !== null).map(bandLine);
        const fresh = lines.slice(1);
        const parts = {
          started: first.landed && first.plays === 1,
          crossed: crossed && fresh.length >= FOLLOW_CHANGES,
          inBand: lines.length > 0 && lines.every((line) => line.inBand),
          followOn: lines.length > 0 && lines.every((line) => line.follow === "true"),
          // Against the line before's settled place: when a scroll starts, in the same commit or
          // the next frame, is not what this claims.
          moved: fresh.some((line, at) => Math.abs(line.scrollTop - lines[at].scrollTop) > 1),
        };
        schemes[scheme] = {
          drawn,
          first: { plays: first.plays, landed: first.landed, playingAt: first.playingAt },
          lines,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 6. A wheel lets go of the playing line; pressing Follow brings it back; PageDown lets go too.
    await check({
      id: "6",
      claim: "Scrolling turns Follow off; pressing Follow brings the line back.",
      expectation: [
        `in each scheme, from a fresh load, at ${FOLLOW_RATE}x: line ${FOLLOW_LINE + 1} pressed in its padding (it plays), then, while it plays, a real`,
        `mouseWheel of ${WHEEL}px up (Input.dispatchMouseEvent, deltaY -${WHEEL}) over .note-side-body: the column scrolls up and the card's`,
        "button.follow-chip goes to aria-pressed=\"false\"; at the next line to start playing, scrollTop is where the wheel left it (±1px), as",
        `the line starts and ${SETTLE_MS} ms later. Then, at 1x, a real press on the chip: it is aria-pressed="true" and, once the column has`,
        `stopped scrolling, the playing line's centre is within ±${CENTRE_TOLERANCE}px of the visible band's (followBandState: the scroller inside its`,
        "border, less the sticky head's height at the top and --player-h + 24px at the bottom). Then a real press on the column's label",
        "(not a control), focus moved to <body> and a real PageDown: the chip goes to aria-pressed=\"false\". Then the chip pressed on",
        "again, a real press in the note column's left margin (blankPoint: on no control) and, with focus on <body>, a real PageDown,",
        "which scrolls the note rather than the transcript: the chip stays aria-pressed=\"true\"",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, FOLLOW_RATE));
        const first = await played(cdp, () => pressLine(cdp, FOLLOW_LINE));
        // Let the press's own reveal settle before measuring this separate wheel gesture.
        await delay(600);
        const before = await scrollSettled(cdp, SIDE_BODY);
        const point = await cdp.evaluate(snippets.scrollerPoint(SIDE_BODY));
        await wheel(cdp, point, -WHEEL);
        const afterWheel = await scrollSettled(cdp, SIDE_BODY);
        const released = await cdp.evaluate(snippets.followChipState(CARD));
        const playingThen = (await cdp.evaluate(snippets.lineModelState())).playing[0] ?? null;
        await cdp.evaluate(snippets.watchPlayingLines(SIDE_BODY, CARD, SETTLE_MS));
        const changed = await waited(
          cdp,
          `(window.__playingLines?.changes ?? []).some((change) => change.index !== ${JSON.stringify(playingThen)} && change.settled !== null)`,
          "the next line to play",
          20_000,
        );
        const record = await cdp.evaluate(snippets.playingLinesRecord(true));
        const next = (record?.changes ?? []).find((change) => change.index !== playingThen && change.settled !== null) ?? null;
        const offShot = `06-let-go-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, offShot));
        screenshots.push(offShot, await cardShot(cdp, out, `06-card-follow-off-${scheme}-zoom.png`));
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        const chip = await cdp.evaluate(snippets.followChipState(CARD));
        let pressedAgain = null;
        let centred = null;
        if (chip.point !== null) {
          await pressPoint(cdp, chip.point, "the Follow chip");
          pressedAgain = await cdp.evaluate(snippets.followChipState(CARD));
          await delay(150);
          await scrollSettled(cdp, SIDE_BODY);
          centred = await cdp.evaluate(snippets.followBandState(SIDE_BODY));
          const onShot = `06-follow-again-${scheme}-1440x900.png`;
          await cdp.screenshot(resolve(out, onShot));
          screenshots.push(onShot, await cardShot(cdp, out, `06-card-follow-on-${scheme}-zoom.png`));
        }
        // With focus on nothing, a key scrolls the scroller pressed last: here the column, by its label.
        await pressAt(cdp, ".note-side .transcript-head .transcript-label");
        const onBody = await cdp.evaluate(snippets.blurActive());
        await key(cdp, "PageDown");
        const afterKey = await cdp.evaluate(snippets.followChipState(CARD));
        // PageDown's native animation must finish before the next distinct Follow press.
        await scrollSettled(cdp, SIDE_BODY);
        // And here the note: PageDown scrolls the note column, not the transcript, so Follow stays on.
        let elsewhere = null;
        const offAgain = await cdp.evaluate(snippets.followChipState(CARD));
        if (offAgain.point !== null) {
          await pressPoint(cdp, offAgain.point, "the Follow chip");
          const on = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
          await delay(150);
          await scrollSettled(cdp, SIDE_BODY);
          const noteBefore = await cdp.evaluate("document.querySelector('.note-detail .note-body').scrollTop");
          const blank = await cdp.evaluate(snippets.blankPoint(".note-detail .note-body"));
          await pressPoint(cdp, blank, "the note column's margin");
          const bodyFocused = await cdp.evaluate(snippets.blurActive());
          await key(cdp, "PageDown", { settle: 400 });
          const noteAfter = await cdp.evaluate("document.querySelector('.note-detail .note-body').scrollTop");
          elsewhere = { on, blank, onBody: bodyFocused, chip: (await cdp.evaluate(snippets.followChipState(CARD))).pressed, noteScrolled: round(noteAfter - noteBefore) };
        }
        await stopPlaying(cdp);
        const parts = {
          started: first.landed && first.plays === 1,
          wheelScrolled: typeof before === "number" && typeof afterWheel === "number" && before - afterWheel > 0 && point.inside,
          released: released.pressed === "false",
          nextLine: changed && next !== null,
          stayed: next !== null && Math.abs(next.scrollTop - afterWheel) <= 1 && Math.abs(next.settled.scrollTop - afterWheel) <= 1,
          pressedAgain: pressedAgain?.pressed === "true",
          centred: centred !== null && centred.offset !== null && Math.abs(centred.offset) <= CENTRE_TOLERANCE,
          onBody,
          pageDownReleased: afterKey.pressed === "false",
          noteKeyKeeps: elsewhere !== null && elsewhere.on === "true" && elsewhere.blank.plain && elsewhere.onBody && elsewhere.chip === "true",
        };
        schemes[scheme] = {
          drawn,
          first: { plays: first.plays, landed: first.landed, playingAt: first.playingAt },
          wheel: { point, before: round(before), after: round(afterWheel), moved: round(before - afterWheel), chip: released.pressed },
          next: next === null ? null : { index: next.index, scrollTopAtStart: round(next.scrollTop), scrollTopSettled: round(next.settled.scrollTop), follow: next.settled.follow },
          pressedAgain: pressedAgain?.pressed ?? null,
          centred: centred === null ? null : { ...centred, offset: round(centred.offset) },
          pageDown: { onBody, chip: afterKey.pressed },
          notePageDown: elsewhere,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 7. Following opens a collapsed section the playing line is in; collapsing that section lets go.
    await check({
      id: "7",
      claim: "Following opens a collapsed section; collapsing the playing section lets go.",
      expectation: [
        `in each scheme, from a fresh load: a real press on the "${SECOND_SECTION}" toggle leaves it aria-expanded="false" and the card's`,
        `button.follow-chip aria-pressed="true"; then, the recording paused at ${CROSS_FROM} s, at ${FOLLOW_RATE}x and the card's Play pressed, once playback`,
        `crosses into that section (a line from line ${SECOND_SECTION_FIRST + 1} on becomes aria-current, read ${SETTLE_MS} ms later): the toggle is`,
        "aria-expanded=\"true\" and that line is drawn, its top at or below the head's bottom and its bottom at or above the card's top. Then a",
        "real press on that toggle, collapsing the section the playing line is in: the toggle is aria-expanded=\"false\" and the chip",
        "aria-pressed=\"false\", and 1.2 s later the section is still closed",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        const toggle = await cdp.evaluate(snippets.sectionToggleState(SECOND_SECTION));
        await pressPoint(cdp, toggle, `the "${SECOND_SECTION}" toggle`);
        const closed = await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION));
        // Bringing this off-screen toggle into view was user scrolling in the probe.
        if ((await cdp.evaluate(snippets.followChipState(CARD))).pressed !== "true") await pressAt(cdp, `${CARD} .follow-chip`);
        const followBefore = await cdp.evaluate(snippets.followChipState(CARD));
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, CROSS_FROM));
        await settledTime(cdp);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, FOLLOW_RATE));
        await pressAt(cdp, `${CARD} button[aria-label="Play"]`);
        await cdp.evaluate(snippets.watchPlayingLines(SIDE_BODY, CARD, SETTLE_MS));
        const crossed = await waited(
          cdp,
          `(window.__playingLines?.changes ?? []).some((change) => change.index >= ${SECOND_SECTION_FIRST} && change.settled !== null)`,
          `a line from line ${SECOND_SECTION_FIRST + 1} on to play`,
          15_000,
        );
        const record = await cdp.evaluate(snippets.playingLinesRecord(true));
        const into = (record?.changes ?? []).find((change) => change.index >= SECOND_SECTION_FIRST && change.settled !== null) ?? null;
        const opened = await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION));
        const shot = `07-opened-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        const again = await cdp.evaluate(snippets.sectionToggleState(SECOND_SECTION));
        await pressPoint(cdp, again, `the "${SECOND_SECTION}" toggle`);
        const letGo = { expanded: await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION)), follow: (await cdp.evaluate(snippets.followChipState(CARD))).pressed };
        const letGoShot = `07-let-go-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, letGoShot));
        screenshots.push(letGoShot);
        await delay(1200);
        const later = await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION));
        await stopPlaying(cdp);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        const line = into === null ? null : bandLine(into);
        const parts = {
          closedFirst: toggle.onToggle && closed === "false",
          followOn: followBefore.pressed === "true",
          crossed: crossed && into !== null,
          opened: opened === "true",
          inView: line !== null && line.inBand,
          collapsedAgain: again.onToggle && letGo.expanded === "false",
          letGo: letGo.follow === "false",
          stayedClosed: later === "false",
        };
        schemes[scheme] = {
          drawn,
          closed,
          followBefore: followBefore.pressed,
          line,
          opened,
          letGo,
          later,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 8. Shift selects a range of lines, which the card offers to play; Escape on a line clears it.
    await check({
      id: "8",
      claim: "Shift-click selects a range, and the card offers to play it.",
      expectation: [
        `in each scheme, from a fresh load: line ${RANGE_FROM + 1} pressed in its padding (it plays) and paused, then line ${RANGE_TO + 1}, two playable lines`,
        `later, pressed with Shift held: exactly lines ${RANGE_LINES.map((line) => line + 1).join(", ")} are aria-selected="true", the Shift press makes no play() call,`,
        "and the card's .player-header holds a button reading \"Play selection (a–c)\" -- line 6's start to line 8's end, an en dash between --",
        `and a "Clear selection" button. That button pressed, with the speed at ${RANGE_RATE}x: the recording plays and pauses within ${STOP_TOLERANCE}s of`,
        `line ${RANGE_TO + 1}'s end. Then, with focus on line ${RANGE_TO + 1}, a real Escape leaves no line selected and the header names a speaker again,`,
        `with no Play selection button. Then lines ${RANGE_FROM + 1} and ${RANGE_TO + 1} pressed with Shift (the first, with no anchor left, selects line ${RANGE_FROM + 1}`,
        `alone and plays nothing): lines ${RANGE_LINES.map((line) => line + 1).join(", ")} are selected and the header offers "Clear selection" again; a real press on it`,
        "leaves no line selected and no Clear selection button, and focus (document.activeElement) on the card's button.follow-chip, not <body>",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        const rows = await cdp.evaluate(snippets.noteTranscriptRows(NOTE_ID));
        const from = rows[RANGE_FROM];
        const to = rows[RANGE_TO];
        const label = `Play selection (${clock(from.startSeconds)}–${clock(to.endSeconds)})`;
        const first = await played(cdp, () => pressLine(cdp, RANGE_FROM));
        await stopPlaying(cdp);
        const playsBefore = await cdp.evaluate("window.__plays ?? null");
        await pressLine(cdp, RANGE_TO, SHIFT);
        const ranged = await cdp.evaluate(snippets.lineModelState());
        const offered = await cdp.evaluate(snippets.cardHeaderState(CARD));
        const shiftPlays = (await cdp.evaluate("window.__plays ?? null")) - playsBefore;
        const shot = `08-selection-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot, await cardShot(cdp, out, `08-card-selection-${scheme}-zoom.png`));
        let stopped = null;
        if (offered.playSelection !== null) {
          await cdp.evaluate(snippets.choosePlayerSpeed(CARD, RANGE_RATE));
          await pressAt(cdp, `${CARD} button.player-header-play`);
          const started = await waited(cdp, playingNow, "the selection to play", 5_000);
          const span = (to.endSeconds - from.startSeconds) / Number(RANGE_RATE);
          const ended = started && await waited(cdp, `document.querySelector(${JSON.stringify(`${CARD} audio`)}).paused`, "the selection to stop", span * 1000 + 8_000);
          const at = await cdp.evaluate(snippets.recordingAt(CARD));
          stopped = { started, ended, time: round(at.time), fromEnd: round(at.time - to.endSeconds) };
          await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        }
        const focused = await cdp.evaluate(focusLine(RANGE_TO));
        await escape(cdp);
        const cleared = await cdp.evaluate(snippets.lineModelState());
        const back = await cdp.evaluate(snippets.cardHeaderState(CARD));
        // The card's Clear goes with the selection it clears: focus must move to the Follow chip
        // beside it rather than drop to <body>. Two Shift presses select the range again without
        // playing, since Escape left no anchor.
        await pressLine(cdp, RANGE_FROM, SHIFT);
        await pressLine(cdp, RANGE_TO, SHIFT);
        const reselected = await cdp.evaluate(snippets.lineModelState());
        const offeredAgain = await cdp.evaluate(snippets.cardHeaderState(CARD));
        let clearedByButton = null;
        if (offeredAgain.clear !== null) {
          await pressAt(cdp, `${CARD} button.player-header-clear`);
          const lines = await cdp.evaluate(snippets.lineModelState());
          clearedByButton = {
            selected: lines.selected,
            active: lines.active,
            onChip: await cdp.evaluate(`document.activeElement === document.querySelector(${JSON.stringify(`${CARD} button.follow-chip`)})`),
            header: await cdp.evaluate(snippets.cardHeaderState(CARD)),
          };
        }
        const parts = {
          firstPlayed: first.landed && first.plays === 1,
          threeSelected: JSON.stringify(ranged.selected) === JSON.stringify(RANGE_LINES),
          noPlayOnShift: shiftPlays === 0,
          offered: offered.playSelection === label && offered.clear === "Clear selection",
          stoppedAtEnd: stopped !== null && stopped.started && stopped.ended && Math.abs(stopped.fromEnd) <= STOP_TOLERANCE,
          escapeOnLine: focused,
          cleared: cleared.selected.length === 0,
          speakerBack: back.playSelection === null && back.speaker !== null,
          reselected: JSON.stringify(reselected.selected) === JSON.stringify(RANGE_LINES) && offeredAgain.clear === "Clear selection",
          clearClears: clearedByButton !== null && clearedByButton.selected.length === 0 && clearedByButton.header.clear === null,
          focusOnChip: clearedByButton !== null && clearedByButton.onChip === true,
        };
        schemes[scheme] = {
          drawn,
          label,
          first: { landed: first.landed, plays: first.plays, playingAt: first.playingAt },
          ranged: { selected: ranged.selected, shiftPlays },
          offered,
          stopped,
          afterEscape: { focusedFirst: focused, selected: cleared.selected, header: back },
          reselected: { selected: reselected.selected, clear: offeredAgain.clear },
          afterClear: clearedByButton === null ? null : { selected: clearedByButton.selected, active: clearedByButton.active, onChip: clearedByButton.onChip, clear: clearedByButton.header.clear },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 9. Find in this transcript: marks, a count, steps that open a closed section, and no playback.
    await check({
      id: "9",
      claim: "Find highlights matches, moves between them, and never plays.",
      expectation: [
        `in each scheme, from a fresh load: a real press on the "${SECOND_SECTION}" toggle leaves it aria-expanded="false"; the column`,
        "scrolled back to its top (typing starts from the line at the top of the visible band). A real press on the head's",
        "button.transcript-find puts a [role=\"search\"] bar in the head in place of the label, the head as tall as before, holding",
        `an input[aria-label="Find in transcript"] with focus and buttons labelled ${FIND_BUTTONS.map((label) => `"${label}"`).join(", ")}.`,
        `"${FIND_QUERY}" typed with real key events -- and, for this and each query below, the field reading the whole query and every`,
        `mark reading ${FIND_TEXTS.map((text) => `"${text}"`).join(" or ")} ("${FIND_BARE}" for "${FIND_BARE}"), since a letter short ("möt", "MÖT", "mot") finds the`,
        "same lines: the bar's .transcript-find-count shows \"1/3\" (aria-hidden) and its role=status",
        `says "Match 1 of 3"; exactly 3 mark.transcript-match, in lines ${FIND_LINES.map((line) => line + 1).join(", ")}, exactly one of them`,
        `.transcript-match-current, in line ${FIND_LINES[0] + 1}, which (once the column has stopped scrolling) is wholly inside the visible`,
        "band; the current one's computed background is the resolved --band and its colour",
        "--band-ink, the others' background --band-wash and colour --band-text, underlined; every mark's computed box-shadow \"none\"",
        "(here and after Enter), so no fill spreads over the letters beside a match inside a word. A real Enter: \"2/3\", the",
        `"${SECOND_SECTION}" toggle aria-expanded="true", the current mark in line ${FIND_LINES[1] + 1}, and that line, once the column has`,
        "stopped scrolling, wholly inside the visible band (lineBandState: the scroller less the head and --player-h + 24px, ±1px).",
        `A real Shift+Enter: "1/3", the current mark back in line ${FIND_LINES[0] + 1}. The field cleared with real Backspaces and`,
        `"${FIND_UPPER}" typed: 3 matches ("n/3", 3 marks); cleared and "${FIND_BARE}" typed: "1/1", its one mark in line ${FIND_BARE_LINES[0] + 1}`,
        "(\"remote\"). Focus in the field after every step, and the card's Follow chip still aria-pressed=\"true\" (nothing plays).",
        "A real Escape: the head shows the label again and no bar, focus is on button.transcript-find, and no mark.transcript-match",
        "remains. No play() call and no line selected throughout",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        const playsBefore = await cdp.evaluate("window.__plays ?? null");
        const toggle = await cdp.evaluate(snippets.sectionToggleState(SECOND_SECTION));
        await pressPoint(cdp, toggle, `the "${SECOND_SECTION}" toggle`);
        const closed = await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION));
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        const before = await cdp.evaluate(snippets.findBarState());
        await pressPoint(cdp, await cdp.evaluate(snippets.centerOfText(FIND_BUTTON, null)), "the Find button");
        const opened = await cdp.evaluate(snippets.findBarState());
        await typeKeys(cdp, FIND_QUERY);
        const counted = await waited(cdp, findSettledOn(FIND_QUERY, "1/3", FIND_TEXTS), `the count 1/3 for "${FIND_QUERY}"`, 3_000);
        await scrollSettled(cdp, SIDE_BODY);
        const typed = await cdp.evaluate(snippets.findBarState());
        const marks = await cdp.evaluate(snippets.findMarksState());
        const typedLine = marks.marks.find((mark) => mark.current)?.line ?? null;
        const typedBand = typedLine === null ? null : await cdp.evaluate(snippets.lineBandState(SIDE_BODY, typedLine));
        const shot = `09-find-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);

        await key(cdp, "Enter");
        const stepped = await waited(cdp, findShows("2/3"), "the count 2/3", 3_000);
        await scrollSettled(cdp, SIDE_BODY);
        const next = await cdp.evaluate(snippets.findBarState());
        const nextExpanded = await cdp.evaluate(snippets.sectionExpanded(SECOND_SECTION));
        const nextMarks = await cdp.evaluate(snippets.findMarksState());
        const nextLine = nextMarks.marks.find((mark) => mark.current)?.line ?? null;
        const nextBand = nextLine === null ? null : await cdp.evaluate(snippets.lineBandState(SIDE_BODY, nextLine));
        const nextShot = `09-find-next-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, nextShot));
        screenshots.push(nextShot);
        // The current mark inside "Mötet", at 4x with 32px either side: the letters next to it must be whole.
        const inWord = nextMarks.marks.find((mark) => mark.current)?.box ?? null;
        if (inWord !== null) {
          const zoom = `09-find-mark-${scheme}-zoom.png`;
          await cdp.screenshot(resolve(out, zoom), { clip: { x: inWord.left - 32, y: inWord.top - 8, width: inWord.width + 64, height: inWord.height + 16 }, scale: 4 });
          screenshots.push(zoom);
        }

        await key(cdp, "Enter", { modifiers: SHIFT });
        const steppedBack = await waited(cdp, findShows("1/3"), "the count 1/3 again", 3_000);
        const back = await cdp.evaluate(snippets.findBarState());
        const backMarks = await cdp.evaluate(snippets.findMarksState());

        await backspaces(cdp, FIND_QUERY.length);
        await typeKeys(cdp, FIND_UPPER);
        // "MÖT", a letter short, finds the same three lines: the field and the marks must read the whole query.
        await waited(cdp, findSettledOn(FIND_UPPER, /\/3$/, FIND_TEXTS), `three matches for "${FIND_UPPER}"`, 3_000);
        const upper = await cdp.evaluate(snippets.findBarState());
        const upperMarks = await cdp.evaluate(snippets.findMarksState());

        await backspaces(cdp, FIND_UPPER.length);
        await typeKeys(cdp, FIND_BARE);
        // As "mot" finds "remote" too.
        await waited(cdp, findSettledOn(FIND_BARE, "1/1", FIND_BARE_TEXTS), `the count 1/1 for "${FIND_BARE}"`, 3_000);
        const bare = await cdp.evaluate(snippets.findBarState());
        const bareMarks = await cdp.evaluate(snippets.findMarksState());
        // Nothing plays, so going between matches leaves Follow as it was (the owner's ruling: only while playing).
        const follow = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;

        await escape(cdp);
        const closedBar = await cdp.evaluate(snippets.findBarState());
        const lines = await cdp.evaluate(snippets.lineModelState());
        const plays = (await cdp.evaluate("window.__plays ?? null")) - playsBefore;

        const current = marks.marks.filter((mark) => mark.current);
        const others = marks.marks.filter((mark) => !mark.current);
        const parts = {
          closedFirst: toggle.onToggle && closed === "false",
          labelFirst: !before.bar && (before.label ?? "").toLowerCase() === "transcript" && before.findButton?.disabled === false,
          opened: opened.bar && opened.label === null && opened.input?.label === "Find in transcript" && opened.input.focused
            && JSON.stringify(opened.buttons) === JSON.stringify(FIND_BUTTONS) && near(opened.height, before.height, 0.5),
          counted: counted && typed.input?.value === FIND_QUERY && typed.shown === "1/3" && typed.shownHidden === true
            && typed.spoken === "Match 1 of 3" && typed.input?.focused === true && marksRead(marks, FIND_TEXTS),
          marks: marks.marks.length === FIND_LINES.length && JSON.stringify(markLines(marks)) === JSON.stringify(FIND_LINES),
          currentFirst: current.length === 1 && current[0].line === FIND_LINES[0],
          typedInView: typedBand !== null && typedBand.inBand,
          currentColours: current.length === 1 && current[0].background === marks.band && current[0].color === marks.bandInk,
          otherColours: others.length === FIND_LINES.length - 1
            && others.every((mark) => mark.background === marks.bandWash && mark.color === marks.bandText && mark.decoration.includes("underline")),
          // A match is often part of a word ("Möte" in "Mötet"): a shadow would paint over the letters beside it.
          noShadow: marks.marks.length > 0 && marks.marks.every((mark) => mark.shadow === "none")
            && nextMarks.marks.length > 0 && nextMarks.marks.every((mark) => mark.shadow === "none"),
          next: stepped && next.shown === "2/3" && next.input?.focused === true && nextLine === FIND_LINES[1],
          opensSection: nextExpanded === "true",
          inView: nextBand !== null && nextBand.inBand,
          back: steppedBack && back.shown === "1/3" && back.input?.focused === true
            && backMarks.marks.find((mark) => mark.current)?.line === FIND_LINES[0],
          caseFolded: upper.input?.value === FIND_UPPER && /\/3$/.test(upper.shown ?? "") && upper.marks === FIND_LINES.length
            && marksRead(upperMarks, FIND_TEXTS),
          accentsKept: bare.input?.value === FIND_BARE && bare.shown === "1/1" && JSON.stringify(markLines(bareMarks)) === JSON.stringify(FIND_BARE_LINES)
            && marksRead(bareMarks, FIND_BARE_TEXTS),
          closed: !closedBar.bar && (closedBar.label ?? "").toLowerCase() === "transcript" && closedBar.findButton?.focused === true && closedBar.marks === 0,
          noPlay: plays === 0,
          noSelection: lines.selected.length === 0,
          followKept: follow === "false", // This probe explicitly scrolled back to the top before Find.
        };
        schemes[scheme] = {
          drawn,
          closed,
          typedBand: typedBand === null ? null : { line: typedLine, inBand: typedBand.inBand, top: round(typedBand.top), bottom: round(typedBand.bottom), scrollTop: round(typedBand.scrollTop) },
          follow,
          before: { bar: before.bar, label: before.label, findButton: before.findButton, height: before.height },
          opened,
          typed,
          marks,
          next: { ...next, expanded: nextExpanded, currentLine: nextLine, shadows: nextMarks.marks.map((mark) => mark.shadow), band: nextBand === null ? null : { inBand: nextBand.inBand, top: round(nextBand.top), bottom: round(nextBand.bottom), band: { top: round(nextBand.band.top), bottom: round(nextBand.band.bottom) } } },
          back: { shown: back.shown, spoken: back.spoken, focused: back.input?.focused ?? null, currentLine: backMarks.marks.find((mark) => mark.current)?.line ?? null },
          upper: { value: upper.input?.value ?? null, shown: upper.shown, spoken: upper.spoken, marks: upper.marks, texts: upperMarks.marks.map((mark) => mark.text) },
          bare: { value: bare.input?.value ?? null, shown: bare.shown, spoken: bare.spoken, lines: markLines(bareMarks), texts: bareMarks.marks.map((mark) => mark.text) },
          afterEscape: { bar: closedBar.bar, label: closedBar.label, focus: closedBar.focus, findButton: closedBar.findButton, marks: closedBar.marks },
          plays,
          selected: lines.selected,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 10. A playing line that matches shows its marks, not its words, until Find closes.
    await check({
      id: "10",
      claim: "A playing line that matches drops its word highlight while Find is open.",
      expectation: [
        `in each scheme, from a fresh load, at ${FIND_RATE}x: line ${FIND_PLAYING + 1} (10:41, word-timed) pressed in its padding plays it (1 play() call) with`,
        "the recording clock advancing, the card's Follow chip aria-pressed=\"true\", and exactly one of its .transcript-word lit (.transcript-word-current). A real press",
        `on button.transcript-find and "${FIND_QUERY}" typed with real key events: that line, still the playing one, holds mark.transcript-match`,
        "elements and no .transcript-word, and no .transcript-word-current exists in the transcript; going to the first match was a",
        "Find step while playing, so the chip is aria-pressed=\"false\". A real Escape: within",
        `${RELIGHT_MS} ms, while it still plays (the recording's time later than before Find opened), that line draws its words again with`,
        "exactly one lit, the only lit word in the transcript, and no mark; no play() call from the Find press to then",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, FIND_RATE));
        const lineState = snippets.findLineState(FIND_PLAYING);
        const first = await played(cdp, () => pressLine(cdp, FIND_PLAYING));
        // A playing event can be delivered before the clock leaves its seek
        // position. Start the Find interaction only on a moving recording.
        const initialTime = (await cdp.evaluate(lineState)).time;
        const litFirst = await waited(cdp, `(() => {
          const line = ${lineState};
          return ${playingNow} && line.playing && line.lit.length === 1 &&
            Number.isFinite(${JSON.stringify(initialTime)}) && line.time > ${JSON.stringify(initialTime)};
        })()`, "an advancing recording with one word lit", 3_000);
        const before = await cdp.evaluate(lineState);
        const follow = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        const playsBefore = await cdp.evaluate("window.__plays ?? null");
        await pressPoint(cdp, await cdp.evaluate(snippets.centerOfText(FIND_BUTTON, null)), "the Find button");
        await typeKeys(cdp, FIND_QUERY);
        // "möt" marks the line too: the whole query searched, and its mark reading it.
        const marked = await waited(cdp, `(() => {
          const line = ${lineState};
          const marks = [...document.querySelectorAll('.note-detail .transcript .transcript-rows li')[${FIND_PLAYING}].querySelectorAll('mark.transcript-match')].map((mark) => mark.textContent);
          return line.marks > 0 && (${snippets.findBarState()}).input?.value === ${JSON.stringify(FIND_QUERY)} && marks.every((text) => ${JSON.stringify(FIND_TEXTS)}.includes(text));
        })()`, "marks for the whole query in the playing line", 3_000);
        const during = await cdp.evaluate(lineState);
        const bar = await cdp.evaluate(snippets.findBarState());
        // Going to the first match while the line plays is a Find step: Follow lets go (the owner's ruling).
        const followAfter = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        // The step may have centred another line's match; the playing line is brought back for the picture only.
        await cdp.evaluate(`document.querySelectorAll('.note-detail .transcript .transcript-rows li')[${FIND_PLAYING}].scrollIntoView({ block: 'center', behavior: 'instant' })`);
        const shot = `10-find-playing-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        await key(cdp, "Escape", { settle: 0 });
        const closedAt = Date.now();
        const relit = await waited(cdp, `(() => {
          const line = ${lineState};
          return line.playing && line.lit.length === 1 && line.litAnywhere === 1 &&
            line.time > ${JSON.stringify(before.time)};
        })()`, "one word lit again with advancing playback", RELIGHT_MS);
        const relitMs = Date.now() - closedAt;
        const after = await cdp.evaluate(lineState);
        const stillPlaying = await cdp.evaluate(playingNow);
        const findPlays = (await cdp.evaluate("window.__plays ?? null")) - playsBefore;
        const afterShot = `10-find-closed-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, afterShot));
        screenshots.push(afterShot);
        await stopPlaying(cdp);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        const parts = {
          started: first.landed && first.plays === 1,
          litFirst: litFirst && before.time > initialTime && before.playing && before.words > 0 && before.lit.length === 1,
          followOn: follow === "true",
          marked: marked && during.playing && during.marks > 0 && during.words === 0 && during.litAnywhere === 0,
          relit: relit && after.playing && after.lit.length === 1 && after.litAnywhere === 1 && after.marks === 0,
          stillPlaying: stillPlaying && typeof after.time === "number" && typeof before.time === "number" && after.time > before.time,
          findNoPlay: findPlays === 0,
          findStepLetsGo: followAfter === "false",
        };
        schemes[scheme] = {
          drawn,
          first: { plays: first.plays, landed: first.landed, playingAt: first.playingAt },
          follow,
          followAfter,
          findPlays,
          initialTime,
          before,
          during,
          bar: { shown: bar.shown, spoken: bar.spoken, focus: bar.focus },
          relitMs,
          after,
          stillPlaying,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 11. A turn's name opens the rename form under that turn, and nothing else happens.
    await check({
      id: "11",
      claim: "The rename form opens under the turn whose name was pressed.",
      expectation: [
        `in each scheme: a real press on the first button.transcript-speaker reading "${RENAME_NAME}" makes exactly one`,
        "form.transcript-rename, inside the same .transcript-turn as that button, with focus in its text input; the count of",
        "play() calls is the same as before the press, and every line's aria-selected is as it was. Escape closes it (no",
        "form.transcript-rename left)",
      ].join(" "),
    }, async () => {
      await openNote(cdp);
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        const before = { plays: await cdp.evaluate("window.__plays ?? null"), selection: await cdp.evaluate(snippets.lineSelection()) };
        const target = await cdp.evaluate(snippets.markSpeakerButton(RENAME_NAME));
        await pressPoint(cdp, target, `the ${RENAME_NAME} button`);
        const opened = await waited(cdp, "Boolean(document.querySelector('.note-detail form.transcript-rename'))", "the rename form", 3_000);
        const form = await cdp.evaluate(snippets.renameFormState());
        const after = { plays: await cdp.evaluate("window.__plays ?? null"), selection: await cdp.evaluate(snippets.lineSelection()) };
        const shot = `11-rename-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        await escape(cdp);
        const closed = await waited(cdp, "!document.querySelector('.note-detail form.transcript-rename')", "the rename form to close", 3_000);
        const parts = {
          opened: opened && form.forms === 1,
          inPressedTurn: form.inPressedTurn,
          focusInInput: form.focusInInput,
          noPlay: typeof before.plays === "number" && after.plays === before.plays,
          selectionKept: before.selection.length > 0 && JSON.stringify(after.selection) === JSON.stringify(before.selection),
          closed,
        };
        schemes[scheme] = {
          drawn,
          target,
          form,
          plays: { before: before.plays, after: after.plays },
          selected: { before: before.selection.filter((value) => value === "true").length, after: after.selection.filter((value) => value === "true").length },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 12. The lines are one tab stop, and the arrow keys move between them.
    await check({
      id: "12",
      claim: "One tab stop, and the arrow keys move between lines.",
      expectation: [
        "in each scheme, from a fresh load with nothing selected or played: exactly one transcript line has tabindex=\"0\"; after a real press",
        `on the column's label, real Tabs (at most ${TAB_LIMIT}) walk into the transcript and out of it, and the only line focus lands on is`,
        "that one. From it, three real ArrowDowns focus the next three lines in turn. With focus on line",
        `${BEFORE_UNTIMED + 1}, the line before note 106's untimed line ${UNTIMED + 1}, one ArrowDown focuses line ${AFTER_UNTIMED + 1}, which then holds the only tab stop.`,
        `A real Enter there makes exactly 1 play() call, the recording plays from within ${LANDING_TOLERANCE}s of that line's start, and it is the only selected line.`,
        `Then from a fresh load, nothing selected, played or focused, the recording paused at ${PAUSED_AT} s (inside line ${PAUSED_LINE + 1}, 9:20 to 9:30):`,
        `no line aria-current, and line ${PAUSED_LINE + 1} is the only one with tabindex="0"; after a real press on the column's label, real Tabs walk into the`,
        `transcript and out of it, and the only line focus lands on is line ${PAUSED_LINE + 1}, the line at the player's time, not line 1`,
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        const rows = await cdp.evaluate(snippets.noteTranscriptRows(NOTE_ID));
        const initial = await cdp.evaluate(snippets.lineModelState());
        const { walk, entered, left, lines: tabbedLines } = await tabThrough(cdp);
        const stop = initial.stops[0] ?? null;
        const steps = [];
        if (stop !== null) {
          await cdp.evaluate(focusLine(stop));
          for (let step = 0; step < 3; step += 1) {
            await key(cdp, "ArrowDown");
            steps.push((await cdp.evaluate(snippets.lineModelState())).focused);
          }
        }
        const onBefore = await cdp.evaluate(focusLine(BEFORE_UNTIMED));
        await key(cdp, "ArrowDown");
        const past = await cdp.evaluate(snippets.lineModelState());
        await key(cdp, "ArrowDown"); // Untimed speaker line is reachable for F2; the next timed line plays.
        const shot = `12-arrow-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        const entered12 = await played(cdp, () => key(cdp, "Enter"));
        await stopPlaying(cdp);
        // Paused mid-note, fresh: no line plays, nothing is selected and no line has had focus, so
        // the stop is the line at the player's time rather than the first.
        await openNote(cdp);
        await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, PAUSED_AT));
        const pausedTime = await settledTime(cdp);
        // The `timeupdate` after the seek, and the render it makes.
        await delay(300);
        const paused = await cdp.evaluate(snippets.lineModelState());
        const pausedTab = await tabThrough(cdp);
        const pausedShot = `12-paused-stop-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, pausedShot));
        screenshots.push(pausedShot);
        const parts = {
          oneStop: initial.stops.length === 1,
          walked: entered && left,
          oneLineByTab: tabbedLines.length === 1 && tabbedLines[0] === stop,
          lineByLine: stop !== null && JSON.stringify(steps) === JSON.stringify([stop + 1, stop + 2, stop + 3]),
          untimed: rows[UNTIMED].startSeconds === null && onBefore && past.focused === UNTIMED
            && JSON.stringify(past.stops) === JSON.stringify([UNTIMED]),
          enterPlays: entered12.plays === 1 && entered12.landed && near(entered12.playingAt, rows[AFTER_UNTIMED].startSeconds, LANDING_TOLERANCE)
            && JSON.stringify(entered12.lines.selected) === JSON.stringify([AFTER_UNTIMED]),
          pausedAt: pausedTime.paused && near(pausedTime.time, PAUSED_AT, 0.01),
          pausedStop: paused.playing.length === 0 && paused.selected.length === 0 && JSON.stringify(paused.stops) === JSON.stringify([PAUSED_LINE]),
          pausedTab: pausedTab.entered && pausedTab.left && JSON.stringify(pausedTab.lines) === JSON.stringify([PAUSED_LINE]),
        };
        schemes[scheme] = {
          drawn,
          initialStops: initial.stops,
          tabs: walk.length,
          tabbedLines,
          walk: walk.map((place) => place.element),
          arrowSteps: steps,
          pastUntimed: { focused: past.focused, stops: past.stops, untimedStart: rows[UNTIMED].startSeconds },
          enter: { plays: entered12.plays, landed: entered12.landed, playingAt: entered12.playingAt, start: rows[AFTER_UNTIMED].startSeconds, selected: entered12.lines.selected },
          paused: {
            time: round(pausedTime.time),
            playing: paused.playing,
            selected: paused.selected,
            stops: paused.stops,
            tabs: pausedTab.walk.length,
            tabbedLines: pausedTab.lines,
            walk: pausedTab.walk.map((place) => place.element),
          },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 13. The header stays at the top of whatever scrolls the transcript, in both layouts.
    await check({
      id: "13",
      claim: "The header stays in view while the transcript scrolls (both layouts), and in a narrow window the mini card shows before playback on the Transcript tab.",
      expectation: [
        `in each scheme: at 1440x900, .note-side-body scrolled down by ${HEAD_SCROLL}px (from 0, and it moves the full ${HEAD_SCROLL}px),`,
        `.transcript-head's top within ${HEAD_TOLERANCE}px of the scroller's top inside its border; at 1000x720 on the Transcript tab,`,
        `.notes-main scrolled down by ${HEAD_SCROLL}px the same way, the tab's .transcript-head's top within ${HEAD_TOLERANCE}px of .notes-main's.`,
        "At 1000x720, from a fresh load with nothing played: on the Transcript tab, in each scheme, .note-mini-player is there, not hidden,",
        "drawn and carrying the card's .player-header and a button.follow-chip; after a real press on the Notes tab it is hidden and not drawn;",
        "no play() call up to there. Then (in the last scheme, light) back on the Transcript tab, a real press in a line's padding plays it,",
        "and after a real press on the Notes tab the mini card is shown, drawn and holds no button.follow-chip (nor the header)",
      ].join(" "),
    }, async () => {
      const judge = (read) => ({
        ...read,
        headTop: round(read.headTop),
        scrollerTop: round(read.scrollerTop),
        moved: near(read.after - read.before, HEAD_SCROLL, 1),
        matches: read.before === 0 && near(read.after - read.before, HEAD_SCROLL, 1) && near(read.headTop, read.scrollerTop, HEAD_TOLERANCE),
      });
      const wide = {};
      const narrow = {};
      const screenshots = [];
      await openNote(cdp);
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        wide[scheme] = { drawn, ...judge(await cdp.evaluate(snippets.scrollAndReadHead(SIDE_BODY, HEAD_SCROLL))) };
        const shot = `13-wide-scrolled-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
      }
      await openNarrowTranscript(cdp);
      const mini = {};
      for (const scheme of SCHEMES) {
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate("document.querySelector('.notes-main').scrollTo({ top: 0, behavior: 'instant' })");
        mini[scheme] = await cdp.evaluate(snippets.miniPlayerState());
        const topShot = `13-narrow-top-${scheme}-1000x720.png`;
        await cdp.screenshot(resolve(out, topShot));
        narrow[scheme] = { drawn, ...judge(await cdp.evaluate(snippets.scrollAndReadHead(".notes-main", HEAD_SCROLL))) };
        const shot = `13-narrow-scrolled-${scheme}-1000x720.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(topShot, shot);
      }
      // Back to the top, where the tabs are.
      await cdp.evaluate("document.querySelector('.notes-main').scrollTo({ top: 0, behavior: 'instant' })");
      await pressAt(cdp, ".note-detail [role=\"tab\"]", "Notes");
      await waited(cdp, "document.querySelector('.note-detail [role=\"tab\"][aria-selected=\"true\"]')?.textContent.trim() === 'Notes'", "the Notes tab", 3_000);
      const onNotes = await cdp.evaluate(snippets.miniPlayerState());
      const plays = await cdp.evaluate("window.__plays ?? null");
      // Follow belongs to the transcript: once playing, the mini card on Notes carries no chip (KNEG-448).
      await pressAt(cdp, ".note-detail [role=\"tab\"]", "Transcript");
      await waited(cdp, "Boolean(document.querySelector('.note-detail [role=\"tabpanel\"]:not([hidden]) .transcript-rows li'))", "the Transcript tab's lines", 3_000);
      await pressLine(cdp, CLICK_LINE);
      const playingNarrow = await waited(cdp, notePlaying, "the recording to play", 5_000);
      await cdp.evaluate("document.querySelector('.notes-main').scrollTo({ top: 0, behavior: 'instant' })");
      await pressAt(cdp, ".note-detail [role=\"tab\"]", "Notes");
      await waited(cdp, "document.querySelector('.note-detail [role=\"tab\"][aria-selected=\"true\"]')?.textContent.trim() === 'Notes'", "the Notes tab", 3_000);
      const notesPlaying = await cdp.evaluate(snippets.miniPlayerState());
      const notesShot = "13-narrow-notes-playing-1000x720.png";
      await cdp.screenshot(resolve(out, notesShot));
      screenshots.push(notesShot);
      await cdp.evaluate("document.querySelector('.note-detail audio')?.pause()");
      const miniShown = SCHEMES.every((scheme) => mini[scheme].tab === "Transcript" && mini[scheme].present && mini[scheme].hidden === false
        && mini[scheme].drawn && mini[scheme].header && mini[scheme].follow);
      const miniHiddenOnNotes = onNotes.tab === "Notes" && onNotes.present && onNotes.hidden === true && !onNotes.drawn;
      const noChipOnNotes = playingNarrow && notesPlaying.tab === "Notes" && notesPlaying.present && notesPlaying.hidden === false
        && notesPlaying.drawn && !notesPlaying.follow && !notesPlaying.header;
      return {
        measured: { wide, narrow, mini: { transcriptTab: mini, notesTab: onNotes, plays, playingNarrow, notesTabPlaying: notesPlaying } },
        matches: SCHEMES.every((scheme) => wide[scheme].matches && narrow[scheme].matches) && miniShown && miniHiddenOnNotes && plays === 0 && noChipOnNotes,
        screenshots,
      };
    });

    // 14. The column keeps its label while its rows load.
    await check({
      id: "14",
      claim: "While the rows load, the column still shows its label.",
      expectation: [
        `in each scheme: with note_transcript_rows held back ${ROWS_DELAY_MS} ms (installInvokeStub/stubInvoke), note 106 opened at`,
        "1440x900: while no line is drawn, .note-side holds exactly one heading, a .transcript-head .transcript-label reading",
        `"Transcript" (case-insensitive), and the status line "${LOADING}"; once the rows arrive, the loaded column's label is`,
        "drawn the same (text-transform, font family, size and colour equal; its head's height and the label's left within 0.5px)",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
        await loadNote(cdp, WIDE, async () => {
          await cdp.evaluate(snippets.installInvokeStub());
          await cdp.evaluate(snippets.stubInvoke({ delay: { note_transcript_rows: ROWS_DELAY_MS } }));
        });
        const drawn = await cdp.evaluate(snippets.markColorScheme(scheme));
        const pending = await cdp.evaluate(snippets.columnLabelState());
        const shot = `14-loading-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        const loadedIn = await waited(cdp, "Boolean(document.querySelector('.note-side .transcript-rows li'))", "the rows", ROWS_DELAY_MS + 10_000);
        const loaded = await cdp.evaluate(snippets.columnLabelState());
        await cdp.evaluate(snippets.stubInvoke({ delay: { note_transcript_rows: null } }));
        const parts = {
          pending: pending.lines === 0,
          label: pending.headings.length === 1 && (pending.label ?? "").trim().toLowerCase() === "transcript",
          status: pending.status === LOADING,
          loaded: loadedIn && loaded.lines > 0,
          sameLook: pending.drawn !== null && loaded.drawn !== null && JSON.stringify(pending.drawn) === JSON.stringify(loaded.drawn)
            && near(pending.head?.height, loaded.head?.height ?? Number.NaN, 0.5) && near(pending.head?.left, loaded.head?.left ?? Number.NaN, 0.5),
        };
        schemes[scheme] = {
          drawn,
          pending,
          loaded,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 15. A meeting of 1,500 lines plays without a long frame.
    await check({
      id: "15",
      claim: "With 1,500 lines, playback makes no long frame.",
      expectation: [
        `in each scheme: note 106's note_transcript_rows answered with ${LONG_ROWS} rows (injectLongTranscript: 5 s apart from 0 s, three speakers in`,
        "turns of 1 to 4 lines, every tenth row from row 1 timed word by word), opened at 1440x900, the column draws",
        `the first page, ${LONG_PAGE_LINES} lines in ${LONG_PAGE_SECTIONS} sections under "${LONG_PAGE_LABEL}", with Previous disabled and Next enabled. The time from the rows being handed back to the column's first frame is reported, not judged.`,
        `From the column's top, line ${LONG_LINE + 1} (300 s, word-timed) pressed in its padding -- which brings it to the foot of the visible band --`,
        `plays it (1 play() call, from within ${LANDING_TOLERANCE}s of its start) with the card's Follow chip aria-pressed="true"; the speed set to`,
        `${LONG_RATE}x with the card's select; then for ${LONG_WATCH_MS / 1000} s a PerformanceObserver for longtask (not buffered, and only where`,
        "PerformanceObserver.supportedEntryTypes has \"longtask\") and, at every timeupdate, the rate, the playing line, the chip and",
        ".note-side-body's scrollTop are recorded: every timeupdate at",
        `${LONG_RATE}x with the chip pressed, at least two playing lines seen, scrollTop moved inside the window with nobody touching the`,
        `column (Follow scrolled to a line that started below the band), and the longest long task under ${LONG_TASK_LIMIT} ms. After the window a`,
        `task of ${LONG_CONTROL_MS} ms run on purpose must be reported by the same observer, so none in the window is believed. Reported, not`,
        "judged: how many long tasks and the longest, and how many of the note's components React rendered for one timeupdate within a",
        "line and for one across a line change (rendersForOneTimeupdate, read from its fibers)",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
        let injected = null;
        await loadNote(cdp, WIDE, async () => {
          injected = await cdp.evaluate(snippets.injectLongTranscript(NOTE_ID, LONG_ROWS));
        });
        const drawn = await cdp.evaluate(snippets.markColorScheme(scheme));
        await waitFor(
          cdp,
          `document.querySelectorAll('.note-side .transcript-rows li').length === ${LONG_PAGE_LINES} && (document.querySelector(${JSON.stringify(`${CARD} audio`)})?.readyState ?? 0) >= 1`,
          "the long transcript in the column and the recording's metadata",
          30_000,
        );
        await waited(cdp, "window.__longTranscript?.paintedAt != null", "the column's first frame", 5_000);
        const load = await cdp.evaluate(snippets.longTranscriptLoad());
        const laidOut = await cdp.evaluate(`({
          lines: document.querySelectorAll('.note-side .transcript-rows li').length,
          sections: document.querySelectorAll('.note-side button.transcript-section-toggle').length,
          turns: document.querySelectorAll('.note-side .transcript-turn').length,
          wordedLines: [...document.querySelectorAll('.note-side .transcript-rows li')].filter((line) => line.querySelector('.transcript-word')).length,
          lastTitle: [...document.querySelectorAll('.note-side .transcript-section-title')].at(-1)?.textContent ?? null,
          pages: document.querySelector('.note-side nav.transcript-pages span')?.textContent ?? null,
          previousDisabled: document.querySelector('.note-side button[aria-label="Previous transcript page"]')?.disabled ?? null,
          nextDisabled: document.querySelector('.note-side button[aria-label="Next transcript page"]')?.disabled ?? null,
        })`);
        // The mount's own long tasks: from the rows handed back to the frame after the column's first.
        const mountTasks = load.resolvedAt === null || load.paintedAt === null ? []
          : load.loadTasks.filter((task) => task.start + task.duration >= load.resolvedAt && task.start <= load.paintedAt);
        await delay(250);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        const first = await played(cdp, () => pressLine(cdp, LONG_LINE));
        const rows = await cdp.evaluate(snippets.noteTranscriptRows(NOTE_ID));
        const followFirst = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, LONG_RATE));
        const watching = await cdp.evaluate(snippets.watchLongTasks(CARD, SIDE_BODY));
        await delay(LONG_WATCH_MS);
        const watch = watching.supported ? await cdp.evaluate(snippets.longTasksRecord(LONG_CONTROL_MS)) : null;
        const shot = `15-long-playing-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        // One timeupdate inside a line, a render that moves nothing, and one across a line change,
        // which shows the count sees a render when there is one.
        let within = null;
        let across = null;
        for (let attempt = 0; attempt < RENDER_SAMPLES && (within === null || across === null); attempt += 1) {
          const sample = await cdp.evaluate(snippets.rendersForOneTimeupdate(CARD));
          if (sample.updates !== 1) continue;
          if (sample.lineBefore === sample.lineAfter) within ??= sample;
          else across ??= sample;
        }
        await stopPlaying(cdp);
        await cdp.evaluate(snippets.choosePlayerSpeed(CARD, "1"));
        const updates = watch?.updates ?? [];
        const tasks = watch?.tasks ?? [];
        const longest = tasks.reduce((most, task) => Math.max(most, task.duration), 0);
        const controlLongest = (watch?.control ?? []).reduce((most, task) => Math.max(most, task.duration), 0);
        const linesSeen = [...new Set(updates.map((update) => update.line).filter((line) => line !== null))];
        const scrollTops = updates.map((update) => update.scrollTop);
        const scrolled = scrollTops.length > 0 ? Math.max(...scrollTops) - Math.min(...scrollTops) : 0;
        const parts = {
          injected: injected?.installed === true && injected.rows === LONG_ROWS && load.resolvedAt !== null,
          laidOut: laidOut.lines === LONG_PAGE_LINES && laidOut.sections === LONG_PAGE_SECTIONS && laidOut.pages === LONG_PAGE_LABEL
            && laidOut.previousDisabled === true && laidOut.nextDisabled === false,
          started: first.landed && first.plays === 1 && near(first.playingAt, rows[LONG_LINE].startSeconds, LANDING_TOLERANCE),
          observed: watching.supported === true && watch !== null,
          control: controlLongest >= LONG_TASK_LIMIT,
          followOn: followFirst === "true" && updates.length > 0 && updates.every((update) => update.follow === "true"),
          fast: updates.length > 0 && updates.every((update) => update.rate === Number(LONG_RATE)),
          lineChanged: linesSeen.length >= 2,
          followScrolled: scrolled > 1,
          noLongFrame: watch !== null && longest < LONG_TASK_LIMIT,
        };
        schemes[scheme] = {
          drawn,
          injected,
          laidOut,
          firstPaint: {
            resolvedToShownMs: load.shownAt === null ? null : round(load.shownAt - load.resolvedAt),
            resolvedToFrameMs: load.frameAt === null ? null : round(load.frameAt - load.resolvedAt),
            resolvedToPaintedMs: load.paintedAt === null ? null : round(load.paintedAt - load.resolvedAt),
            mountLongTasks: mountTasks.length,
            mountLongest: round(mountTasks.reduce((most, task) => Math.max(most, task.duration), 0)),
          },
          first: { plays: first.plays, landed: first.landed, playingAt: first.playingAt, start: rows[LONG_LINE].startSeconds },
          playback: {
            observing: watching.supported,
            watchedMs: watch === null ? null : round(watch.endedAt - watch.startedAt),
            timeupdates: updates.length,
            from: round(updates[0]?.time ?? null),
            to: round(updates.at(-1)?.time ?? null),
            linesSeen,
            scrollTops: [...new Set(scrollTops.map(round))],
            scrolledPx: round(scrolled),
            longTasks: tasks.length,
            longestMs: round(longest),
            tasks: tasks.map((task) => ({ start: round(task.start - watch.startedAt), duration: round(task.duration) })),
            controlMs: round(controlLongest),
          },
          renders: { within, across },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 16. A hovered line is a neutral fill; the playing line keeps its wash under the pointer.
    await check({
      id: "16",
      claim: "Hover is a neutral fill; the playing line keeps its wash.",
      expectation: [
        `in each scheme, from a fresh load with nothing playing or selected: a real pointer moved onto line ${HOVER_LINE + 1} (inside its left`,
        "padding) leaves it :hover, not aria-current, with a computed background equal to the resolved --panel-hover; then that line",
        "played by a real press in its left padding (linePadPoint), which also selects it, and the pointer moved onto it again:",
        "aria-current, :hover, and its computed background equal to the resolved --band-wash, not the selected line's --selected;",
        "the two tokens resolve differently",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        // A fresh load each time: the press below leaves the line selected, and a selected line is not hovered.
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        await stopPlaying(cdp);
        const at = await cdp.evaluate(snippets.lineHoverState(HOVER_LINE));
        await hover(cdp, at.point);
        const idle = await cdp.evaluate(snippets.lineHoverState(HOVER_LINE));
        const idleShot = `16-hover-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, idleShot));
        screenshots.push(idleShot);
        await pressLine(cdp, HOVER_LINE);
        const started = await waited(cdp, `document.querySelectorAll('.note-side .transcript-rows li')[${HOVER_LINE}]?.getAttribute('aria-current') === 'true'`, "the line to play", 5_000);
        const again = await cdp.evaluate(snippets.lineHoverState(HOVER_LINE));
        await hover(cdp, again.point);
        const playing = await cdp.evaluate(snippets.lineHoverState(HOVER_LINE));
        const playShot = `16-hover-playing-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, playShot));
        screenshots.push(playShot);
        await stopPlaying(cdp);
        const parts = {
          idleHovered: idle.hovered && !idle.current,
          idleFill: idle.background === idle.panelHover,
          started,
          playingHovered: playing.hovered && playing.current,
          playingWash: playing.background === playing.bandWash,
          tokensDiffer: idle.panelHover !== idle.bandWash,
        };
        schemes[scheme] = {
          drawn,
          idle,
          playing,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 17. A search hit that opens the Transcript tab shows its row, not the line the player is at.
    await check({
      id: "17",
      claim: "A search hit that opens the Transcript tab shows its row, though Follow is on and the player is elsewhere.",
      expectation: [
        `in each scheme, at 1000x720 from a fresh load on the Notes tab, nothing played and the recording paused at ${HIT_FROM} s`,
        `(inside line 43, far below): the title bar's search for "${HIT_QUERY}", and its result for "${TITLE}" chosen (as`,
        `transcript-search.mjs chooses one). Once .notes-main has stopped scrolling: the Transcript tab is selected, line ${HIT_ROW + 1}, the one`,
        "the hit names, is the only aria-selected=\"true\" line and is drawn wholly inside the visible band (lineBandState: .notes-main less",
        "the sticky head and --player-h + 24px, ±1px), the mini card's Follow chip is still aria-pressed=\"true\" (paused), and no play() call",
        "was made",
      ].join(" "),
    }, async () => {
      return measureSearchHit(cdp, out, false);
    });

    // 18. The transcript coming on screen brings back the line the player is at, paused (KNEG-455 item 9).
    await check({
      id: "18",
      claim: "Opening the Transcript tab brings back the line the player is at, though nothing plays.",
      expectation: [
        `in each scheme, at 1000x720 from a fresh load on the Notes tab, nothing played and the recording paused at ${PAUSED_AT} s`,
        `(inside line ${PAUSED_LINE + 1}, far below): a real press on the Transcript tab. Once .notes-main has stopped scrolling: line`,
        `${PAUSED_LINE + 1} is drawn wholly inside the visible band (lineBandState: .notes-main less the sticky head and --player-h + 24px,`,
        `±1px) with its centre within ${CENTRE_TOLERANCE}px of the band's, the mini card's Follow chip is still aria-pressed="true", and no`,
        "play() call was made",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
        await loadNote(cdp, NARROW);
        const drawn = await cdp.evaluate(snippets.markColorScheme(scheme));
        await waitFor(cdp, "(document.querySelector('.note-detail audio')?.readyState ?? 0) >= 1", "the recording's metadata");
        await cdp.evaluate(snippets.pauseRecordingAt(MINI, PAUSED_AT));
        await waitFor(cdp, `(() => { const at = ${snippets.recordingAt(MINI)}; return at.paused && !at.seeking && Math.abs(at.time - ${PAUSED_AT}) < 0.01; })()`, `the recording paused at ${PAUSED_AT} s`);
        await delay(300);
        const playsBefore = await cdp.evaluate("window.__plays ?? null");
        await pressAt(cdp, ".note-detail [role=\"tab\"]", "Transcript");
        // Past the two frames the transcript waits on coming on screen, and the scroll after them.
        await delay(600);
        await scrollSettled(cdp, ".notes-main");
        const tab = await cdp.evaluate("document.querySelector('.note-detail [role=\"tab\"][aria-selected=\"true\"]')?.textContent.trim() ?? null");
        const row = await cdp.evaluate(snippets.lineBandState(".notes-main", PAUSED_LINE));
        const follow = await cdp.evaluate(snippets.followChipState(MINI));
        const plays = (await cdp.evaluate("window.__plays ?? null")) - playsBefore;
        const shot = `18-coming-on-screen-${scheme}-1000x720.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        const parts = {
          onTranscript: tab === "Transcript",
          scrolled: row.scrollTop > 0,
          inView: row.inBand,
          centred: near(row.offset, 0, CENTRE_TOLERANCE),
          followOn: follow.pressed === "true",
          noPlay: plays === 0,
        };
        schemes[scheme] = {
          drawn,
          tab,
          row: { ...row, top: round(row.top), bottom: round(row.bottom), offset: round(row.offset), band: { top: round(row.band.top), bottom: round(row.band.bottom) } },
          follow: follow.pressed,
          plays,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 19. Closing a section that is not playing keeps Follow on, though the scroller moves with it (KNEG-454, KNEG-455 item 9).
    await check({
      id: "19",
      claim: "Closing a section that is not playing leaves Follow on, though it moves the column.",
      expectation: [
        `in each scheme, from a fresh load: the recording paused at ${PAUSED_AT} s (line ${PAUSED_LINE + 1}, in "${SECOND_SECTION}") and the card's`,
        `Play pressed, Follow on. Once the column has stopped scrolling, with "${THIRD_SECTION}" below the playing line and its toggle on`,
        `screen, a real press on that toggle: it is aria-expanded="false", the column's scrollTop has gone down (the content under it`,
        `shrank), and ${SETTLE_MS} ms later the card's button.follow-chip is still aria-pressed="true" and a line still plays`,
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        // Follow centres the line in the column's whole height now; a taller window keeps the next section's toggle on screen under it.
        await cdp.send("Emulation.setDeviceMetricsOverride", { width: WIDE.width, height: WIDE.height + 140, deviceScaleFactor: 1, mobile: false });
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, PAUSED_AT));
        await settledTime(cdp);
        await pressAt(cdp, `${CARD} button[aria-label="Play"]`);
        await waited(cdp, `!${noPlayingLine}`, "a line to play", 5_000);
        await delay(SETTLE_MS);
        const before = await scrollSettled(cdp, SIDE_BODY);
        const followBefore = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        // Where the toggle is, read without bringing it into view: a scroll here would be the probe's.
        const toggle = await cdp.evaluate(`(() => {
          const toggle = [...document.querySelectorAll('.note-detail .transcript button.transcript-section-toggle')]
            .find((button) => button.querySelector('.transcript-section-title')?.textContent === ${JSON.stringify(THIRD_SECTION)});
          const rect = toggle.getBoundingClientRect();
          const x = (rect.left + rect.right) / 2, y = (rect.top + rect.bottom) / 2;
          return { x, y, onToggle: toggle.contains(document.elementFromPoint(x, y)) };
        })()`);
        if (toggle.onToggle) await pressPoint(cdp, toggle, `the "${THIRD_SECTION}" toggle`);
        const closed = await cdp.evaluate(snippets.sectionExpanded(THIRD_SECTION));
        const after = await scrollSettled(cdp, SIDE_BODY);
        await delay(SETTLE_MS);
        const follow = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        const stillPlaying = await cdp.evaluate(`!${noPlayingLine}`);
        const shot = `19-closed-below-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, shot));
        screenshots.push(shot);
        await stopPlaying(cdp);
        const parts = {
          followFirst: followBefore === "true",
          toggleOnScreen: toggle.onToggle,
          closed: closed === "false",
          moved: typeof before === "number" && typeof after === "number" && after < before - 1,
          followOn: follow === "true",
          playing: stillPlaying,
        };
        schemes[scheme] = {
          drawn,
          followBefore,
          toggle: { ...toggle, x: round(toggle.x), y: round(toggle.y) },
          closed,
          scrollTop: { before: round(before), after: round(after) },
          follow,
          stillPlaying,
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 20. A keystroke in Find during a glide does not leave the line it was going to outside the band (KNEG-455 item 6).
    await check({
      id: "20",
      claim: "Typing in Find while a Find or Follow glide runs still brings its line into the band.",
      expectation: [
        `in each scheme, from a fresh load, the column scrolled to its top. (a) Find opened with a real press, "${FIND_QUERY}" typed with`,
        `real keys (1/3, line ${FIND_LINES[0] + 1}); a real Enter, which glides to line ${FIND_LINES[1] + 1}, and ${GLIDE_KEY_MS} ms later a real space typed`,
        `into the field, which finds the same matches: once the column has stopped scrolling, line ${FIND_LINES[1] + 1} is wholly inside the`,
        `visible band (lineBandState, ±1px). (b) Paused at ${PAUSED_AT} s, Find open and empty with focus in its field, the column scrolled`,
        `200px and back to its top (a scroll not the app's, so Follow is off); the card's chip clicked (no focus moves), which glides to line ${PAUSED_LINE + 1}, and ${GLIDE_KEY_MS} ms later a real`,
        `space typed: once the column is still, line ${PAUSED_LINE + 1} is wholly inside the band and the chip aria-pressed="true". The`,
        "column's scroll and scrollend events are logged as diagnostics",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      const logScrolls = `(() => {
        const body = document.querySelector(${JSON.stringify(SIDE_BODY)});
        window.__scrollLog = { from: performance.now(), top: body.scrollTop, scrolls: 0, ends: [] };
        if (!window.__scrollLogged) {
          window.__scrollLogged = true;
          body.addEventListener('scroll', () => { window.__scrollLog.scrolls += 1; }, { passive: true });
          body.addEventListener('scrollend', () => { window.__scrollLog.ends.push({ at: Math.round(performance.now() - window.__scrollLog.from), top: Math.round(body.scrollTop) }); });
        }
        return true;
      })()`;
      const scrollLog = "window.__scrollLog";
      for (const scheme of SCHEMES) {
        await openNote(cdp);
        const drawn = await useScheme(cdp, scheme);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        await pressPoint(cdp, await cdp.evaluate(snippets.centerOfText(FIND_BUTTON, null)), "the Find button");
        await typeKeys(cdp, FIND_QUERY);
        const counted = await waited(cdp, findSettledOn(FIND_QUERY, "1/3", FIND_TEXTS), `the count 1/3 for "${FIND_QUERY}"`, 3_000);
        await scrollSettled(cdp, SIDE_BODY);
        await cdp.evaluate(logScrolls);
        await key(cdp, "Enter", { settle: 0 });
        await delay(GLIDE_KEY_MS);
        await typeKeys(cdp, " ", 0);
        await delay(200);
        await scrollSettled(cdp, SIDE_BODY);
        const findStep = {
          shown: (await cdp.evaluate(snippets.findBarState())).shown,
          line: await cdp.evaluate(snippets.lineBandState(SIDE_BODY, FIND_LINES[1])),
          log: await cdp.evaluate(scrollLog),
        };
        const findShot = `20-find-glide-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, findShot));
        screenshots.push(findShot);

        await openNote(cdp);
        await useScheme(cdp, scheme);
        await cdp.evaluate(snippets.pauseRecordingAt(CARD, PAUSED_AT));
        await settledTime(cdp);
        await pressPoint(cdp, await cdp.evaluate(snippets.centerOfText(FIND_BUTTON, null)), "the Find button");
        // A scroll that is not the app's lets Follow go; the column is back at its top after it.
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 200, behavior: 'instant' })`);
        await delay(200);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(SIDE_BODY)}).scrollTo({ top: 0, behavior: 'instant' })`);
        await delay(200);
        const released = (await cdp.evaluate(snippets.followChipState(CARD))).pressed;
        await cdp.evaluate(logScrolls);
        await cdp.evaluate(`document.querySelector(${JSON.stringify(`${CARD} .follow-chip`)}).click()`);
        await delay(GLIDE_KEY_MS);
        const fieldFocused = (await cdp.evaluate(snippets.findBarState())).input?.focused ?? false;
        await typeKeys(cdp, " ", 0);
        await delay(200);
        await scrollSettled(cdp, SIDE_BODY);
        const followStep = {
          released,
          fieldFocused,
          line: await cdp.evaluate(snippets.lineBandState(SIDE_BODY, PAUSED_LINE)),
          follow: (await cdp.evaluate(snippets.followChipState(CARD))).pressed,
          log: await cdp.evaluate(scrollLog),
        };
        const followShot = `20-follow-glide-${scheme}-1440x900.png`;
        await cdp.screenshot(resolve(out, followShot));
        screenshots.push(followShot);
        const judged = (line) => ({ inBand: line.inBand, top: round(line.top), bottom: round(line.bottom), band: { top: round(line.band.top), bottom: round(line.band.bottom) }, scrollTop: round(line.scrollTop) });
        const parts = {
          found: counted,
          findStepped: findStep.shown === "2/3",
          findInBand: findStep.line.inBand,
          followReleasedFirst: released === "false",
          focusInField: fieldFocused,
          followInBand: followStep.line.inBand,
          followOn: followStep.follow === "true",
        };
        schemes[scheme] = {
          drawn,
          find: { ...findStep, line: judged(findStep.line) },
          follow: { ...followStep, line: judged(followStep.line) },
          failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
          matches: Object.values(parts).every(Boolean),
        };
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    // 21. A touch drag on the mini card does not move the transcript; one on the transcript does, and lets Follow go (KNEG-455 item 8).
    await check({
      id: "21",
      claim: "A touch drag on the mini player card neither scrolls the transcript nor turns Follow off; the scrubber still takes a touch drag.",
      expectation: [
        `in each scheme, at 1000x720 on the Transcript tab, line ${CLICK_LINE + 1} pressed (playing, Follow on), touch emulated over CDP. Each`,
        `drag is Input.dispatchTouchEvent, a finger moved ${TOUCH_DRAG}px upwards in 10 steps (Input.synthesizeScrollGesture's touch source`,
        "scrolls nothing in headless Edge, not even the transcript, so it cannot show a difference). (a) From a point on the card that",
        "operates nothing (inside .recording-player, no control under it): .notes-main's scrollTop is unchanged and the chip still",
        `aria-pressed="true". (b) From the card's padding, 5px inside its left edge: the same. (c) A touch drag of ${SCRUB_DRAG}px`,
        "rightwards on the scrubber (Input.dispatchTouchEvent from its thumb) moves the recording on by more than",
        `${SCRUB_MIN_S} s. (d) The control: from a point on the transcript's lines above the card, .notes-main's scrollTop moves and the`,
        "chip turns aria-pressed=\"false\"",
      ].join(" "),
    }, async () => {
      const schemes = {};
      const screenshots = [];
      const notesTop = "document.querySelector('.notes-main').scrollTop";
      const chip = async () => (await cdp.evaluate(snippets.followChipState(MINI))).pressed;
      /** A finger put down at `point`, moved `dy` px (negative is up) in 10 steps, and lifted. */
      const touchDrag = async (point, dy) => {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: point.x, y: point.y }] });
        for (let step = 1; step <= 10; step += 1) {
          await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: point.x, y: point.y + (dy * step) / 10 }] });
          await delay(16);
        }
        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
        await delay(400);
      };
      for (const scheme of SCHEMES) {
        await openNarrowTranscript(cdp);
        const drawn = await useScheme(cdp, scheme);
        await pressLine(cdp, CLICK_LINE);
        await waited(cdp, `!${noPlayingLine}`, "a line to play", 5_000);
        await scrollSettled(cdp, ".notes-main");
        await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 1 });
        try {
          // (a) A point on the card that operates nothing.
          const plain = await cdp.evaluate(`(() => {
            const card = document.querySelector(${JSON.stringify(`${MINI} .recording-player`)});
            const rect = card.getBoundingClientRect();
            for (let y = rect.top + 4; y < rect.bottom - 4; y += 6) for (let x = rect.left + 4; x < rect.right - 4; x += 12) {
              const hit = document.elementFromPoint(x, y);
              if (hit && card.contains(hit) && !hit.closest('button, input, select, a, [tabindex], [role="slider"]')) return { x, y, hit: (hit.className || hit.tagName).toString().slice(0, 40) };
            }
            return null;
          })()`);
          const cardBefore = { top: await cdp.evaluate(notesTop), follow: await chip() };
          if (plain !== null) await touchDrag(plain, -TOUCH_DRAG);
          const cardAfter = { top: await cdp.evaluate(notesTop), follow: await chip() };
          // (b) The card's own padding.
          const padding = await cdp.evaluate(`(() => {
            const mini = document.querySelector(${JSON.stringify(MINI)});
            const rect = mini.getBoundingClientRect();
            const x = rect.left + 5, y = (rect.top + rect.bottom) / 2;
            const hit = document.elementFromPoint(x, y);
            return { x, y, onCard: Boolean(hit && mini.contains(hit) && !hit.closest('button, input, select, a, [tabindex], [role="slider"]')) };
          })()`);
          if ((await chip()) !== "true") await cdp.evaluate(`document.querySelector(${JSON.stringify(`${MINI} .follow-chip`)}).click()`);
          await scrollSettled(cdp, ".notes-main");
          const padBefore = { top: await cdp.evaluate(notesTop), follow: await chip() };
          await touchDrag(padding, -TOUCH_DRAG);
          const padAfter = { top: await cdp.evaluate(notesTop), follow: await chip() };
          // (c) The scrubber, dragged by touch from its thumb.
          const scrub = await cdp.evaluate(`(() => {
            const range = document.querySelector(${JSON.stringify(`${MINI} input[aria-label="Recording position"]`)});
            const rect = range.getBoundingClientRect();
            const at = Number(range.value) / (Number(range.max) || 1);
            return { x: rect.left + at * rect.width, y: (rect.top + rect.bottom) / 2, right: rect.right };
          })()`);
          const timeBefore = (await cdp.evaluate(snippets.recordingAt(MINI))).time;
          const to = Math.min(scrub.x + SCRUB_DRAG, scrub.right - 2);
          await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: scrub.x, y: scrub.y }] });
          for (let step = 1; step <= 8; step += 1) {
            await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: scrub.x + ((to - scrub.x) * step) / 8, y: scrub.y }] });
            await delay(16);
          }
          await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
          await delay(300);
          const timeAfter = (await cdp.evaluate(snippets.recordingAt(MINI))).time;
          // (d) The control: the transcript's lines, above the card.
          if ((await chip()) !== "true") await cdp.evaluate(`document.querySelector(${JSON.stringify(`${MINI} .follow-chip`)}).click()`);
          await scrollSettled(cdp, ".notes-main");
          const lines = await cdp.evaluate(`(() => {
            const main = document.querySelector('.notes-main').getBoundingClientRect();
            const card = document.querySelector(${JSON.stringify(MINI)}).getBoundingClientRect();
            const x = main.left + main.width / 2, y = (main.top + card.top) / 2;
            return { x, y, onLines: Boolean(document.elementFromPoint(x, y)?.closest('.transcript')) };
          })()`);
          const linesBefore = { top: await cdp.evaluate(notesTop), follow: await chip() };
          await touchDrag(lines, -TOUCH_DRAG);
          const linesAfter = { top: await cdp.evaluate(notesTop), follow: await chip() };
          const shot = `21-touch-${scheme}-1000x720.png`;
          await cdp.screenshot(resolve(out, shot));
          screenshots.push(shot);
          const parts = {
            plainPoint: plain !== null,
            cardFollowFirst: cardBefore.follow === "true",
            cardStill: plain !== null && Math.abs(cardAfter.top - cardBefore.top) < 1,
            cardFollowOn: cardAfter.follow === "true",
            paddingOnCard: padding.onCard,
            paddingStill: Math.abs(padAfter.top - padBefore.top) < 1,
            paddingFollowOn: padAfter.follow === "true",
            scrubbed: timeAfter - timeBefore > SCRUB_MIN_S,
            linesPoint: lines.onLines,
            linesScrolled: Math.abs(linesAfter.top - linesBefore.top) >= 1,
            linesLetGo: linesBefore.follow === "true" && linesAfter.follow === "false",
          };
          schemes[scheme] = {
            drawn,
            card: { point: plain, before: { ...cardBefore, top: round(cardBefore.top) }, after: { ...cardAfter, top: round(cardAfter.top) } },
            padding: { point: { ...padding, x: round(padding.x), y: round(padding.y) }, before: { ...padBefore, top: round(padBefore.top) }, after: { ...padAfter, top: round(padAfter.top) } },
            scrub: { from: round(timeBefore), to: round(timeAfter) },
            lines: { point: { ...lines, x: round(lines.x), y: round(lines.y) }, before: { ...linesBefore, top: round(linesBefore.top) }, after: { ...linesAfter, top: round(linesAfter.top) } },
            failed: Object.entries(parts).filter(([, ok]) => !ok).map(([name]) => name),
            matches: Object.values(parts).every(Boolean),
          };
        } finally {
          await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
          await cdp.evaluate(`document.querySelector(${JSON.stringify(`${MINI} audio`)})?.pause()`);
        }
      }
      return {
        measured: { schemes },
        matches: SCHEMES.every((scheme) => schemes[scheme].matches),
        screenshots,
      };
    });

    const markdown = renderMarkdown(report);
    await writeFile(resolve(out, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
    await writeFile(resolve(out, "report.md"), markdown);
    process.stdout.write(markdown);
    return report;
  } finally {
    try {
      await cdp?.close();
    } finally {
      await killBrowser(browser?.child);
    }
  }
}

if (isMain) {
  try {
    const options = parseShellArgs(process.argv.slice(2));
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "transcript-column.mjs")}\n`);
    else {
      const failed = failedChecks(await runTranscriptColumn(options));
      // The run completed; a check measured false still fails it, so a wrapper or CI step sees it.
      if (failed.length) {
        console.error(`transcript-column: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`transcript-column failed: ${error.message}`);
    process.exitCode = 1;
  }
}
