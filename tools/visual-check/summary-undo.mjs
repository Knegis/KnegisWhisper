/**
 * Plan 1 T2 (review finding X-5): the summary pane saves the latest value the
 * editor shows, an undo included, across the debounce, a save in flight and a
 * lost reply. Headless Edge against the dev fixtures' real `note_summary_update`
 * and `note_summary_get`, with the pane's 800 ms debounce and 2 s polls held by
 * the check and every summary reply held, lost or failed on purpose.
 *
 * It establishes the pane's write order and what it leaves stored and shown.
 * It says nothing about the native editor's own undo in the installed app,
 * which `summary-smoke.mjs` drives.
 */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, reload, waitFor } from "./interactions.mjs";
import { clickText, openNotesEntry, removeFixtureBanner, scriptConfirm } from "./snippets.mjs";

const NOTE = 101, TITLE = "Weekly sync — platform";
const CONFLICT = "The summary changed elsewhere since your last save. Retry save to replace it with your draft.";
const options = parseShellArgs(process.argv.slice(2)), out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out });
const c = await connectCdp(browser.target.webSocketDebuggerUrl);
await c.send("Page.enable");
const results = [];

/**
 * Wraps the fixture invoke and the page's timers, once per document.
 * - Summary updates and reads are logged, and each can be told, in order, to
 *   wait for a named release, to commit or not, and to lose its reply.
 * - 800 ms timeouts (the autosave debounce) and 2 s intervals (the summary and
 *   setup polls) are held until the check fires them.
 */
const HARNESS = `(() => {
  if (window.__t2) return;
  const internals = window.__TAURI_INTERNALS__;
  const original = internals.invoke.bind(internals);
  const t = window.__t2 = { calls: [], updates: [], gets: [], holds: {}, timers: new Map(), intervals: new Map(), next: 1e9 };
  t.direct = (command, args) => original(command, args);
  const gate = name => name ? new Promise(release => { t.holds[name] = release; }) : Promise.resolve();
  internals.invoke = async (command, args, options) => {
    if (t.action && command === 'summary_readiness_get') return { state: 'ready' };
    if (t.action && command === 'note_summary_generate') {
      const current = await original('note_summary_get', { id: args.id });
      await gate('generate');
      return { ...current, status: 'queued' };
    }
    if (t.action && command === 'note_summary_cancel') {
      await gate('cancel');
      t.action = null;
      return null;
    }
    if (command === 'note_summary_update') {
      t.calls.push('update ' + args.revision + ' ' + args.content);
      const mode = t.updates.shift() ?? {};
      await gate(mode.hold);
      if (mode.commit === false) throw new Error('Synthetic lost reply');
      const reply = await original(command, args, options);
      if (mode.reply === false) throw new Error('Synthetic lost reply');
      return reply;
    }
    if (command === 'note_summary_get') {
      t.calls.push('get');
      const mode = t.gets.shift() ?? {};
      if (mode.fail) { await gate(mode.hold); throw new Error('Synthetic read failure'); }
      const reply = await original(command, args, options);
      await gate(mode.hold);
      return t.action === 'cancel' ? { ...reply, status: 'processing' } : reply;
    }
    if (command === 'note_summary_export') t.calls.push('export');
    return original(command, args, options);
  };
  const setT = window.setTimeout.bind(window), clearT = window.clearTimeout.bind(window);
  const setI = window.setInterval.bind(window), clearI = window.clearInterval.bind(window);
  window.setTimeout = (fn, ms, ...rest) => { if (ms === 800) { const id = t.next++; t.timers.set(id, () => fn(...rest)); return id; } return setT(fn, ms, ...rest); };
  window.clearTimeout = id => { if (!t.timers.delete(id)) clearT(id); };
  window.setInterval = (fn, ms, ...rest) => { if (ms === 2000) { const id = t.next++; t.intervals.set(id, () => fn(...rest)); return id; } return setI(fn, ms, ...rest); };
  window.clearInterval = id => { if (!t.intervals.delete(id)) clearI(id); };
  t.fire = () => { const due = [...t.timers.values()]; t.timers.clear(); due.forEach(run => run()); return due.length; };
  t.tick = () => { [...t.intervals.values()].forEach(run => run()); return t.intervals.size; };
  t.release = name => { const release = t.holds[name]; if (!release) throw new Error('Nothing is held as ' + name); delete t.holds[name]; release(); return true; };
})()`;

