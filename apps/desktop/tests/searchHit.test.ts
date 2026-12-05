/**
 * `hitMeta`: a search hit in a meeting transcript says when its words were
 * said, on the recording's clock, before its snippet (KNEG-406).
 */
import assert from "node:assert/strict";
import test from "node:test";

import type { SearchHit, SearchHitRow } from "../src/generated/ipc-types.js";
import { hitMeta } from "../src/lib/searchHit.js";

const hit = (transcriptRow: SearchHitRow | null): SearchHit => ({ id: 1, title: "Weekly", snippet: "the [budget] was agreed", transcriptRow });

test("a transcript hit's time is the player's clock, before the snippet", () => {
  assert.equal(hitMeta(hit({ index: 3, startSeconds: 760.4, speaker: null })), "12:40 · the [budget] was agreed");
  assert.equal(hitMeta(hit({ index: 3, startSeconds: 3725, speaker: null })), "1:02:05 · the [budget] was agreed");
});

test("a row with no time, or no row, is the snippet alone", () => {
  assert.equal(hitMeta(hit({ index: 3, startSeconds: null, speaker: null })), "the [budget] was agreed");
  assert.equal(hitMeta(hit(null)), "the [budget] was agreed");
});

test("a row whose speaker somebody named says who, before the snippet", () => {
  // KNEG-538: a search for a name shows the name it was found by.
  assert.equal(hitMeta(hit({ index: 3, startSeconds: 760.4, speaker: "Anna Berg" })), "12:40 · Anna Berg: the [budget] was agreed");
  assert.equal(hitMeta(hit({ index: 3, startSeconds: null, speaker: "Anna Berg" })), "Anna Berg: the [budget] was agreed");
});

test("lines found by meaning that a words hit already points at are not listed twice (KNEG-73)", async () => {
  const { meaningOptions } = await import("../src/lib/searchHit.js");
  const words = [hit({ index: 4, startSeconds: 20, speaker: null }), { ...hit(null), id: 2 }];
  const meaning = [
    { noteId: 1, rowIndex: 4, title: "Weekly", startSeconds: 20, text: "same row", score: 0.7 },
    { noteId: 1, rowIndex: 9, title: "Weekly", startSeconds: 45, text: "another row", score: 0.6 },
    { noteId: 2, rowIndex: 0, title: "Other", startSeconds: null, text: "note hit by its notes, row still new", score: 0.5 },
  ];
  assert.deepEqual(meaningOptions(words, meaning).map((m) => `${m.noteId}:${m.rowIndex}`), ["1:9", "2:0"]);
});
