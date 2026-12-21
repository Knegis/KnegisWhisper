import assert from "node:assert/strict";
import test from "node:test";

import {
  SUMMARY_CONFLICT_NOTICE,
  SummarySaver,
  classify,
  holds,
  isOwnReply,
  reconcile,
  toStored,
  type Base,
  type Stored,
} from "../src/lib/summarySave.js";

// Plan 1 T2: the pure state behind the summary pane's saves. The timing of the
// real pane, its autosave lane and the dev fixtures is checked in headless Edge
// by tools/visual-check/summary-undo.mjs.

test("structured errors control recovery even when the displayed words change", () => {
  assert.equal(classify({ code: "missing", message: "Summary changed. Reload before saving." }), "refused");
  assert.equal(classify({ code: "trashed", message: "Återställ anteckningen först." }), "refused");
  assert.equal(classify({ code: "rejected", message: "Invalid length" }), "refused");
  assert.equal(classify({ code: "unknown-commit", message: "This note no longer exists." }), "unknown");
  assert.equal(classify({ code: "conflict", message: "Ändrad i ett annat fönster" }), "conflict");
  assert.equal(classify({ code: "future-error", message: "Summary changed. Reload before saving." }), "unknown");
});

const plain: Base = { raw: "A", ready: "A" };
const normalised: Base = { raw: "* item", ready: "- item" };

test("the editor's first text maps back to the exact stored text, nothing else does", () => {
  assert.equal(toStored("- item", normalised), "* item");
  assert.equal(toStored("- item\n- more", normalised), "- item\n- more");
  assert.equal(toStored("B", plain), "B");
  assert.equal(toStored("x", { raw: null, ready: null }), "x");
});

test("a value is held by storage when it is the stored text or the editor's form of it", () => {
  assert.equal(holds({ revision: 1, content: "* item" }, "- item", normalised), true);
  assert.equal(holds({ revision: 1, content: "* item" }, "* item", normalised), true);
  assert.equal(holds({ revision: 1, content: "A" }, "B", plain), false);
});

test("trailing whitespace at the end of the document is no change, and maps back to the exact stored text", () => {
  // The editor adds a trailing empty paragraph after the first edit, outside its undo history,
  // so an undo of a summary ending in a list serialises with an extra newline.
  const list: Base = { raw: "* one\n* two", ready: "* one\n* two\n" };
  assert.equal(holds({ revision: 1, content: "* one\n* two" }, "* one\n* two\n\n", list), true);
  assert.equal(toStored("* one\n* two\n\n", list), "* one\n* two");
  assert.equal(toStored("* one\n* two more\n", list), "* one\n* two more\n");
  assert.equal(holds({ revision: 1, content: "A" }, "A ", plain), true);
  assert.equal(holds({ revision: 1, content: "A" }, " A", plain), false, "only the end of the document");
});

test("X-R21: once B is saved, undoing to the editor's first text is a change back to the stored A", () => {
  const afterB: Stored = { revision: 2, content: "B" };
  assert.equal(holds(afterB, "- item", normalised), false);
  assert.equal(toStored("- item", normalised), "* item");
});

test("unstructured failures require read-back regardless of their English wording", () => {
  for (const text of ["Summary changed. Reload before saving.", "This note is in Trash. Restore it to edit it.",
    "This note no longer exists.", "IPC channel closed", "database is locked"]) {
    assert.equal(classify(text), "unknown");
    assert.equal(classify(new Error(text)), "unknown");
  }
  assert.equal(classify({ code: "trashed", message: "Flyttad" }), "refused");
  assert.equal(classify({ code: "conflict", message: "Ny version" }), "conflict");
});

test("read-back after an unknown outcome: settle, write, or conflict", () => {
  const attempt = { before: { revision: 1, content: "A" }, value: "B" };
  // Storage already holds the latest draft.
  assert.deepEqual(reconcile(attempt, { revision: 1, content: "A" }, "A", plain), { kind: "settle" });
  assert.deepEqual(reconcile(attempt, { revision: 4, content: "A" }, "A", plain), { kind: "settle" });
  // The attempt's own result (D4: identical text at the next revision counts as ours).
  assert.deepEqual(reconcile(attempt, { revision: 2, content: "B" }, "A", plain), { kind: "write", against: { revision: 2, content: "B" } });
  // Untouched at the pre-write revision.
  assert.deepEqual(reconcile(attempt, { revision: 1, content: "A" }, "C", plain), { kind: "write", against: { revision: 1, content: "A" } });
  // Anything else.
  assert.deepEqual(reconcile(attempt, { revision: 2, content: "C" }, "A", plain), { kind: "conflict" });
  assert.deepEqual(reconcile(attempt, { revision: 3, content: "B" }, "A", plain), { kind: "conflict" });
});

test("a reply is ours only as the attempted text at the next revision", () => {
  const attempt = { before: { revision: 1, content: "A" }, value: "B" };
  assert.equal(isOwnReply(attempt, { revision: 2, content: "B" }), true);
  assert.equal(isOwnReply(attempt, { revision: 3, content: "B" }), false);
  assert.equal(isOwnReply(attempt, { revision: 2, content: "C" }), false);
});