const page = expression => c.evaluate(expression);
const calls = () => page("window.__t2.calls.slice()");
const stored = () => page(`window.__t2.direct('note_summary_get', { id: ${NOTE} }).then(s => ({ revision: s.revision, content: s.content }))`);
const third = content => page(`window.__t2.direct('note_summary_get', { id: ${NOTE} }).then(s => window.__t2.direct('note_summary_update', { id: ${NOTE}, revision: s.revision, content: ${JSON.stringify(content)} })).then(s => s.revision)`);
const shown = () => page("document.querySelector('.summary-pane .ProseMirror')?.textContent ?? null");
const status = () => page("document.querySelector('.save-status[role=status]')?.textContent ?? ''");
const alert = () => page("[...document.querySelectorAll('.summary-pane [role=alert]')].map(e => e.textContent).join(' | ')");
const expectUpdates = (...modes) => page(`window.__t2.updates.push(...${JSON.stringify(modes)})`);
const expectGets = (...modes) => page(`window.__t2.gets.push(...${JSON.stringify(modes)})`);
const held = name => waitFor(c, `Boolean(window.__t2.holds[${JSON.stringify(name)}])`, `${name} held`);
const release = name => page(`window.__t2.release(${JSON.stringify(name)})`);
const fire = () => page("window.__t2.fire()");
const settled = async () => { await delay(150); await waitFor(c, "Object.keys(window.__t2.holds).length === 0 && window.__t2.updates.length === 0 && window.__t2.gets.length === 0", "every planned reply used"); await delay(200); };

/** Waits for the editor's change to reach the pane: Milkdown reports Markdown after a short debounce of its own. */
async function changed(expected, text) {
  await waitFor(c, `document.querySelector('.summary-pane .ProseMirror')?.textContent === ${JSON.stringify(text)}`, `editor shows ${text}`);
  await waitFor(c, `document.querySelector('.save-status[role=status]')?.textContent === ${JSON.stringify(expected)}`, `status ${expected}`);
}
/** Types at the end of the summary, as a person would. */
async function type(text) {
  await page(`(() => { const el = document.querySelector('.summary-pane .ProseMirror'); el.focus(); const range = document.createRange(); range.selectNodeContents(el.lastElementChild ?? el); range.collapse(false); const sel = getSelection(); sel.removeAllRanges(); sel.addRange(range); })()`);
  await delay(60);
  await c.send("Input.insertText", { text });
}
/** The platform's native undo shortcut, through the editor's own keymap. */
async function undo() {
  await page("document.querySelector('.summary-pane .ProseMirror').focus()");
  for (const type of ["keyDown", "keyUp"]) await c.send("Input.dispatchKeyEvent", { type, key: "z", code: "KeyZ", windowsVirtualKeyCode: 90, modifiers: 2 });
}
/** The debounce has been scheduled: one held timer is waiting. */
const scheduled = () => waitFor(c, "window.__t2.timers.size > 0", "the autosave debounce");

/** A fresh document with the harness in place and the note open on a summary of `content`. */
async function open(content) {
  await reload(c);
  await waitFor(c, "Boolean(document.querySelector('.app-titlebar') && window.kw)");
  await page(removeFixtureBanner());
  await page(scriptConfirm(true));
  await page(HARNESS);
  await page(`window.__t2.direct('note_summary_update', { id: ${NOTE}, revision: 0, content: ${JSON.stringify(content)} })`);
  await page(clickText("button.nav-pill", "Notes"));
  await waitFor(c, "Boolean(document.querySelector('.notes-entry'))");
  await page(openNotesEntry(TITLE));
  await waitFor(c, "Boolean(document.querySelector('.summary-pane .ProseMirror'))", "summary editor");
  await delay(400);
  await page("window.__t2.calls.length = 0");
}
async function scenario(name, run) {
  console.log(`Checking: ${name}`);
  await run();
  results.push(name);
}

