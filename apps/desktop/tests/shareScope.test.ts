import test from "node:test";
import assert from "node:assert/strict";
import { includedBytes, presetOf, presets, sharingSelection } from "../src/lib/folderSharing.js";

const meeting = {
  id: 1, title: "Test", recordingBytes: 44, recordingMissing: false, textBytes: 139,
  personalBytes: 10, summaryBytes: 9, transcriptBytes: 80, sourceBytes: 40,
};
const unsummarized = { ...meeting, id: 2, summaryBytes: 0, sourceBytes: 0, recordingMissing: true, recordingBytes: 0 };
const privateNote = { ...unsummarized, id: 3, transcriptBytes: 0, recordingMissing: false };
const notes = [meeting, unsummarized, privateNote];
const all = new Set([1, 2, 3]);

test("summary-only selection omits entire notes without summaries, including metadata and audio", () => {
  const choice = sharingSelection(notes, presets["Summary only"], all);
  assert.deepEqual(choice.ids, [1]);
  assert.equal(choice.bytes, 9);
  assert.equal(choice.skipped, 2);
  assert.deepEqual(choice.contents, ["Summaries"]);
  assert.equal(choice.missing, false);
  assert.equal(sharingSelection([privateNote], presets["Summary only"], all).ids.length, 0);
});

test("Standard and Everything require different private content decisions", () => {
  const standard = sharingSelection(notes, presets.Standard, all);
  assert.deepEqual(standard.ids, [1, 2]);
  assert.equal(standard.bytes, 209);
  assert.equal(standard.missing, false);
  assert.deepEqual(standard.contents, ["Summaries", "Transcripts"]);
  const whole = sharingSelection(notes, presets.Everything, all);
  assert.deepEqual(whole.ids, [1,2,3]);
  assert.equal(whole.missing, true);
  assert.equal(includedBytes(meeting, presets.Everything), 183);
  assert.equal(presetOf({ ...presets.Everything, personalNotes: false }), null);
  const omitMissing = sharingSelection(notes, presets.Everything, new Set([1,3]));
  assert.equal(omitMissing.missing, false);
  assert.deepEqual(omitMissing.ids, [1,3]);
});

test("only effective choices leave the current folder, including after switching folders", () => {
  assert.deepEqual(sharingSelection(notes, presets.Everything, new Set([3])).effective, {
    personalNotes: true, summaries: false, transcripts: false, recordings: false,
  });
  assert.equal(sharingSelection([{ ...meeting, id: 4 }], presets.Everything, all).ids.length, 0);
  assert.equal(sharingSelection(notes, { ...presets["Summary only"], summaries: false }, all).ids.length, 0);
});
