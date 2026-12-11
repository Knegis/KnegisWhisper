import { test } from "node:test";
import assert from "node:assert/strict";
import { edgeArgs } from "./browser.mjs";

const base = { port: 9300, out: "C:/tmp/out", url: "http://127.0.0.1:5183/" };

test("every check's Edge is muted, once (KNEG-594)", () => {
  const args = edgeArgs(base);
  assert.equal(args.filter((arg) => arg === "--mute-audio").length, 1);
  const passed = edgeArgs({ ...base, extraArgs: ["--mute-audio", "--inprivate"] });
  assert.equal(passed.filter((arg) => arg === "--mute-audio").length, 1);
  assert.ok(passed.includes("--inprivate"));
});

test("the page comes last, after a check's own arguments", () => {
  const args = edgeArgs({ ...base, extraArgs: ["--disable-gpu"] });
  assert.equal(args.at(-1), base.url);
  assert.ok(args.indexOf("--disable-gpu") < args.length - 1);
  assert.ok(args.includes("--remote-debugging-port=9300"));
});