type Deferred<T> = { promise: Promise<T>; resolve: (value: T) => void; reject: (error: unknown) => void };
function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void, reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

const LOST = new Error("IPC reply lost");
const CONFLICT = Object.assign(new Error("New revision"), { code: "conflict" });

/** A summary store with the backend's revision guard, and a log of what the pane asked. */
class Store {
  stored: Stored;
  calls: string[] = [];
  /** How the next update behaves: answered, lost after commit, lost before commit, or held. */
  next: Array<"ok" | "lost-committed" | "lost" | Deferred<void>> = [];
  reads: Array<"ok" | "fail" | Deferred<void>> = [];
  constructor(content: string) { this.stored = { revision: 1, content }; }
  commit(revision: number, content: string): Stored {
    if (revision !== this.stored.revision) throw CONFLICT;
    this.stored = { revision: revision + 1, content };
    return { ...this.stored };
  }
  io = {
    update: async (revision: number, content: string): Promise<Stored> => {
      this.calls.push(`update ${revision} ${content}`);
      const mode = this.next.shift() ?? "ok";
      if (mode === "lost") throw LOST;
      if (typeof mode === "object") await mode.promise;
      const reply = this.commit(revision, content);
      if (mode === "lost-committed") throw LOST;
      return reply;
    },
    read: async (): Promise<Stored> => {
      this.calls.push("read");
      const mode = this.reads.shift() ?? "ok";
      if (mode === "fail") throw new Error("read failed");
      if (typeof mode === "object") await mode.promise;
      return { ...this.stored };
    },
  };
}

function saver(store: Store, base: Base = plain) {
  let latest = base.ready ?? "";
  const s = new SummarySaver(store.io, () => latest);
  s.rebase({ ...store.stored });
  if (base.ready !== null) s.ready(base.ready);
  return { s, type: (value: string) => { latest = value; } };
}

test("A to B to A before the debounce settles with no write", () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  type("B");
  assert.equal(s.settles("B"), false);
  type("A");
  assert.equal(s.settles("A"), true);
  assert.deepEqual(store.calls, []);
});

test("an undo during an in-flight B makes exactly one guarded write of A against B's revision", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  const held = deferred<void>();
  store.next = [held];
  type("B");
  const first = s.save();
  type("A");
  held.resolve();
  await first;
  assert.deepEqual(s.confirmed, { revision: 2, content: "B" });
  await s.save();
  assert.deepEqual(store.calls, ["update 1 B", "update 2 A"]);
  assert.deepEqual(store.stored, { revision: 3, content: "A" });
  assert.equal(s.settles("A"), true);
});

for (const committed of [true, false]) {
  test(`B in flight, undo to A, then B's reply is lost (${committed ? "B committed" : "B not committed"})`, async () => {
    const store = new Store("A");
    const { s, type } = saver(store);
    store.next = [committed ? "lost-committed" : "lost"];
    type("B");
    const first = s.save();
    type("A");
    await assert.rejects(first, LOST);
    assert.equal(s.outcome, "unknown");
    assert.equal(s.continuesAfterFailure(), true);
    assert.equal(s.settles("A"), false, "no shortcut while the outcome is unknown");
    await s.save();
    if (committed) {
      assert.deepEqual(store.calls, ["update 1 B", "read", "update 2 A"]);
      assert.deepEqual(store.stored, { revision: 3, content: "A" });
    } else {
      assert.deepEqual(store.calls, ["update 1 B", "read"]);
      assert.deepEqual(store.stored, { revision: 1, content: "A" });
    }
    assert.equal(s.outcome, "known");
    assert.equal(s.settles("A"), true);
  });

  test(`B fails with nothing pending, then the user undoes to A (${committed ? "B committed" : "B not committed"})`, async () => {
    const store = new Store("A");
    const { s, type } = saver(store);
    store.next = [committed ? "lost-committed" : "lost"];
    type("B");
    await assert.rejects(s.save(), LOST);
    type("A");
    await s.save();
    assert.deepEqual(store.stored, committed ? { revision: 3, content: "A" } : { revision: 1, content: "A" });
    assert.deepEqual(store.calls, committed ? ["update 1 B", "read", "update 2 A"] : ["update 1 B", "read"]);
  });
}

test("X-R18: a delivered conflict keeps the draft and never reads back or writes over identical B", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.commit(1, "B"); // Another writer's identical B lands first.
  type("B");
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  assert.equal(s.outcome, "conflict");
  assert.equal(s.continuesAfterFailure(), false);
  type("A");
  assert.equal(s.settles("A"), false);
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  assert.deepEqual(store.calls, ["update 1 B"]);
  assert.deepEqual(store.stored, { revision: 2, content: "B" });
});

