import { test } from "node:test";
import assert from "node:assert/strict";
import { MeetingSession } from "../src/lib/meetingSession.js";
import type { MeetingState } from "../src/lib/ipc.js";

type Snapshot = { state: MeetingState; sessionId: string | null };
const recording: Snapshot = { state: "recording", sessionId: "a" };
const idle: Snapshot = { state: "idle", sessionId: null };

function harness() {
  let state!: (state: MeetingState) => void, plan!: () => void;
  let registrations = 0, stops = 0;
  const reads: { resolve: (value: Snapshot) => void; reject: (error: Error) => void }[] = [];
  const session = new MeetingSession(
    () => new Promise<Snapshot>((resolve, reject) => reads.push({ resolve, reject })),
    async emit => { registrations++; state = emit; return () => { stops++; }; },
    async emit => { plan = emit; return () => { stops++; }; },
  );
  return { session, reads, state: (next: MeetingState) => state(next), plan: () => plan(),
    registrations: () => registrations, stops: () => stops };
}

test("events supersede an earlier poll and a missed event is repaired by the next poll", async () => {
  const h = harness();
  const close = h.session.subscribe(() => {});
  await Promise.resolve();
  h.reads.at(-1)!.resolve(idle);
  await Promise.resolve();
  void h.session.refresh(true);
  const poll = h.reads.at(-1)!;
  h.state("recording");
  assert.equal(h.session.get().state, "recording");
  h.reads.at(-1)!.resolve(recording);
  poll.resolve(idle);
  await Promise.resolve();
  assert.equal(h.session.get().status?.sessionId, "a");
  const cycle = h.session.get().cycle;
  void h.session.refresh(true);
  h.reads.at(-1)!.resolve(idle);
  await Promise.resolve();
  assert.equal(h.session.get().state, "idle");
  h.state("starting"); h.state("recording"); h.state("recording-without-transcript");
  assert.equal(h.session.get().cycle, cycle + 1);
  close();
});

test("plan change, command refresh and status failure use one order", async () => {
  const h = harness();
  const close = h.session.subscribe(() => {});
  await Promise.resolve();
  h.reads.at(-1)!.resolve(recording);
  await Promise.resolve();
  const cycle = h.session.get().cycle;
  h.plan();
  const before = h.reads.at(-1)!;
  const fresh = h.session.refresh();
  h.reads.at(-1)!.resolve({ ...recording, sessionId: "b" });
  await fresh;
  before.reject(Error("late"));
  await Promise.resolve();
  assert.equal(h.session.get().status?.sessionId, "b");
  assert.equal(h.session.get().cycle, cycle + 1);
  assert.equal(h.session.get().problem, null);
  const failed = h.session.refresh();
  h.reads.at(-1)!.reject(Error("offline"));
  await failed;
  assert.equal(h.session.get().problem, "offline");
  assert.equal(h.session.get().state, "recording", "Stop remains available");
  close();
});

test("main window and active page share one listener and old replies cannot reach a remount", async () => {
  const h = harness();
  const leaveShell = h.session.subscribe(() => {});
  const leavePage = h.session.subscribe(() => {});
  await Promise.resolve();
  assert.equal(h.registrations(), 1);
  const before = h.reads.at(-1)!;
  leavePage();
  assert.equal(h.stops(), 0);
  leaveShell();
  assert.equal(h.stops(), 2);
  const stop = h.session.subscribe(() => {});
  await Promise.resolve();
  h.reads.at(-1)!.resolve(idle);
  before.resolve(recording);
  await Promise.resolve();
  assert.equal(h.session.get().state, "idle");
  stop();
});