// What the editor shows, and what it writes: its Markdown ends in a newline the stored A lacks.
const A = "Alpha summary.", B = "Alpha summary. Beta", Bw = `${B}\n`;

try {
  for (const action of ["cancel", "generate"]) {
    await scenario(`a late ${action} reply cannot replace a newer draft before autosave`, async () => {
      await open(A);
      await page(`window.__t2.action = '${action}'; window.__t2.tick()`);
      const label = action === "cancel" ? "Cancel" : "Regenerate summary";
      await waitFor(c, `[...document.querySelectorAll('.summary-toolbar button')].some(b => b.textContent === '${label}' && !b.disabled)`, label);
      await page(clickText(".summary-toolbar button", label));
      await held(action);
      await type(" Beta"); await changed("Saving…", B); await scheduled();
      await release(action); await settled();
      assert.equal(await shown(), B);
      await fire(); await settled();
      assert.deepEqual(await stored(), { revision: 2, content: Bw });
      assert.equal(await status(), "Saved");
    });
  }

  await scenario("A to B to A before the debounce settles with no write", async () => {
    await open(A);
    await type(" Beta"); await changed("Saving…", B); await scheduled();
    await undo(); await changed("Saved", A);
    assert.equal(await page("window.__t2.timers.size"), 0, "the queued B is cancelled");
    assert.equal(await fire(), 0);
    await delay(300);
    assert.deepEqual(await calls(), []);
    assert.deepEqual(await stored(), { revision: 1, content: A });
  });

  await scenario("an undo during an in-flight B makes exactly one guarded write of A", async () => {
    await open(A);
    await expectUpdates({ hold: "B" });
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire(); await held("B");
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await release("B"); await settled();
    assert.deepEqual(await calls(), [`update 1 ${Bw}`, `update 2 ${A}`]);
    assert.deepEqual(await stored(), { revision: 3, content: A });
    assert.equal(await status(), "Saved"); assert.equal(await shown(), A);
  });

  for (const committed of [true, false]) {
    await scenario(`B in flight, undo to A, A's timer fires, then B's reply is lost (${committed ? "B committed" : "B not committed"})`, async () => {
      await open(A);
      await expectUpdates({ hold: "B", reply: false, ...(committed ? {} : { commit: false }) });
      await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire(); await held("B");
      await undo(); await changed("Saving…", A); await scheduled(); await fire();
      await release("B"); await settled();
      assert.deepEqual(await calls(), committed ? [`update 1 ${Bw}`, "get", `update 2 ${A}`] : [`update 1 ${Bw}`, "get"]);
      assert.deepEqual(await stored(), committed ? { revision: 3, content: A } : { revision: 1, content: A });
      assert.equal(await status(), "Saved"); assert.equal(await alert(), ""); assert.equal(await shown(), A);
    });

    await scenario(`B's reply is lost with nothing queued, then the user undoes to A (${committed ? "B committed" : "B not committed"})`, async () => {
      await open(A);
      await expectUpdates({ reply: false, ...(committed ? {} : { commit: false }) });
      await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
      await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Summary not saved'");
      assert.match(await alert(), /Synthetic lost reply/);
      await undo(); await changed("Saving…", A); await scheduled(); await fire(); await settled();
      assert.deepEqual(await calls(), committed ? [`update 1 ${Bw}`, "get", `update 2 ${A}`] : [`update 1 ${Bw}`, "get"]);
      assert.deepEqual(await stored(), committed ? { revision: 3, content: A } : { revision: 1, content: A });
      assert.equal(await status(), "Saved");
      // Reopening shows A.
      await page(clickText("button.nav-pill", "Dictation")); await delay(300);
      await page(clickText("button.nav-pill", "Notes")); await waitFor(c, "Boolean(document.querySelector('.notes-entry'))");
      await page(openNotesEntry(TITLE));
      await waitFor(c, `document.querySelector('.summary-pane .ProseMirror')?.textContent === ${JSON.stringify(A)}`, "reopened summary");
    });
  }

  await scenario("X-R18: a delivered conflict keeps the draft and does not write over identical B", async () => {
    await open(A);
    await third(Bw);
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, `document.querySelector('.summary-pane [role=alert]')?.textContent.includes(${JSON.stringify(CONFLICT)})`, "conflict shown");
    // The undo is queued like any edit, and refused without a write while the conflict stands.
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Summary not saved'");
    await delay(300);
    assert.deepEqual(await calls(), [`update 1 ${Bw}`]);
    assert.deepEqual(await stored(), { revision: 2, content: Bw });
    assert.equal(await shown(), A, "the draft stays");
  });

  await scenario("a successful B, then a third party's C: the guarded A write conflicts and C survives", async () => {
    await open(A);
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Saved'");
    await third("Gamma");
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await waitFor(c, `document.querySelector('.summary-pane [role=alert]')?.textContent.includes(${JSON.stringify(CONFLICT)})`, "conflict shown");
    assert.deepEqual(await calls(), [`update 1 ${Bw}`, `update 2 ${A}`]);
    assert.deepEqual(await stored(), { revision: 3, content: "Gamma" });
    assert.equal(await shown(), A);
    // Retry re-establishes the baseline, then writes the draft (plan 1 T2).
    await page(clickText(".summary-pane [role=alert] button", "Retry save")); await settled();
    assert.deepEqual((await calls()).slice(2), ["get", `update 3 ${A}`]);
    assert.deepEqual(await stored(), { revision: 4, content: A });
    assert.equal(await status(), "Saved");
  });

  await scenario("D4: another writer's identical B at the next revision, with our reply lost, counts as ours", async () => {
    await open(A);
    await expectUpdates({ hold: "B", commit: false });
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire(); await held("B");
    await third(Bw);
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await release("B"); await settled();
    assert.deepEqual(await calls(), [`update 1 ${Bw}`, "get", `update 2 ${A}`]);
    assert.deepEqual(await stored(), { revision: 3, content: A });
  });

  await scenario("a failed read-back keeps the draft and its failure; the next save reads again", async () => {
    await open(A);
    await expectUpdates({ hold: "B", reply: false });
    await expectGets({ fail: true });
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire(); await held("B");
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await release("B");
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Summary not saved'");
    assert.match(await alert(), /Synthetic read failure/);
    assert.equal(await shown(), A);
    await page(clickText(".summary-pane [role=alert] button", "Retry save")); await settled();
    assert.deepEqual(await calls(), [`update 1 ${Bw}`, "get", "get", `update 2 ${A}`]);
    assert.deepEqual(await stored(), { revision: 3, content: A });
  });

  await scenario("a third party's C between the failure and the read-back is a conflict", async () => {
    await open(A);
    await expectUpdates({ reply: false });
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Summary not saved'");
    await third("Gamma");
    await undo(); await changed("Saving…", A); await scheduled(); await fire();
    await waitFor(c, `document.querySelector('.summary-pane [role=alert]')?.textContent.includes(${JSON.stringify(CONFLICT)})`, "conflict shown");
    assert.deepEqual(await calls(), [`update 1 ${Bw}`, "get"]);
    assert.deepEqual(await stored(), { revision: 3, content: "Gamma" });
    assert.equal(await shown(), A);
  });

  await scenario("text typed during reconciliation is what gets written, and flush waits for it", async () => {
    await open(A);
    await expectUpdates({ reply: false });
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Summary not saved'");
    await expectGets({ hold: "read" });
    await type(" Delta"); await changed("Saving…", `${B} Delta`); await scheduled(); await fire(); await held("read");
    await type(" Echo"); await waitFor(c, `document.querySelector('.summary-pane .ProseMirror')?.textContent === ${JSON.stringify(`${B} Delta Echo`)}`);
    await delay(400);
    // Export flushes the pane first: it must wait out the read-back and the write.
    await page(clickText(".summary-toolbar button", "Export Markdown"));
    await delay(200);
    assert.ok(!(await calls()).includes("export"), "export waits for the reconciliation");
    await release("read"); await settled();
    const log = await calls();
    assert.deepEqual(log, [`update 1 ${Bw}`, "get", `update 2 ${B} Delta Echo\n`, "export"]);
    assert.deepEqual(await stored(), { revision: 3, content: `${B} Delta Echo\n` });
  });

  await scenario("a stale poll completing afterwards does not bring back old text", async () => {
    await open(A);
    await expectGets({ hold: "poll" });
    await page("window.__t2.tick()"); await held("poll");
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, "document.querySelector('.save-status[role=status]')?.textContent === 'Saved'");
    await release("poll"); await delay(400);
    assert.equal(await shown(), B, "the old poll reply is dropped");
    await type(" Zeta"); await changed("Saving…", `${B} Zeta`); await scheduled(); await fire(); await settled();
    assert.deepEqual(await stored(), { revision: 3, content: `${B} Zeta\n` }, "the next save is against the confirmed revision");
  });

  await scenario("normalisation: undoing to the editor's first text makes no write; after a save it writes the exact stored text", async () => {
    const raw = "* one\n* two";
    await open(raw);
    const first = await shown();
    await type(" more"); await changed("Saving…", first + " more"); await scheduled();
    await undo(); await changed("Saved", first);
    assert.deepEqual(await calls(), []);
    assert.deepEqual(await stored(), { revision: 1, content: raw }, "opening and undoing creates no revision");
    await expectUpdates({ hold: "edit" });
    await type(" more"); await changed("Saving…", first + " more"); await scheduled(); await fire(); await held("edit");
    await undo(); await changed("Saving…", first); await scheduled(); await fire();
    await release("edit"); await settled();
    const log = await calls();
    assert.equal(log.length, 2);
    assert.deepEqual(log[1], `update 2 ${raw}`, "the compensating write sends the exact stored text");
    assert.deepEqual(await stored(), { revision: 3, content: raw });
    // The editor writes its own form of the list (a trailing newline the stored text lacks), and
    // after an edit its undo comes back with a trailing empty paragraph: both count as unchanged.
    console.log(`  the editor's text of ${JSON.stringify(raw)} was written as ${JSON.stringify(log[0].slice("update 1 ".length))}`);
    assert.notEqual(log[0], `update 1 ${raw} more`, "the editor's form differs from the stored text");
  });

  await scenario("navigation with a conflicted summary draft opens the drafts dialog, and Stay keeps it", async () => {
    await open(A);
    await third("Gamma");
    await type(" Beta"); await changed("Saving…", B); await scheduled(); await fire();
    await waitFor(c, `document.querySelector('.summary-pane [role=alert]')?.textContent.includes(${JSON.stringify(CONFLICT)})`, "conflict shown");
    await page(clickText("button.nav-pill", "Dictation"));
    await waitFor(c, "Boolean(document.querySelector('.settings-drafts-dialog[open]'))", "drafts dialog");
    await page(clickText(".settings-drafts-dialog button", "Stay"));
    await waitFor(c, "!document.querySelector('.settings-drafts-dialog[open]')");
    assert.equal(await shown(), B);
    assert.deepEqual(await stored(), { revision: 2, content: "Gamma" });
  });

  await writeFile(resolve(out, "results.json"), JSON.stringify({ scope: "headless Edge, invented fixtures, held timers", results }, null, 2));
  console.log(JSON.stringify({ passed: results.length, results }, null, 2));
} catch (error) {
  await c.screenshot(resolve(out, "failure.png")); throw error;
} finally { await c.close(); await killBrowser(browser.child); }
