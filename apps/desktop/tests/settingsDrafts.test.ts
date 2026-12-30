import assert from "node:assert/strict";
import test from "node:test";
import { SettingsDraftRegistry, answerQuit, waitForQuitWrite, type QuitAnswer } from "../src/lib/settingsDrafts.js";

// KNEG-597: Quit from the tray exited without asking the main window, so a
// note edit whose save had failed was lost.
test("Quit saves an edit still waiting to save, and asks about one whose save failed", async () => {
  const answers = (registry: SettingsDraftRegistry, leave: boolean) => {
    const replies: QuitAnswer[] = []; let asked = 0;
    const done = answerQuit(registry, async () => { asked++; return leave; }, async answer => { replies.push(answer); });
    return done.then(() => ({ replies, asked }));
  };

  // Even a clean form can have a write in flight. Acknowledge without showing the window.
  const clean = new SettingsDraftRegistry();
  assert.deepEqual((await answers(clean, true)).replies, ["saving", "quit"]);
  const waiting = new SettingsDraftRegistry(); let pending = true;
  waiting.register("note", { label: "Note “Fixture”", dirty: () => pending, settle: async () => { pending = false; }, save: async () => {}, discard: () => { pending = false; } });
  assert.deepEqual((await answers(waiting, true)).replies, ["saving", "quit"]);

  // A failed save stays dirty after settling: say so first, then answer as the person did.
  const failed = () => {
    const registry = new SettingsDraftRegistry();
    registry.register("note", { label: "Note “Fixture”", dirty: () => true, settle: async () => {}, save: async () => { throw new Error("note write failed"); }, discard: () => {} });
    return registry;
  };
  assert.deepEqual(await answers(failed(), true), { replies: ["saving", "asking", "quit"], asked: 1 });
  assert.deepEqual(await answers(failed(), false), { replies: ["saving", "asking", "stay"], asked: 1 });
});

test("Quit acknowledges before waiting for a blocked write, then checks for newer edits", async () => {
  const registry = new SettingsDraftRegistry();
  const replies: QuitAnswer[] = [];
  let release!: () => void, edited = false;
  const write = new Promise<void>(resolve => { release = resolve; });
  registry.register("note", {
    label: "Note", dirty: () => edited,
    settle: () => { assert.deepEqual(replies, ["saving"]); return write; },
    save: async () => {}, discard: () => {},
  });
  const done = answerQuit(registry, async () => false, async reply => { replies.push(reply); });
  await Promise.resolve();
  assert.deepEqual(replies, ["saving"]);
  edited = true;
  release();
  await done;
  assert.deepEqual(replies, ["saving", "asking", "stay"]);
});

test("Quit also waits for a clean form that starts writing while another form settles", async () => {
  const registry = new SettingsDraftRegistry();
  const replies: QuitAnswer[] = [];
  let releaseFirst!: () => void, releaseSecond!: () => void;
  const first = new Promise<void>(resolve => { releaseFirst = resolve; });
  const second = new Promise<void>(resolve => { releaseSecond = resolve; });
  const clean = { label: "Device", dirty: () => false, save: async () => {}, discard: () => {} };
  registry.register("device", { ...clean, settle: async () => {} });
  registry.register("preferences", { ...clean, label: "Preferences", settle: () => first });
  const done = answerQuit(registry, async () => true, async reply => { replies.push(reply); });
  await Promise.resolve();
  registry.trackWrite(second);
  releaseFirst();
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(replies, ["saving"]);
  releaseSecond();
  await done;
  assert.deepEqual(replies, ["saving", "quit"]);
});

test("a stalled or rejected write reports a stall and a late result cannot ask or exit", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const reject of [false, true]) {
    const registry = new SettingsDraftRegistry();
    const replies: QuitAnswer[] = [];
    let release!: () => void;
    const write = new Promise<void>(resolve => { release = resolve; });
    registry.register("form", {
      label: "Form", dirty: () => true,
      settle: () => reject ? Promise.reject(new Error("busy")) : write,
      save: async () => {}, discard: () => {},
    });
    let prompts = 0;
    const done = answerQuit(registry, async () => { prompts++; return true; }, async reply => { replies.push(reply); });
    await Promise.resolve();
    if (!reject) t.mock.timers.tick(15_000);
    await done;
    release();
    await new Promise(resolve => setImmediate(resolve));
    t.mock.timers.tick(1);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(prompts, 0);
    assert.deepEqual(replies, ["saving", "stalled"]);
  }
});

