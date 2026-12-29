import assert from "node:assert/strict";
import test from "node:test";
import type { TranscriptRow } from "../src/generated/ipc-types.js";
import { asShown, movedSentence, movesAny, moveTarget, newNameSuggestions, noteSpeakers, wholeSpeaker } from "../src/lib/speakerMoves.js";

const row = (index: number, speakerId: string | null, speaker: string | null, moved = false): TranscriptRow => ({
  index, startSeconds: index * 5, endSeconds: index * 5 + 4, speaker, speakerId, moved, text: `line ${index}`, words: [],
});
const rows = [
  row(0, "speaker_0", "Axel"),
  row(1, "speaker_1", "Speaker 2"),
  row(2, "speaker_0", "Axel"),
  row(3, null, "You"),
  row(4, "added_1", "Anna", true),
];
const speakers = noteSpeakers(rows);

test("the note's speakers are those with an id, in the order they speak", () => {
  assert.deepEqual(speakers, [
    { id: "speaker_0", name: "Axel", lines: 2 },
    { id: "speaker_1", name: "Speaker 2", lines: 1 },
    { id: "added_1", name: "Anna", lines: 1 },
  ]);
});

test("every line of a speaker is offered only when they have all the chosen lines and more", () => {
  assert.equal(wholeSpeaker(rows, [rows[0]!])?.id, "speaker_0");
  assert.equal(wholeSpeaker(rows, [rows[0]!, rows[2]!]), null);
  assert.equal(wholeSpeaker(rows, [rows[0]!, rows[1]!]), null);
  assert.equal(wholeSpeaker(rows, [rows[3]!]), null);
  assert.equal(wholeSpeaker(rows, []), null);
});

test("a typed name is the speaker who has it, and someone new otherwise", () => {
  assert.deepEqual(moveTarget("  speaker   2 ", null, speakers), { kind: "speaker", id: "speaker_1" });
  assert.deepEqual(moveTarget(" Bodil  Ek ", null, speakers), { kind: "new", name: "Bodil Ek" });
  assert.equal(moveTarget("   ", null, speakers), null);
});

test("a pill is its own speaker when two share a name", () => {
  const twins = [...speakers, { id: "speaker_5", name: "Anna", lines: 3 }];
  assert.deepEqual(moveTarget("Anna", "speaker_5", twins), { kind: "speaker", id: "speaker_5" });
});

test("a move that changes nothing is not offered", () => {
  assert.equal(movesAny([rows[0]!], { kind: "speaker", id: "speaker_0" }), false);
  assert.equal(movesAny([rows[0]!, rows[1]!], { kind: "speaker", id: "speaker_0" }), true);
  assert.equal(movesAny([rows[0]!], { kind: "detected" }), false);
  assert.equal(movesAny([rows[0]!, rows[4]!], { kind: "detected" }), true);
  assert.equal(movesAny([rows[0]!], { kind: "new", name: "Bodil" }), true);
  assert.equal(movesAny([rows[0]!], null), false);
});

test("names already in the note are not suggested for someone new", () => {
  assert.deepEqual(newNameSuggestions("", ["anna", "Bodil", "Carl"], speakers), ["Bodil", "Carl"]);
  assert.deepEqual(newNameSuggestions("ca", ["Bodil", "Carl"], speakers), ["Carl"]);
});

test("the lines are sent as they are shown", () => {
  assert.deepEqual(asShown([rows[3]!]), [{ index: 3, speakerId: null, text: "line 3" }]);
});

test("what was done is said with the name on the screen", () => {
  assert.equal(movedSentence(1, { kind: "speaker", id: "speaker_1" }, speakers), "Moved 1 line to Speaker 2.");
  assert.equal(movedSentence(3, { kind: "new", name: "Bodil" }, speakers), "Moved 3 lines to Bodil.");
  assert.equal(movedSentence(2, { kind: "detected" }, speakers), "Put 2 lines back to the detected speaker.");
});
