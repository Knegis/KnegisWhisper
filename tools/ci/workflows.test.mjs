import test from "node:test";
import assert from "node:assert/strict";
import { CHECKS } from "../visual-check/run-all.mjs";
import { cargoResult, inventory, plan } from "./workflows.mjs";

test("each workflow names unique checks and a simulated boundary", () => {
  const tests = plan("all", undefined, "win32");
  assert.equal(new Set(inventory.map(row => row.id)).size, inventory.length);
  assert.equal(new Set(tests.map(t => [t.suite,t.name].join(":"))).size, tests.length);
  for (const row of inventory) {
    assert.ok(row.boundaries && row.label);
    assert.ok(tests.some(t => t.id === row.id && t.suite !== "browser"));
  }
  for (const test of plan("browser")) assert.ok(CHECKS.some(c => c.name === test.name),test.name);
  assert.throws(() => plan("rust", "misspelling"));
  assert.throws(() => plan("browser", "upgrade"));
  assert.throws(() => plan("unknown"));
});

test("inapplicable native checks remain visible on other platforms", () => {
  assert.deepEqual(plan("rust", undefined, "linux")
    .filter(t => t.status === "requires Windows").map(t => t.suite).sort(), ["station", "windows"]);
  assert.ok(plan("rust","paste","win32").every(t => t.status === "pending"));
});

test("zero matches, ignored tests and partial names cannot count as a pass", () => {
  assert.equal(cargoResult("test result: ok. 0 passed; 0 failed", "save"), "missing");
  assert.equal(cargoResult("test save ... ignored, requires hardware", "save"), "ignored");
  assert.equal(cargoResult("test save_v2 ... ok", "save"), "missing");
  assert.equal(cargoResult("test save ... FAILED", "save"), "failed");
  assert.equal(cargoResult("test save ... ok\r\n", "save"), "passed");
});