test("a stalled decision cannot exit late, discard a new draft or submit another form", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  for (const save of [true, false]) {
    const registry = new SettingsDraftRegistry();
    let release!: () => void, attempts = 0, deciding = false;
    const blocked = new Promise<void>(resolve => { release = resolve; });
    const replies: QuitAnswer[] = [];
    for (const label of ["first", "second"]) registry.register(label, {
      label, dirty: () => true,
      settle: async () => { if (!save && deciding) await blocked; },
      save: async () => { attempts++; await blocked; }, discard: () => { attempts++; },
    });
    const done = answerQuit(registry, async () => {
      deciding = true;
      await waitForQuitWrite(signal => save ? registry.save(signal) : registry.discard(signal));
      return true;
    }, async reply => { replies.push(reply); });
    for (let step = 0; step < 3; step++) {
      await new Promise(resolve => setImmediate(resolve));
      t.mock.timers.tick(1);
    }
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(replies, ["saving", "asking"]);
    assert.equal(attempts, save ? 1 : 0);
    t.mock.timers.tick(15_000);
    await done;
    release();
    await new Promise(resolve => setImmediate(resolve));
    t.mock.timers.tick(1);
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(attempts, save ? 1 : 0);
    assert.deepEqual(replies, ["saving", "asking", "stalled"]);
  }
});

test("navigation waits for an automatic write and observes its acknowledgment", async () => {
  const registry = new SettingsDraftRegistry(); let dirty = true; let release!: () => void;
  const write = new Promise<void>(resolve => { release = () => { dirty = false; resolve(); }; });
  registry.register("form", { label: "Language", dirty: () => dirty, settle: () => write, save: async () => { throw new Error("Shouldn't submit twice"); }, discard: () => { dirty = false; } });
  let settled = false; const waiting = registry.settle().then(() => { settled = true; });
  await Promise.resolve(); assert.equal(settled, false); release(); await waiting;
  assert.equal(registry.dirty().length, 0);
});
test("partial Save preserves failed drafts without resubmitting committed groups", async () => {
  const registry = new SettingsDraftRegistry(); let first = true, second = true, attempts = 0, fail = true;
  registry.register("first", { label: "Summary", dirty: () => first, settle: async () => {}, save: async () => { attempts++; first = false; }, discard: () => { first = false; } });
  registry.register("second", { label: "Key", dirty: () => second, settle: async () => {}, save: async () => { if (fail) throw new Error("write failed"); second = false; }, discard: () => { second = false; } });
  await assert.rejects(registry.save(), /write failed/); assert.equal(first, false); assert.equal(second, true);
  fail = false; await registry.save(); assert.equal(attempts, 1); assert.equal(registry.dirty().length, 0);
});
test("a new edit during Save keeps navigation blocked", async () => {
  const registry = new SettingsDraftRegistry(); let dirty = true;
  registry.register("form", { label: "Summary", dirty: () => dirty, settle: async () => {}, save: async () => { dirty = true; }, discard: () => { dirty = false; } });
  await assert.rejects(registry.save(), /still unsaved/);
  await registry.discard(); assert.equal(registry.dirty().length, 0);
});
test("discard waits for writes and only discards remaining drafts; unmounted forms unregister", async () => {
  const registry = new SettingsDraftRegistry(); const events: string[] = []; let dirty = true;
  const unregister = registry.register("form", { label: "Calendar", dirty: () => dirty, settle: async () => { events.push("settle"); }, save: async () => {}, discard: () => { events.push("discard"); dirty = false; } });
  await registry.discard(); assert.deepEqual(events, ["settle", "discard"]);
  unregister(); assert.equal(registry.dirty().length, 0);
});

test("Save follows screen order even when child effects register first", async () => {
  const registry = new SettingsDraftRegistry(); const events: string[] = [];
  const dirty = new Set(["company", "cleanup", "summary"]);
  for (const [label, order] of [["company", 20], ["cleanup", 10], ["summary", 0]] as const) registry.register(label, {
    label, order, dirty: () => dirty.has(label), settle: async () => {},
    save: async () => { events.push(label); dirty.delete(label); }, discard: () => { dirty.delete(label); },
  });
  await registry.save(); assert.deepEqual(events, ["summary", "cleanup", "company"]);
});

test("a failed note draft survives settle and Save, and Discard clears it without a write", async () => {
  const registry = new SettingsDraftRegistry(); let pending = true, attempts = 0;
  registry.register("note", { label: "Note “Fixture”", dirty: () => pending, settle: async () => {}, save: async () => { attempts++; throw new Error("note write failed"); }, discard: () => { pending = false; } });
  await registry.settle(); assert.equal(registry.dirty().length, 1); assert.equal(attempts, 0);
  await assert.rejects(registry.save(), /note write failed/); assert.equal(registry.dirty().length, 1); assert.equal(attempts, 1);
  await registry.discard(); assert.equal(registry.dirty().length, 0); assert.equal(attempts, 1);
});
