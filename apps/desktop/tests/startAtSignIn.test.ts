import { test } from "node:test";
import assert from "node:assert/strict";
import { SignInSwitch, type SignInState } from "../src/lib/startAtSignIn.js";

/** A promise settled from outside, for putting answers in any order. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

function harness() {
  const gets: ReturnType<typeof deferred<boolean>>[] = [];
  const sets: ReturnType<typeof deferred<boolean>>[] = [];
  const seen: SignInState[] = [];
  const control = new SignInSwitch(
    {
      get: () => { const d = deferred<boolean>(); gets.push(d); return d.promise; },
      set: () => { const d = deferred<boolean>(); sets.push(d); return d.promise; },
    },
    (state) => seen.push(state),
  );
  return { control, gets, sets, seen };
}

const settle = () => new Promise((done) => setTimeout(done, 0));

test("a focus read during a change does not hide the change's failure (KNEG-630 review)", async () => {
  const { control, gets, sets } = harness();
  const first = control.read();
  gets[0]!.resolve(false);
  await first;
  const changing = control.change(true);
  const focused = control.read();
  assert.equal(gets.length, 1, "no read while a change is in flight");
  sets[0]!.reject("access denied");
  await changing;
  await focused;
  assert.deepEqual(control.state.problem, { kind: "change", detail: "access denied" });
  assert.equal(control.state.busy, false);
  assert.equal(control.state.enabled, false);
});

test("a read that works clears a read that failed, and says nothing about a change", async () => {
  const { control, gets } = harness();
  const first = control.read();
  gets[0]!.reject("registry unavailable");
  await first;
  assert.deepEqual(control.state.problem, { kind: "read", detail: "registry unavailable" });
  const second = control.read();
  gets[1]!.resolve(true);
  await second;
  assert.equal(control.state.problem, null);
  assert.equal(control.state.enabled, true);
});

test("a successful read keeps a change's failure on screen", async () => {
  const { control, gets, sets } = harness();
  const changing = control.change(true);
  sets[0]!.reject("access denied");
  await changing;
  const read = control.read();
  gets[0]!.resolve(false);
  await read;
  assert.deepEqual(control.state.problem, { kind: "change", detail: "access denied" });
  assert.equal(control.state.enabled, false);
});

test("a read begun before a change can't put the old state back", async () => {
  const { control, gets, sets } = harness();
  const stale = control.read();
  const changing = control.change(true);
  sets[0]!.resolve(true);
  await changing;
  gets[0]!.resolve(false);
  await stale;
  await settle();
  assert.equal(control.state.enabled, true);
});
