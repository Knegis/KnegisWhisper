/**
 * Settings › Developer in plain words (KNEG-343).
 *
 * On these screens an address, a path or a command is what a developer needs
 * and stays in view; a failure is a sentence, with Rust's reason for Learn
 * more.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { blockedLine } from "../src/lib/labels.js";

test("the local API's refusal is a sentence, and a revoked token says what to do", () => {
  assert.equal(
    blockedLine(true),
    "Local API access was revoked. Start it again once the discovery file's permissions are secured.",
  );
  assert.equal(blockedLine(false), "The local API couldn't start.");
});
