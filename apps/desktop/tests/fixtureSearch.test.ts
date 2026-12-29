import assert from "node:assert/strict";
import test from "node:test";
import type { TranscriptRow } from "../src/generated/ipc-types.js";
import { fixtureSearch, type FixtureSearchNote } from "../src/lib/fixtureSearch.js";

const note = (id: number, content = "", title = "Meeting"): FixtureSearchNote => ({ id, title, content });
const row = (index: number, speaker: string | null, text: string): TranscriptRow => ({
  index, startSeconds: index * 5, endSeconds: index * 5 + 4,
  speaker, speakerId: null, moved: false, text, words: [],
});
const rows = [
  row(0, "Anna Berg", "Let us begin."),
  row(1, "Bo", "The budget and deadline."),
  row(2, "Anna Berg", "Our Budget is ready."),
];

test("a name alone finds the speaker's first row with an unmarked snippet", () => {
  assert.deepEqual(fixtureSearch([note(1)], () => rows, "  ANNA  "), [{
    id: 1, title: "Meeting", snippet: "Let us begin.",
    transcriptRow: { index: 0, startSeconds: 0, speaker: "Anna Berg" },
  }]);
});

test("a name and word find that speaker's matching row and mark the word", () => {
  assert.deepEqual(fixtureSearch([note(1)], () => rows, "anna \t budget"), [{
    id: 1, title: "Meeting", snippet: "Our [Budget] is ready.",
    transcriptRow: { index: 2, startSeconds: 10, speaker: "Anna Berg" },
  }]);
  assert.deepEqual(fixtureSearch([note(1)], () => rows, "anna deadline"), []);
});

test("generated speaker labels are not names, including on text hits", () => {
  for (const speaker of ["You", "Others", "Unknown speaker", "Speaker 2", null]) {
    const transcript = [row(0, speaker, "Budget ready.")];
    if (speaker !== null) {
      assert.deepEqual(fixtureSearch([note(1)], () => transcript, speaker), []);
    }
    assert.deepEqual(fixtureSearch([note(1)], () => transcript, "budget")[0]?.transcriptRow,
      { index: 0, startSeconds: 0, speaker: null });
  }
});

test("speaker hits come first in list order and notes found both ways appear once", () => {
  const notes = [note(1, "Anna attended."), note(2, "Anna spoke."), note(3)];
  const hits = fixtureSearch(notes, (id) => id === 1 ? [] : rows, "anna");
  assert.deepEqual(hits.map((hit) => hit.id), [2, 3, 1]);
  assert.equal(hits[0]?.transcriptRow?.speaker, "Anna Berg");
  assert.equal(hits[2]?.transcriptRow, null);
});

test("note-level matches prefer content, then title, then the first matching row", () => {
  const notes = [note(1, "A BUDGET note.", "Budget"), note(2, "Summary", "Budget"), note(3)];
  assert.deepEqual(fixtureSearch(notes, () => rows, "budget"), [
    { id: 1, title: "Budget", snippet: "A [BUDGET] note.", transcriptRow: null },
    { id: 2, title: "Budget", snippet: "Summary", transcriptRow: null },
    { id: 3, title: "Meeting", snippet: "The [budget] and deadline.",
      transcriptRow: { index: 1, startSeconds: 5, speaker: "Bo" } },
  ]);
  assert.deepEqual(fixtureSearch([note(1, "A budget note.")], () => [], "budget note")[0]?.snippet,
    "A [budget note].");
});

test("snippets mark the first query word in text with at most 35 characters on either side", () => {
  const text = `${"x".repeat(40)}budget then anna${"y".repeat(40)}`;
  assert.equal(fixtureSearch([note(1)], () => [row(0, "Anna Berg", text)], "anna budget")[0]?.snippet,
    `${"x".repeat(23)}budget then [anna]${"y".repeat(35)}`);
  assert.equal(fixtureSearch([note(1)], () => [row(0, "Anna Berg", "x".repeat(100))], "anna")[0]?.snippet,
    "x".repeat(90));
});

test("empty and whitespace queries find nothing", () => {
  for (const query of ["", " \t\n "]) {
    assert.deepEqual(fixtureSearch([note(1, "Anna")], () => rows, query), []);
  }
});
