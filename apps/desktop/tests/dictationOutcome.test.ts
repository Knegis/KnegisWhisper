import { test } from "node:test";
import assert from "node:assert/strict";
import { outcomeLabel } from "../src/lib/labels.js";
import type { CutShort } from "../src/generated/ipc-types.js";

const inserted = (cutShort: CutShort | null) =>
  ({ outcome: "inserted", text: "twelve chars", clipboardRestored: true, historyId: 1, cutShort }) as const;

test("an inserted dictation says only what was inserted", () => {
  assert.equal(outcomeLabel(inserted(null)), "Inserted 12 characters; your clipboard was put back.");
});

test("a dictation cut short at the cap says how much was kept and that the rest wasn't (KNEG-602)", () => {
  const label = outcomeLabel(inserted({ reason: "limit", minutes: 30 }));
  assert.match(label, /^Inserted 12 characters; your clipboard was put back\. /);
  assert.match(label, /Only the first 30 minutes were kept/);
  assert.match(label, /wasn't recorded\.$/);
});

test("a microphone that went away says so with what it did record (KNEG-708)", () => {
  const label = outcomeLabel(inserted({ reason: "microphone-lost" }));
  assert.match(label, /^Inserted 12 characters; your clipboard was put back\. The microphone stopped partway/);
  assert.match(label, /wasn't recorded\.$/);
});
