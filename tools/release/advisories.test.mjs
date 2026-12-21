import assert from "node:assert/strict";
import { test } from "node:test";
import { basename } from "node:path";
import { check } from "./advisories.mjs";

test("checks Rust and production npm dependencies from the correct directories", () => {
  const calls = [];
  assert.equal(check((tool, args, options) => {
    calls.push({ tool, args, cwd: options.cwd });
    return { status: 0 };
  }), true);
  assert.equal(calls.length, 2);
  assert.equal(calls[0].tool, "cargo");
  assert.deepEqual(calls[0].args, ["audit"]);
  assert.equal(basename(calls[1].cwd), "desktop");
  assert.deepEqual(calls[1].args.slice(-3), ["audit", "--omit=dev", "--audit-level=high"]);
});

test("advisories, missing tools and interrupted audits cannot pass or suppress the other check", () => {
  for (const failure of [{ status: 1 }, { status: null, error: new Error("offline") }, { status: null, signal: "SIGTERM" }]) {
    for (const index of [0, 1]) {
      let count = 0;
      const errors = [];
      assert.equal(check(() => count++ === index ? failure : { status: 0 }, e => errors.push(e)), false);
      assert.equal(count, 2);
      assert.equal(errors.length, 1);
      assert.match(errors[0], index === 0 ? /cargo audit/ : /npm audit/);
    }
  }
});
