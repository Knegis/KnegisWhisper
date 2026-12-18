import { test } from "node:test";
import assert from "node:assert/strict";
import { edgeArgs, startUntilPage } from "./browser.mjs";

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

// startUntilPage, with fakes for Edge (KNEG-595; the review of e806cb7).
const never = () => new Promise(() => {});

test("an attempt whose request stalls is stopped at its deadline, and the next start's page is used", async () => {
  const started = [];
  const stopped = [];
  const signals = [];
  const at = Date.now();
  const records = [];
  const result = await startUntilPage({
    onAttempt: row => records.push(row),
    start: () => { const child = { n: started.length + 1 }; started.push(child); return child; },
    poll: (signal) => {
      signals.push(signal);
      // The first Edge's endpoint accepts and never answers, ignoring the signal.
      return started.length === 1 ? never() : Promise.resolve({ target: { url: "page" } });
    },
    stop: async (child) => { stopped.push(child.n); },
    deadlines: [120, 400],
    pause: 10,
  });
  assert.equal(result.child.n, 2);
  assert.equal(result.target.url, "page");
  assert.deepEqual(stopped, [1]);
  assert.deepEqual(records, result.attempts);
  assert.deepEqual(records.map(row => [row.attempt, row.status]), [[1, "timeout"], [2, "ready"]]);
  assert.equal(records[0].lastFailure, "endpoint timeout");
  assert.ok(Date.now() - at >= 120, "the stalled attempt was given its deadline");
  assert.ok(Date.now() - at < 1000, "and not held past it");
  assert.ok(signals[0].aborted, "the stalled request was told to stop");
});

test("two stalled attempts are both stopped, and the failure says so within the two deadlines", async () => {
  const stopped = [];
  let n = 0;
  const at = Date.now();
  await assert.rejects(
    startUntilPage({
      start: () => ({ n: ++n }),
      poll: never,
      stop: async (child) => { stopped.push(child.n); },
      deadlines: [100, 200],
      pause: 10,
    }),
    /within 0\.1 seconds, nor within 0\.2 on a second start\./,
  );
  assert.deepEqual(stopped, [1, 2]);
  assert.ok(Date.now() - at < 1000, `took ${Date.now() - at} ms`);
});

test("a page that comes up within the first deadline is returned without a second start", async () => {
  let n = 0;
  let polls = 0;
  const stopped = [];
  const result = await startUntilPage({
    start: () => ({ n: ++n }),
    poll: async () => (++polls < 3 ? null : { target: { url: "page" }, version: "v" }),
    stop: async (child) => { stopped.push(child.n); },
    deadlines: [2000, 4000],
    interval: 5,
  });
  assert.equal(result.child.n, 1);
  assert.equal(result.version, "v");
  assert.deepEqual(stopped, []);
});
