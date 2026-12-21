import assert from "node:assert/strict";
import test from "node:test";
import type { ActivityRecord, ActivitySnapshot } from "../src/generated/ipc-types.js";
import { actionFor, describeActivity, groupActivity, homeActivity, refreshInterval } from "../src/lib/activity.js";

const base: ActivityRecord = {
  kind: "import", operation: "attempt", stage: "interrupted", noteId: null, title: null,
  destination: null, completed: null, total: null, updatedAt: "",
};
const snapshot: ActivitySnapshot = {
  records: [base], meeting: "idle", finalisation: { revision: 1, progress: null },
};
const idle: ActivitySnapshot = { ...snapshot, records: [] };
const transcribing: ActivityRecord = { ...base, stage: "transcribing", title: "Private file.wav" };

test("Home hides an empty list and keeps only a link for completed work", () => {
  assert.equal(homeActivity(idle, 0, null), null);
  assert.equal(homeActivity({ ...snapshot, records: [{ ...base, stage: "succeeded", noteId: 7 }] }, 0, null), "recent");
  const share = { operationId: "op", direction: "import", bytesProcessed: 0, preview: null, folderId: null, savedTo: null, error: null };
  assert.equal(homeActivity(idle, 0, { ...share, stage: "cancelled" }), null);
  assert.equal(homeActivity(idle, 0, { ...share, stage: "succeeded" }), "recent");
  assert.deepEqual(homeActivity(idle, 0, { ...share, stage: "awaiting-confirmation" }),
    { headline: "Review folder import", detail: "" });
});

test("Home describes running work without naming the file, model or note", () => {
  const single = { ...snapshot, records: [transcribing] };
  assert.deepEqual(homeActivity(single, 0, null), { headline: "Transcribing 1 recording", detail: "" });
  assert.deepEqual(homeActivity({ ...single, records: [transcribing, { ...transcribing, operation: "two" }] }, 0, null),
    { headline: "Transcribing 2 recordings", detail: "" });
  assert.deepEqual(homeActivity({ ...single, meeting: "recording" }, 0, null),
    { headline: "2 tasks in progress", detail: "" });
  assert.deepEqual(homeActivity({ ...idle, meeting: "recording" }, 0, null),
    { headline: "Recording a meeting", detail: "" });
  const progress = { operationId: 8, kind: "recovery", stage: "saving-note", elapsedSeconds: 2 } as const;
  assert.deepEqual(homeActivity({ ...idle, finalisation: { revision: 2, progress } }, 0, null),
    { headline: "Recovering a meeting", detail: "" });
});

test("Home puts recovery and review ahead of progress and omits completed counts", () => {
  const review: ActivityRecord = { ...base, kind: "recognition", stage: "ready", title: "Private meeting" };
  const mixed = { ...snapshot, records: [transcribing, review, { ...base, stage: "succeeded" }] };
  assert.deepEqual(homeActivity(mixed, 1, null), {
    headline: "1 interrupted recording to recover", detail: "1 other item needs attention · 1 in progress",
  });
  assert.deepEqual(homeActivity(mixed, 0, null), { headline: "1 transcript to review", detail: "1 in progress" });
  assert.deepEqual(homeActivity(snapshot, 0, null), { headline: "1 import to retry", detail: "" });
  assert.deepEqual(homeActivity({ ...idle, meeting: "stalled" }, 0, null),
    { headline: "Check your meeting recording", detail: "" });
});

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
