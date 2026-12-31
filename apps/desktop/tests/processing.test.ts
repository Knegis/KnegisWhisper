import assert from "node:assert/strict";
import test from "node:test";
import type { ProcessingStatus, ProcessingStep } from "../src/generated/ipc-types.js";
import { dictationProcessing, processingFor, processingMode } from "../src/lib/processing.js";

const local: ProcessingStep = { state: "configured", provider: "local speech model", onDevice: true };
const cloud: ProcessingStep = { state: "configured", provider: "openai", onDevice: false };
const base: ProcessingStatus = {
  localOnly: false, speech: local, cleanup: {state: "off"}, meeting: local,
  summary: cloud, automaticSummaries: false,
};

test("the active workflow counts only processing steps it will use", () => {
  const mixed = { ...base, cleanup: cloud };
  assert.deepEqual(processingFor("dictation", mixed), {
    mode: "Hybrid", lines: ["Audio stays on this computer", "Text is sent to OpenAI for cleanup"],
  });
  assert.equal(processingFor("import", mixed).mode, "Fully local");
  assert.equal(processingFor("meeting", mixed).mode, "Fully local");
  assert.equal(processingFor("summary", mixed).mode, "Cloud");
  assert.equal(processingFor("meeting", {...mixed, automaticSummaries:true}).mode, "Hybrid");
  assert.equal(processingFor("dictation", {...mixed, speech: cloud}).mode, "Cloud");
});

test("a configured cleanup provider without credentials cannot promise a send", () => {
  const absent = dictationProcessing({ ...base, cleanup: cloud }, {
    state: "ready", destination: "openai", leavesDevice: true, model: "fixture", caveat: "Missing key",
  });
  assert.equal(absent.mode, "Unknown");
  assert.deepEqual(absent.lines, ["Audio stays on this computer", "Cleanup needs setup with OpenAI"]);
});

test("a running meeting keeps its actual provider label", () => {
  const active = { name: "Deepgram", audioLeavesDevice: true };
  const meeting = processingFor("meeting", base, active);
  assert.equal(meeting.mode, "Cloud");
  assert.equal(meeting.lines[0], "Audio is sent to Deepgram");
  assert.equal(processingFor("meeting", { ...base, localOnly: true }, active).mode, "Blocked");
  assert.equal(processingFor("meeting", base, null).mode, "Unknown");
});

test("without a chosen speech service nothing is sent, and that isn't unknown", () => {
  const none = { ...base, speech: { state: "not-chosen" } as const };
  for (const workflow of ["dictation", "import"] as const) {
    const shown = processingFor(workflow, none);
    assert.equal(shown.mode, "Not set up");
    assert.equal(shown.lines[0], "Audio goes nowhere until you choose a service");
  }
});

test("unresolved and refused destinations are never described as local", () => {
  assert.equal(processingMode([]), "Unknown");
  assert.equal(processingFor("dictation", null).mode, "Unknown");
  assert.equal(processingFor("dictation", { ...base, cleanup: { state: "unknown" } }).mode, "Unknown");
  assert.equal(processingFor("summary", { ...base, summary: { state: "blocked" } }).mode, "Blocked");
});