test("a successful B, then a third party's C: the guarded A write conflicts and C survives", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  type("B");
  await s.save();
  store.commit(2, "C");
  type("A");
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  assert.deepEqual(store.stored, { revision: 3, content: "C" });
  assert.equal(s.outcome, "conflict");
});

test("D4: another writer's identical B at the next revision, with our reply lost, counts as ours", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.next = ["lost"];
  type("B");
  const first = s.save();
  store.commit(1, "B"); // The other writer's identical B, at the pre-write revision + 1.
  type("A");
  await assert.rejects(first, LOST);
  await s.save();
  assert.deepEqual(store.calls, ["update 1 B", "read", "update 2 A"]);
  assert.deepEqual(store.stored, { revision: 3, content: "A" });
  // A different text at that revision is still a conflict.
  const other = new Store("A");
  const second = saver(other);
  other.next = ["lost"];
  second.type("B");
  const attempt = second.s.save();
  other.commit(1, "C");
  second.type("A");
  await assert.rejects(attempt, LOST);
  await assert.rejects(second.s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  assert.deepEqual(other.stored, { revision: 2, content: "C" });
});

test("a failed read-back keeps the outcome unknown; the next save reads again", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.next = ["lost-committed"];
  type("B");
  await assert.rejects(s.save(), LOST);
  type("A");
  store.reads = ["fail"];
  await assert.rejects(s.save(), /read failed/);
  assert.equal(s.outcome, "unknown");
  await s.save();
  assert.deepEqual(store.calls, ["update 1 B", "read", "read", "update 2 A"]);
});

test("a third party's C between the failure and the read-back is a conflict", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.next = ["lost-committed"];
  type("B");
  await assert.rejects(s.save(), LOST);
  store.commit(2, "C");
  type("A");
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  assert.deepEqual(store.stored, { revision: 3, content: "C" });
});

test("text typed during reconciliation is what gets written", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.next = ["lost-committed"];
  type("B");
  await assert.rejects(s.save(), LOST);
  type("A");
  const held = deferred<void>();
  store.reads = [held];
  const saving = s.save();
  type("C");
  held.resolve();
  await saving;
  assert.deepEqual(store.calls, ["update 1 B", "read", "update 2 C"]);
  assert.equal(s.settles("C"), true);
});

test("Retry after a conflict re-establishes the baseline, then writes the draft", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.commit(1, "C");
  type("B");
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  s.requestRetry();
  await s.save();
  assert.deepEqual(store.calls, ["update 1 B", "read", "update 2 B"]);
  assert.deepEqual(store.stored, { revision: 3, content: "B" });
  assert.equal(s.outcome, "known");
});

test("Discard forgets the failure and its draft's outcome", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  store.commit(1, "C");
  type("B");
  await assert.rejects(s.save(), new Error(SUMMARY_CONFLICT_NOTICE));
  s.discard();
  assert.equal(s.outcome, "known");
});

test("a refused write is a known outcome: the stored text is still the base", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  const io = { ...store.io, update: async () => { throw Object.assign(new Error("This note is in Trash. Restore it to edit it."), { code: "trashed" }); } };
  const refused = new SummarySaver(io, () => "B");
  refused.rebase({ ...store.stored });
  await assert.rejects(refused.save(), /in Trash/);
  assert.equal(refused.outcome, "known");
  assert.equal(refused.continuesAfterFailure(), false);
  assert.equal(refused.settles("A"), true);
  type("A");
  assert.equal(s.settles("A"), true);
});

test("normalisation: opening and undoing to the first editor text makes no write; a later undo writes the exact stored text", async () => {
  const store = new Store("* item");
  const { s, type } = saver(store, normalised);
  type("- item and more");
  assert.equal(s.settles("- item"), true, "undo before any save is a no-op");
  type("- item and more");
  await s.save();
  type("- item");
  assert.equal(s.settles("- item"), false, "after B, the undo is a change (X-R21)");
  await s.save();
  assert.deepEqual(store.calls, ["update 1 - item and more", "update 2 * item"]);
  assert.deepEqual(store.stored, { revision: 3, content: "* item" });
});

test("a compensating write after an in-flight save sends the exact stored text", async () => {
  const store = new Store("* item");
  const { s, type } = saver(store, normalised);
  const held = deferred<void>();
  store.next = [held];
  type("- item, edited");
  const first = s.save();
  type("- item");
  held.resolve();
  await first;
  await s.save();
  assert.deepEqual(store.calls, ["update 1 - item, edited", "update 2 * item"]);
});

test("a refresh that started before a write, or that carries an older revision, is stale", async () => {
  const store = new Store("A");
  const { s, type } = saver(store);
  const token = s.refreshToken();
  const before = { ...store.stored };
  type("B");
  await s.save();
  assert.equal(s.accepts(token, before), false, "a write completed since the refresh began");
  assert.equal(s.accepts(s.refreshToken(), before), false, "an older revision than the one confirmed");
  assert.equal(s.accepts(s.refreshToken(), { revision: 2, content: "B" }), true);
  assert.equal(s.accepts(s.refreshToken(), { revision: 3, content: "D" }), true);
});
