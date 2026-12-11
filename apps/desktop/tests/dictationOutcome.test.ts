import { test } from "node:test";
import assert from "node:assert/strict";
import { outcomeLabel } from "../src/lib/labels.js";

const inserted = (keptMinutes: number | null) =>
  ({ outcome: "inserted", text: "twelve chars", clipboardRestored: true, historyId: 1, keptMinutes }) as const;

test("an inserted dictation says only what was inserted", () => {
  assert.equal(outcomeLabel(inserted(null)), "Inserted 12 characters; your clipboard was put back.");
});

test("a dictation cut short at the cap says how much was kept and that the rest wasn't (KNEG-602)", () => {
  const label = outcomeLabel(inserted(30));
  assert.match(label, /^Inserted 12 characters; your clipboard was put back\. /);
  assert.match(label, /Only the first 30 minutes were kept/);
  assert.match(label, /wasn't recorded\.$/);
});
