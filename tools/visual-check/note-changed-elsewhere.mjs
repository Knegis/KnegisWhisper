#!/usr/bin/env node
/**
 * Measures a note changed elsewhere while it is open (KNEG-598), against invented fixtures, never
 * the application. The local API and the app's autosave both replace a note's title and text; the
 * app's save now says what it read, so a change made through the API since is not overwritten.
 * The API's write is driven here as the same command without what it read, which is how the local
 * API writes; the fixtures stand in for Rust's guarded update.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, pressText, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const NOTE = "Roadmap review — long transcript";
const ALERT = "document.querySelector('.save-status[role=alert]')?.textContent ?? ''";
const BUTTON = (label) => `[...document.querySelectorAll('.save-status[role=alert] button')].find(b => b.textContent.trim() === ${JSON.stringify(label)}) ?? null`;
const stored = (id) => `window.__TAURI_INTERNALS__.invoke('notes_get', { id: ${id} }).then(n => n.title)`;
const apiRename = (id, title) => `window.__TAURI_INTERNALS__.invoke('notes_update', { id: ${id}, request: { title: ${JSON.stringify(title)} } })`;

async function typeTitle(cdp, title) {
  await cdp.evaluate("document.querySelector('.note-title').focus(); document.querySelector('.note-title').select(); true");
  await cdp.send("Input.insertText", { text: title });
}

export async function runNoteChangedElsewhere(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: false, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  const run = async (check, body) => {
    try { addCheck(report, { ...check, ...(await body()) }); }
    catch (error) { addCheck(report, { ...check, measured: { failedAt: error.message }, matches: false }); }
  };
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && window.kw)", "the fixture shell");
    await cdp.evaluate(snippets.removeFixtureBanner());
    report.header.fixtureBannerRemoved = true;
    await pressText(cdp, "button.nav-pill", "Notes");
    await waitFor(cdp, "Boolean(document.querySelector('.notes-entry'))", "the library");
    await cdp.evaluate(snippets.openNotesEntry(NOTE));
    await waitFor(cdp, "document.querySelector('.note-title')?.disabled === false", "the note");
    const id = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_list_summaries', {}).then(list => list.find(n => n.title === ${JSON.stringify(NOTE)}).id)`);

    await run({ id: "1", claim: "A save made from what the editor read does not overwrite a change made through the API since.",
      expectation: "After the API renames the open note and the title is then typed in the editor: the stored title is still the API's, and the editor says the note was changed outside this window, offering Reload note and Keep my version.",
      note: "Notes at 1280x800; the API's write is notes_update without what it read; the typed title waits out autosave." }, async () => {
      await cdp.evaluate(apiRename(id, "Renamed through the API"));
      await typeTitle(cdp, "Typed in the app");
      await waitFor(cdp, `${ALERT}.includes('changed outside this window')`, "the conflict", 5000);
      const title = await cdp.evaluate(stored(id));
      const offers = await cdp.evaluate(`[Boolean(${BUTTON("Reload note")}), Boolean(${BUTTON("Keep my version")})]`);
      return { measured: { stored: title, offers }, matches: title === "Renamed through the API" && offers[0] && offers[1] };
    });

    await run({ id: "2", claim: "Keep my version saves what was typed over the other change, once asked.",
      expectation: "The stored title becomes the typed one and the conflict line goes.",
      note: "Same page; Keep my version pressed." }, async () => {
      await cdp.evaluate(`(${BUTTON("Keep my version")}).click(); true`);
      await waitFor(cdp, `!${ALERT}.includes('changed outside this window')`, "the line to go", 5000);
      await delay(300);
      const title = await cdp.evaluate(stored(id));
      return { measured: { stored: title }, matches: title === "Typed in the app" };
    });

    await run({ id: "3", claim: "Reload note shows the version stored elsewhere and drops what was typed.",
      expectation: "After another API rename and more typing: Reload note puts the API's title in the editor, the stored title stays the API's, and no failure is shown.",
      note: "Same page; the API renames again, the title is typed again, then Reload note pressed." }, async () => {
      await cdp.evaluate(apiRename(id, "API again"));
      await typeTitle(cdp, "Typed a second time");
      await waitFor(cdp, `${ALERT}.includes('changed outside this window')`, "the conflict", 5000);
      await cdp.evaluate(`(${BUTTON("Reload note")}).click(); true`);
      await waitFor(cdp, "document.querySelector('.note-title')?.value === 'API again'", "the stored title in the editor", 5000);
      await delay(1200);
      const title = await cdp.evaluate(stored(id));
      const alert = await cdp.evaluate(ALERT);
      return { measured: { stored: title, alert }, matches: title === "API again" && alert === "" };
    });

    await run({ id: "4", claim: "A Reload note whose read fails keeps what was typed and both choices.",
      expectation: "With notes_get refused, Reload note leaves the typed title in the editor and the conflict line with Reload note and Keep my version.",
      note: "Same page; the API renames again, the title is typed, notes_get is refused, then Reload note pressed." }, async () => {
      await cdp.evaluate(snippets.installInvokeStub());
      await cdp.evaluate(apiRename(id, "API third"));
      await typeTitle(cdp, "Typed a third time");
      await waitFor(cdp, `${ALERT}.includes('changed outside this window')`, "the conflict", 5000);
      await cdp.evaluate(snippets.stubInvoke({ reject: { notes_get: "Synthetic read failure" } }));
      await cdp.evaluate(`(${BUTTON("Reload note")}).click(); true`);
      await delay(1200);
      const title = await cdp.evaluate("document.querySelector('.note-title')?.value");
      const offers = await cdp.evaluate(`[Boolean(${BUTTON("Reload note")}), Boolean(${BUTTON("Keep my version")})]`);
      await cdp.evaluate(snippets.stubInvoke({ reject: { notes_get: null } }));
      return { measured: { title, offers }, matches: title === "Typed a third time" && offers[0] && offers[1] };
    });

    await run({ id: "5", claim: "Renaming a note whose legacy heading the editor removed is not refused over text changed elsewhere.",
      expectation: "For a note stored with a leading heading that repeats its title, after the API changes its text, typing a new title saves it, and the stored text stays the API's.",
      note: "A note created through the fixtures with '# Legacy title' at the top, opened from a fresh library read; the API's write changes only its text." }, async () => {
      // Check 4 left its conflict open; a page switch would ask about it. Reload note, now working, ends it.
      if ((await cdp.evaluate(ALERT)).includes("changed outside this window")) {
        await cdp.evaluate(`(${BUTTON("Reload note")}).click(); true`);
        await waitFor(cdp, `${ALERT} === ''`, "the conflict to end", 5000);
      }
      const legacy = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_create', ${JSON.stringify({ request: { title: "Legacy title", content: "# Legacy title\n\nBody text" } })})`);
      await pressText(cdp, "button.nav-pill", "Dictation");
      await pressText(cdp, "button.nav-pill", "Notes");
      await waitFor(cdp, "[...document.querySelectorAll('.notes-entry-title')].some(t => t.textContent === 'Legacy title')", "the legacy note", 5000);
      await cdp.evaluate(snippets.openNotesEntry("Legacy title"));
      await waitFor(cdp, "document.querySelector('.note-title')?.value === 'Legacy title' && document.querySelector('.note-title')?.disabled === false", "the legacy note open", 5000);
      await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_update', { id: ${legacy}, request: { content: 'Changed through the API' } })`);
      await typeTitle(cdp, "Renamed in the app");
      await delay(1500);
      const alert = await cdp.evaluate(ALERT);
      const after = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_get', { id: ${legacy} }).then(n => ({ title: n.title, content: n.content }))`);
      return { measured: { alert, after }, matches: alert === "" && after.title === "Renamed in the app" && after.content === "Changed through the API" };
    });

    const reopenLibrary = async (title) => {
      await pressText(cdp, "button.nav-pill", "Dictation");
      await pressText(cdp, "button.nav-pill", "Notes");
      await waitFor(cdp, `[...document.querySelectorAll('.notes-entry-title')].some(t => t.textContent === ${JSON.stringify(title)})`, title, 5000);
      await cdp.evaluate(snippets.openNotesEntry(title));
      await waitFor(cdp, `document.querySelector('.note-title')?.value === ${JSON.stringify(title)} && document.querySelector('.note-title')?.disabled === false`, `${title} open`, 5000);
    };

    await run({ id: "6", claim: "With nothing changed elsewhere, renaming a legacy note still saves its body without the repeated heading.",
      expectation: "A note stored with '# Old heading' at the top, renamed: the stored title is the new one and the stored text no longer starts with the heading.",
      note: "A note created through the fixtures; no write but the app's own. The native notes-smoke asserts the same." }, async () => {
      const legacy = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_create', ${JSON.stringify({ request: { title: "Old heading", content: "# Old heading\n\nKept body" } })})`);
      await reopenLibrary("Old heading");
      await typeTitle(cdp, "New heading");
      await delay(1800);
      const after = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_get', { id: ${legacy} }).then(n => ({ title: n.title, content: n.content }))`);
      return { measured: after, matches: after.title === "New heading" && after.content.trim() === "Kept body" };
    });

    await run({ id: "7", claim: "Text copied by Start from transcript is saved even when the title is changed before autosave runs.",
      expectation: "On a note with an empty body and a transcript: Start from transcript, then an immediate title edit; the stored text is the copied transcript.",
      note: "The seeded note with transcript rows, its body emptied through the API's path first; the title typed at once after the press." }, async () => {
      await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_update', { id: ${id}, request: { content: '' } })`);
      const title = await cdp.evaluate(stored(id));
      await reopenLibrary(title);
      await waitFor(cdp, "Boolean(document.querySelector('.start-from-transcript'))", "Start from transcript", 5000);
      await cdp.evaluate("document.querySelector('.start-from-transcript').click(); true");
      await waitFor(cdp, "document.querySelector('.note-title')?.disabled === false && Boolean(document.querySelector('.note-prose .ProseMirror')?.textContent.trim())", "the copied text", 5000);
      await typeTitle(cdp, "Copied then renamed");
      await delay(1800);
      const after = await cdp.evaluate(`window.__TAURI_INTERNALS__.invoke('notes_get', { id: ${id} }).then(n => ({ title: n.title, length: n.content.trim().length }))`);
      return { measured: after, matches: after.title === "Copied then renamed" && after.length > 0 };
    });
    await run({ id: "8", claim: "A failed replacement requires fresh consent before another external edit can be replaced.",
      expectation: "An uncertain write shows Retry save. Retry detects a newer API title and leaves it intact.",
      note: "The first guarded overwrite is refused by the IPC fixture after read-back." }, async () => {
      await cdp.evaluate(apiRename(id, "Remote v1"));
      await typeTitle(cdp, "Draft v1");
      await waitFor(cdp, `${ALERT}.includes('changed outside this window')`, "first conflict", 5000);
      await cdp.evaluate(snippets.stubInvoke({ reject: { notes_update: "Synthetic delivery failure" } }));
      await cdp.evaluate(`(${BUTTON("Keep my version")}).click(); true`);
      await waitFor(cdp, `Boolean(${BUTTON("Retry save")})`, "plain retry after a failed replacement", 5000);
      await cdp.evaluate(snippets.stubInvoke({ reject: { notes_update: null } }));
      await cdp.evaluate(apiRename(id, "Remote v2"));
      await cdp.evaluate(`(${BUTTON("Retry save")}).click(); true`);
      await waitFor(cdp, `Boolean(${BUTTON("Keep my version")})`, "second conflict", 5000);
      const title = await cdp.evaluate(stored(id));
      return { measured: { title }, matches: title === "Remote v2" };
    });
  } catch (error) {
    addCheck(report, { id: "setup", claim: "The fixture browser starts.", expectation: "Headless Edge exposes the fixture page.", measured: { failedAt: error.message }, matches: false });
  } finally {
    try { await cdp?.close(); }
    finally {
      await killBrowser(browser?.child);
      const markdown = renderMarkdown(report);
      await writeFile(resolve(out, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
      await writeFile(resolve(out, "report.md"), markdown);
      process.stdout.write(markdown);
    }
  }
  return report;
}

if (isEntryPoint(import.meta.url)) {
  try {
    const options = parseShellArgs(process.argv.slice(2));
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "note-changed-elsewhere.mjs")}\n`);
    else {
      const failed = failedChecks(await runNoteChangedElsewhere(options));
      if (failed.length) {
        console.error(`note-changed-elsewhere: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`note-changed-elsewhere failed: ${error.message}`);
    process.exitCode = 1;
  }
}
