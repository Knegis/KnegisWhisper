import assert from "node:assert/strict";
import test from "node:test";
import {
  CARD_CLEARANCE,
  APP_SCROLL_IDLE_MS,
  GLIDE_START_FRAMES,
  GLIDE_STILL_FRAMES,
  GlideWatch,
  RevealQueue,
  ScrollOwnership,
  followBand,
  inBand,
  keyReleasesFollow,
} from "../src/lib/followScroll.js";

test("only a reveal owns scrolls, renewed until 150 ms of inactivity", () => {
  const ownership = new ScrollOwnership();
  assert.equal(ownership.scroll(0), false);
  ownership.begin(10);
  assert.equal(ownership.scroll(100), true);
  assert.equal(ownership.scroll(200), true);
  assert.equal(ownership.scroll(200 + APP_SCROLL_IDLE_MS), false);
});

test("scrollend or user input ends a reveal immediately, including during its glide", () => {
  const ownership = new ScrollOwnership();
  ownership.begin(10);
  ownership.ended();
  assert.equal(ownership.scroll(11), false);
  ownership.begin(20);
  assert.equal(ownership.scroll(21), true);
  ownership.interrupted();
  assert.equal(ownership.scroll(22), false);
  ownership.begin(30);
  assert.equal(ownership.scroll(31), true);
});

test("a glide is over once its scroller has held still for three frames after moving", () => {
  const watch = new GlideWatch(1000);
  assert.equal(watch.frame(1000), false, "not started yet");
  assert.equal(watch.frame(1040), false);
  assert.equal(watch.frame(1120), false);
  // Stopped short: three still frames end it, wherever it is.
  assert.equal(watch.frame(1120), false);
  assert.equal(watch.frame(1120), false);
  assert.equal(watch.frame(1120), true);
  assert.equal(GLIDE_STILL_FRAMES, 3);
});

test("a glide that moves again before three still frames is not over; its slowest frames count as still", () => {
  const watch = new GlideWatch(0);
  assert.equal(watch.frame(30), false);
  assert.equal(watch.frame(30), false);
  assert.equal(watch.frame(30), false);
  assert.equal(watch.frame(60), false, "moving again");
  assert.equal(watch.frame(60.3), false, "under half a pixel: still");
  assert.equal(watch.frame(60.4), false);
  assert.equal(watch.frame(60.4), true);
});

test("a glide that never moves is over after six frames", () => {
  const watch = new GlideWatch(500);
  for (let frame = 1; frame < GLIDE_START_FRAMES; frame += 1) assert.equal(watch.frame(500), false, `frame ${frame}`);
  assert.equal(watch.frame(500), true);
  assert.equal(GLIDE_START_FRAMES, 6);
});

test("one reveal waits at a time: the latest, taken once its line can be shown", () => {
  const queue = new RevealQueue();
  assert.equal(queue.take(() => true), null);
  queue.push({ index: 3, block: "center" });
  queue.push({ index: 7, block: "nearest", behavior: "instant" });
  assert.equal(queue.count, 2);
  assert.equal(queue.take(() => false), null, "a hidden line waits");
  const shown = queue.take((index) => index === 7);
  assert.equal(shown?.index, 7);
  assert.equal(shown?.block, "nearest");
  assert.equal(shown?.behavior, "instant");
  assert.equal(queue.take(() => true), null, "taken once");
  assert.equal(queue.count, 2, "the count is of reveals asked for, not shown");
});

test("a reveal that overtakes one still waiting runs that one's then first, once", () => {
  const queue = new RevealQueue();
  const ran: string[] = [];
  queue.push({ index: 1, block: "nearest", then: () => ran.push("source") });
  queue.push({ index: 2, block: "center" });
  queue.push({ index: 3, block: "center", then: () => ran.push("follow") });
  queue.take(() => true)?.then?.();
  assert.deepEqual(ran, ["source", "follow"]);
  queue.push({ index: 4, block: "center", then: () => ran.push("later") });
  queue.take(() => true)?.then?.();
  assert.deepEqual(ran, ["source", "follow", "later"], "a shown reveal's then is not run again");
});

test("with focus on the page or the scroller, every scrolling key lets go, and no other key does", () => {
  for (const key of ["PageUp", "PageDown", "Home", "End", "ArrowUp", "ArrowDown", " "]) {
    assert.equal(keyReleasesFollow(key, "page", false), true, key);
  }
  for (const key of ["ArrowLeft", "ArrowRight", "Enter", "Tab", "Escape", "a"]) {
    assert.equal(keyReleasesFollow(key, "page", false), false, key);
  }
});

test("from a button or line inside the scroller, the scrolling keys let go but Space, which presses the button", () => {
  for (const key of ["PageUp", "PageDown", "Home", "End", "ArrowUp", "ArrowDown"]) {
    assert.equal(keyReleasesFollow(key, "inside", false), true, key);
  }
  assert.equal(keyReleasesFollow(" ", "inside", false), false);
});

test("a key the page handled itself, or one pressed elsewhere, never lets go", () => {
  assert.equal(keyReleasesFollow("PageDown", "page", true), false);
  assert.equal(keyReleasesFollow("ArrowDown", "inside", true), false);
  assert.equal(keyReleasesFollow("PageDown", "elsewhere", false), false);
  assert.equal(keyReleasesFollow(" ", "elsewhere", false), false);
});

test("followBand reserves the entire visible sidebar above the player", () => {
  const band = followBand({ top: 62, bottom: 565 }, 36, null);
  assert.deepEqual(band, { top: 98, bottom: 565 });
  assert.equal(inBand({ top: 519, bottom: 545 }, band), true);
  assert.equal(inBand({ top: 550, bottom: 575 }, band), false);
});

test("followBand leaves room for the sticky inline player and its clearance", () => {
  assert.equal(CARD_CLEARANCE, 24);
  assert.deepEqual(followBand({ top: 39, bottom: 900 }, 52, 104), { top: 91, bottom: 772 });
  // Without a recording the inline layout keeps just the clearance.
  assert.deepEqual(followBand({ top: 0, bottom: 500 }, 52, 0), { top: 52, bottom: 476 });
});

test("inBand: wholly inside, within a pixel of either edge for rounding; a line past an edge or taller than the band is not", () => {
  const band = { top: 91, bottom: 772 };
  assert.equal(inBand({ top: 300, bottom: 328 }, band), true);
  assert.equal(inBand({ top: 91, bottom: 772 }, band), true);
  assert.equal(inBand({ top: 90.5, bottom: 772.5 }, band), true);
  assert.equal(inBand({ top: 89, bottom: 117 }, band), false);
  assert.equal(inBand({ top: 750, bottom: 778 }, band), false);
  assert.equal(inBand({ top: 80, bottom: 800 }, band), false);
  // A hidden line -- in a closed section -- measures as an empty box at the origin.
  assert.equal(inBand({ top: 0, bottom: 0 }, band), false);
});
