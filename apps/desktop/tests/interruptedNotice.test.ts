/**
 * The window's notice for a meeting that was cut short.
 *
 * A meeting whose application ended during Stop has no note, and the only
 * place that said its recording was still there was a row on the Meetings
 * page. Read from Notes, the meeting looked deleted.
 */
import assert from "node:assert/strict";
import test from "node:test";

import { earlierRecordingsNotice, interruptedMeta, interruptedNotice } from "../src/lib/interruptedNotice.js";

const recording = (unfinished: boolean, hasNotes = false, noteId: number | null = null) => ({ storageKey: "20261117-090000-a.wav", hasNotes, title: null, unfinished, noteId });

test("nothing is raised when no meeting was cut short", () => {
  assert.equal(interruptedNotice([]), null);
});

test("a recording left with no note on purpose is not raised from every screen", () => {
  assert.equal(interruptedNotice([recording(false, true)]), null);
});

test("a meeting cut short says what is kept, typed notes included when there are some", () => {
  assert.equal(
    interruptedNotice([recording(true)]),
    "A meeting was cut short before it was saved. Its recording is kept on this computer.",
  );
  assert.equal(
    interruptedNotice([recording(true, true), recording(false)]),
    "A meeting was cut short before it was saved. Its recording and typed notes are kept on this computer.",
  );
});

test("several are counted", () => {
  assert.equal(
    interruptedNotice([recording(true), recording(true)]),
    "2 meetings were cut short before they were saved. Their recordings are kept on this computer.",
  );
  assert.equal(
    interruptedNotice([recording(true), recording(true, true)]),
    "2 meetings were cut short before they were saved. Their recordings and typed notes are kept on this computer.",
  );
});

test("an interrupted row says it is kept, not that it was never transcribed", () => {
  assert.equal(interruptedMeta(recording(true)), "Not a note yet · recording kept");
  assert.equal(interruptedMeta(recording(false, true)), "Not a note yet · recording kept · typed notes kept");
});

test("the recordings with no note are counted in one line (KNEG-575)", async () => {
  const { unfinishedSummary, UNFINISHED_SHOWN_OPEN } = await import("../src/lib/interruptedNotice.js");
  assert.equal(unfinishedSummary(1), "1 unfinished recording");
  assert.equal(unfinishedSummary(24), "24 unfinished recordings");
  assert.equal(UNFINISHED_SHOWN_OPEN, 3);
});

test("a meeting saved at Stop says its note holds what was saved", () => {
  assert.equal(interruptedNotice([recording(true, true, 1)]), "A meeting was cut short before its whole recording was transcribed. Its note holds what was saved when it stopped, and its recording is kept on this computer.");
  assert.equal(interruptedNotice([recording(true, false, 1), recording(true, true, 2), recording(false)]), "2 meetings were cut short before their whole recordings were transcribed. Their notes hold what was saved when they stopped, and their recordings are kept on this computer.");
  assert.equal(interruptedMeta(recording(true, true, 1)), "Saved as a note · whole recording not transcribed");
  assert.equal(interruptedMeta(recording(false, false, 1)), "Saved as a note · whole recording not transcribed");
});

test("mixed interrupted meetings distinguish a missing note from a missing whole transcript", () => {
  assert.equal(interruptedNotice([recording(true), recording(true, true, 1)]), "2 meetings were cut short before they finished saving: 1 with no note yet, 1 with a note that lacks the whole transcript. Their recordings are kept on this computer.");
  assert.equal(interruptedNotice([recording(true, true), recording(true, false, 1), recording(false, true, 2)]), "2 meetings were cut short before they finished saving: 1 with no note yet, 1 with a note that lacks the whole transcript. Their recordings and typed notes are kept on this computer.");
});

test("earlier recordings distinguish no note from a note without its whole transcript", () => {
  assert.equal(earlierRecordingsNotice([recording(false)]), "A recording from an earlier session has no note.");
  assert.equal(earlierRecordingsNotice([recording(false), recording(false, true)]), "2 recordings from earlier sessions have no note.");
  assert.equal(earlierRecordingsNotice([recording(false, true, 1)]), "A recording from an earlier session was not transcribed whole.");
  assert.equal(earlierRecordingsNotice([recording(false, true, 1), recording(false, false, 2)]), "2 recordings from earlier sessions were not transcribed whole.");
  assert.equal(earlierRecordingsNotice([recording(false), recording(false, false, 1)]), "2 recordings from earlier sessions are waiting: 1 with no note, 1 not transcribed whole.");
});
