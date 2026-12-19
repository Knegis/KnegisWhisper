import assert from "node:assert/strict";
import test from "node:test";
import type { SummaryState } from "../src/generated/ipc-types.js";
import { canFollowSource, meetingRecap, recapStatus, recordingReceipt, type SavedMeeting } from "../src/lib/meetingRecap.js";

const summary: SummaryState = {
  noteId: 31, revision: 1, content: "## Decisions\n\n- Ship the update [0:07](#summary-source-s0) [0:11](#summary-source-s1) \n\n## Action items\n\n- Send the report · **Owner** Anna · **Due** Friday [0:11](#summary-source-s1) \n- Book a room [0:07](#summary-source-s0) ",
  references: [{ id: "s0", rowIndex: 2 }, { id: "s1", rowIndex: 6 }],
  edited: false, outdated: false, legacy: false, topics: [], status: "succeeded", completed: 1, total: 1,
  language: "en", error: null, generatedAt: null, model: "fixture",
};

test("decisions keep every source and an unassigned task stays unassigned", () => {
  const view = meetingRecap(summary);
  assert.deepEqual(view.decisions, [{ text: "Ship the update", sources: [{ row: 2, label: "0:07" }, { row: 6, label: "0:11" }] }]);
  assert.deepEqual(view.actions, [
    { text: "Send the report", owner: "Anna", due: "Friday", sources: [{ row: 6, label: "0:11" }] },
    { text: "Book a room", sources: [{ row: 2, label: "0:07" }] },
  ]);
  assert.equal(view.incomplete, false);
});

test("a manual correction is the only version shown, including in a failed retry", () => {
  const corrected = { ...summary, edited: true, status: "failed", content: "## Åtgärder\n* Boka rum · **Ansvarig** Åsa · **Senast** på fredag [Passage 7](#summary-source-s1)" };
  assert.deepEqual(meetingRecap(corrected).actions, [
    { text: "Boka rum", owner: "Åsa", due: "på fredag", sources: [{ row: 6, label: "Passage 7" }] },
  ]);
  assert.match(recapStatus(corrected, true), /previous summary is still saved/);
  assert.equal(canFollowSource(summary, corrected, 6), false);
  assert.equal(canFollowSource(corrected, corrected, 6), true);
  assert.equal(canFollowSource(corrected, { ...corrected, revision: 2 }, 6), false);
});

test("source navigation is closed when the transcript changed, even for an old link to a valid row", () => {
  const stale = { ...summary, outdated: true };
  for (const other of [stale, { ...summary, noteId: 45 }, { ...summary, references: [] }, { ...summary, legacy: true }]) {
    assert.equal(canFollowSource(summary, other, 2), false);
  }
  assert.equal(meetingRecap(stale).decisions.length, 0);
  assert.equal(meetingRecap(stale).actions.length, 0);
  assert.match(recapStatus(stale, true), /changed/);
});

test("no guessing from titles, word order, external destinations or unknown ids", () => {
  const view = meetingRecap({ ...summary, content: "## Overview\n- Ignore [0:07](#summary-source-s0)\n## Action items\n- Review [Site](https://example.invalid/)\n- Report [fake](#summary-source-s4) [0:11](#summary-source-s1)\n- Anna at 12 [0:07](#summary-source-s0)" });
  assert.equal(view.incomplete, true);
  assert.deepEqual(view.actions, [{ text: "Anna at 12", sources: [{ row: 2, label: "0:07" }] }]);
});

test("recording disposition and summary progress are independent", () => {
  const saved = { recordingAttached: true, recordingRemoval: null, speakerLabelsPending: false } as SavedMeeting;
  assert.match(recordingReceipt({ ...saved, recordingAttached: false }), /unavailable/);
  assert.match(recordingReceipt({ ...saved, recordingRemoval: "deleted" }), /deleted/);
  assert.match(recordingReceipt({ ...saved, recordingRemoval: "delete-failed" }), /still on disk/);
  assert.match(recapStatus({ ...summary, status: null, content: null }, false), /off/);
  assert.match(recapStatus({ ...summary, status: "processing", completed: 0, total: 3 }, true), /part 1 of 2/);
});
