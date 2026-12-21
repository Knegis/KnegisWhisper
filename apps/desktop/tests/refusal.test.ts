import { test } from "node:test";
import assert from "node:assert/strict";
import { actionFailure, refusalText } from "../src/lib/refusal.js";

test("the model busy code survives IPC and translated text", () => {
  for (const message of ["Modellen används.", "Please wait."]) {
    assert.throws(() => actionFailure({ code: "busy", message }), error =>
      error instanceof Error && refusalText(error) === message);
  }
});

test("old or technical failures remain under Details regardless of wording", () => {
  for (const cause of ["Not now: busy", new Error("Not now: busy"),
    { code: "failed", message: "Not now: busy" }, { code: "busy" }, null, undefined]) {
    assert.equal(refusalText(cause), null);
  }
});
