import assert from "node:assert/strict";
import test from "node:test";
import type { ActivityRecord, ActivitySnapshot } from "../src/generated/ipc-types.js";
import { actionFor, describeActivity, groupActivity, refreshInterval } from "../src/lib/activity.js";

const base: ActivityRecord = {
  kind: "import", operation: "attempt", stage: "interrupted", noteId: null, title: null,
  destination: null, completed: null, total: null, updatedAt: "",
};
const snapshot: ActivitySnapshot = {
  records: [base], meeting: "idle", finalisation: { revision: 1, progress: null },
};

test("a retry navigates with a single-use attempt id only, a success requires its surviving note", () => {
  assert.deepEqual(actionFor(base)?.target, { view: "notes-upload", retryOf: "attempt" });
  assert.equal(actionFor({ ...base, stage: "succeeded" }), null);
  assert.deepEqual(actionFor({ ...base, stage: "succeeded", noteId: 25 })?.target, { view: "notes", noteId: 25 });
  assert.deepEqual(actionFor({ ...base, kind: "summary", noteId: 25 })?.target, { view: "notes", noteId: 25, summaryFocus: true });
  assert.deepEqual(actionFor({ ...base, kind: "download", destination: "text" })?.target, { view: "local-llm" });
  assert.equal(actionFor({ ...base, kind: "download", destination: "__proto__" }), null);
});

test("byte counters describe the current file and never imply overall completion", () => {
  const file: ActivityRecord = { ...base, kind: "download", stage: "downloading", completed: 4096 };
  assert.equal(describeActivity(file), "Downloading · 4.0 KiB for this file");
  assert.equal(describeActivity({ ...file, total: 1024 }), describeActivity(file));
  assert.equal(describeActivity({ ...file, total: 16384 }), "Downloading · 4.0 KiB of 16.0 KiB for this file");
  assert.equal(describeActivity({ ...file, stage: "verifying" }), "Verifying");
  assert.equal(describeActivity({ ...file, stage: "succeeded" }), "Download complete");
});

test("interrupted work stays separate from active jobs, recovery candidates and completed notes", () => {
  const busy: ActivitySnapshot = { ...snapshot, records: [
    base, { ...base, kind: "meeting", stage: "succeeded", noteId: 2 },
    { ...base, kind: "summary", stage: "processing", noteId: 2, completed: 1, total: 3 },
  ] };
  const group = groupActivity(busy, 2, null);
  assert.equal(group.count("attention"), 3);
  assert.equal(group.count("running"), 1);
  assert.equal(group.count("recent"), 1);
  assert.equal(groupActivity({ ...snapshot, meeting: "stalled" }, 0, null).count("attention"), 2);
  assert.ok(refreshInterval(busy, null) < refreshInterval(snapshot, null));
  assert.ok(refreshInterval({ ...snapshot, meeting: "finishing" }, null) < refreshInterval(snapshot, null));
});
