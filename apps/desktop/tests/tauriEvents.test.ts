import { test } from "node:test";
import assert from "node:assert/strict";
import { listenUntilDisposed } from "../src/lib/tauriEvents.js";

/** A stand-in for an `on<Event>` wrapper whose subscription resolves when told to. */
function fakeEvent<T>() {
  let emit: ((payload: T) => void) | undefined;
  let resolve!: (stop: () => void) => void;
  let reject!: (cause: unknown) => void;
  let unlistened = 0;
  const subscribe = (handler: (payload: T) => void) => {
    emit = handler;
    return new Promise<() => void>((ok, fail) => {
      resolve = ok;
      reject = fail;
    });
  };
  return {
    subscribe,
    emit: (payload: T) => emit?.(payload),
    resolve: () => resolve(() => { unlistened += 1; }),
    reject: (cause: unknown) => reject(cause),
    unlistened: () => unlistened,
  };
}

const settle = () => new Promise((done) => setTimeout(done, 0));

test("synchronous registration errors are reported without breaking cleanup", () => {
  const errors: unknown[] = [];
  const stop = listenUntilDisposed(() => { throw Error("offline"); }, () => {}, e => errors.push(e));
  stop();
  assert.match(String(errors[0]), /offline/);
});

test("an effect replay starts just one live subscription and one catch-up read", async () => {
  const first = fakeEvent<number>(), second = fakeEvent<number>();
  const seen: number[] = [];
  let reads = 0;
  const mount = (event: typeof first) => listenUntilDisposed(event.subscribe, value => seen.push(value),
    cause => assert.fail(String(cause)), () => { reads++; });
  const leave = mount(first);
  leave();
  const stop = mount(second);
  second.resolve();
  first.resolve();
  await settle();
  first.emit(1); second.emit(2); stop(); second.emit(3);
  assert.deepEqual(seen, [2]);
  assert.equal(first.unlistened(), 1);
  assert.equal(second.unlistened(), 1);
  assert.equal(reads, 1);
});

test("a cleanup before the subscription resolves still removes the listener (KNEG-608)", async () => {
  const event = fakeEvent<number>();
  const seen: number[] = [];
  const cleanup = listenUntilDisposed(event.subscribe, (n) => seen.push(n));
  cleanup();
  event.resolve();
  await settle();
  assert.equal(event.unlistened(), 1);
  event.emit(1);
  assert.deepEqual(seen, []);
});

test("a cleanup after the subscription resolves removes it at once, and only once", async () => {
  const event = fakeEvent<number>();
  const seen: number[] = [];
  const cleanup = listenUntilDisposed(event.subscribe, (n) => seen.push(n));
  event.resolve();
  await settle();
  event.emit(1);
  cleanup();
  cleanup();
  assert.equal(event.unlistened(), 1);
  event.emit(2);
  assert.deepEqual(seen, [1]);
});

test("an event that arrives before the subscription resolves is handled", async () => {
  const event = fakeEvent<string>();
  const seen: string[] = [];
  listenUntilDisposed(event.subscribe, (s) => seen.push(s));
  event.emit("early");
  assert.deepEqual(seen, ["early"]);
});

test("a failed subscription is reported, unless the cleanup came first", async () => {
  const reported: unknown[] = [];
  const live = fakeEvent<number>();
  listenUntilDisposed(live.subscribe, () => {}, (cause) => reported.push(cause));
  live.reject("refused");
  const gone = fakeEvent<number>();
  listenUntilDisposed(gone.subscribe, () => {}, (cause) => reported.push(cause))();
  gone.reject("too late");
  await settle();
  assert.deepEqual(reported, ["refused"]);
});

test("a failed subscription with no error handler is not an unhandled rejection", async () => {
  const event = fakeEvent<number>();
  listenUntilDisposed(event.subscribe, () => {});
  event.reject("refused");
  await settle();
});
