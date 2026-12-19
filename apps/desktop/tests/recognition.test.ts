import assert from "node:assert/strict";
import test from "node:test";
import { actionFor, groupOfActivity } from "../src/lib/activity.js";
import { jobMessage, reviewTime, supportedLanguage } from "../src/lib/recognition.js";
import type { RecognitionJob } from "../src/generated/ipc-types.js";

const job: RecognitionJob = { operation: "123", model: "base", language: "sv", stage: "processing", reason: null, deleteAfter: false };

test("a local language is explicit, a Swedish specialist is offered for Swedish only", () => {
  assert.ok(supportedLanguage("base", "en"));
  assert.ok(supportedLanguage("base", "sv"));
  assert.ok(supportedLanguage("kb-whisper-small", "sv"));
  assert.ok(!supportedLanguage("kb-whisper-small", "en"));
  assert.ok(!supportedLanguage("base", "sv,fr"));
  assert.ok(!supportedLanguage("base", ""));
  assert.equal(reviewTime(126.9), "2:06");
});

test("re-transcription needs review until a specific result is accepted", () => {
  assert.match(jobMessage(job), /Swedish/);
  assert.match(jobMessage({ ...job, stage: "failed", reason: "changed" }), /changed/);
  assert.match(jobMessage({ ...job, stage: "failed", reason: "empty" }), /No speech/);
  assert.equal(groupOfActivity("ready"), "attention");
  const action = actionFor({ ...job, kind: "recognition", stage: "ready", destination: "sv", title: "Test", noteId: 99, completed: null, total: null, updatedAt: "" });
  assert.deepEqual(action?.target, { view: "notes", noteId: 99, recognitionFocus: true });
});
