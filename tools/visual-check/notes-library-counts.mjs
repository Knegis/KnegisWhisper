#!/usr/bin/env node
/**
 * Measures the Notes library past its newest notes (KNEG-601), against invented fixtures, never
 * the application. The library loads the most recently edited notes, at most a hundred, and used
 * to build its folders and their counts from those alone: a folder whose notes were all older read
 * 0 and "No notes in this folder.". The fixtures hold far fewer than a hundred, so the library's
 * own read is cut to its single newest note here; every folder count must still be the fixtures'
 * count, and every open folder and the notes in none must still list all their notes.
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

// The library's own read (no folder, no unfiled, no person) is cut to the newest note.
const CUT = `(() => { const t = window.__TAURI_INTERNALS__; const orig = t.invoke.bind(t); t.invoke = async (cmd, args, opts) => {
  const r = await orig(cmd, args, opts);
  const own = cmd === 'notes_list_summaries' && !args?.folderId && !args?.unfiled && !args?.person && args?.limit == null;
  return own ? r.slice(0, 1) : r; }; return true; })()`;
const SHOWN = `(() => ({
  folders: [...document.querySelectorAll('.notes-folder')].map(f => ({
    name: f.querySelector('.notes-folder-name')?.textContent.trim(),
    count: Number(f.querySelector('.notes-folder-count')?.textContent.replace(/\\D+/g, '')),
    listed: f.querySelectorAll('.notes-folder-notes .notes-entry').length,
    empty: f.querySelector('.notes-folder-empty')?.textContent.trim() ?? null,
  })),
  unfiled: (() => { const s = [...document.querySelectorAll('.panel-section')].find(x => x.querySelector('.panel-label')?.textContent.trim() === 'not in a folder'); return s ? s.querySelectorAll('.notes-entry').length : 0; })(),
}))()`;

export async function runNotesLibraryCounts(options) {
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
    await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))", "the fixture shell");
    await cdp.evaluate(snippets.removeFixtureBanner());
    report.header.fixtureBannerRemoved = true;
    // Counted from the fixtures' whole note list, not from the command under test.
    const expected = await cdp.evaluate(`(async () => {
      const all = await window.__TAURI_INTERNALS__.invoke('notes_list', { noteType: null, folderId: null, person: null, limit: null });
      const folders = {};
      for (const n of all) if (n.folderId !== null) folders[n.folderId] = (folders[n.folderId] ?? 0) + 1;
      return { newest: [...all].sort((a, b) => (b.updatedAt ?? '').localeCompare(a.updatedAt ?? '') || b.id - a.id)[0]?.id ?? null,
        notes: all.map(n => ({ id: n.id, folderId: n.folderId })),
        unfiled: all.filter(n => n.folderId === null).length, folders: Object.entries(folders).map(([folderId, count]) => ({ folderId: Number(folderId), count })) };
    })()`);
    const folders = await cdp.evaluate("window.__TAURI_INTERNALS__.invoke('folders_list')");
    await cdp.evaluate(CUT);
    await cdp.evaluate(snippets.installInvokeStub());
    await pressText(cdp, "button.nav-pill", "Notes");
    await waitFor(cdp, "document.querySelectorAll('.notes-folder').length > 0", "the folders");
    await delay(1500);
    const shown = await cdp.evaluate(SHOWN);

    await run({ id: "1", claim: "Each folder's count is the number of notes it holds, not the number the library loaded.",
      expectation: "Every folder's count equals notes_counts' count for it (0 for a folder with none).",
      note: "Notes opened from the rail at 1280x800, with the library's own read cut to its newest note." }, async () => {
      const want = Object.fromEntries(folders.map(f => [f.name, expected.folders.find(c => c.folderId === f.id)?.count ?? 0]));
      const got = Object.fromEntries(shown.folders.map(f => [f.name, f.count]));
      return { measured: { want, got }, matches: JSON.stringify(want) === JSON.stringify(got) };
    });

    await run({ id: "2", claim: "An open folder lists all its notes, though none or few were among those the library loaded.",
      expectation: "Every folder lists as many notes as it holds, and none that holds notes says 'No notes in this folder.'.",
      note: "Same page; every folder open, as the library starts." }, async () => {
      const holds = (name) => expected.folders.find(c => c.folderId === folders.find(f => f.name === name)?.id)?.count ?? 0;
      const wrong = shown.folders.filter(f => f.listed !== holds(f.name) || (holds(f.name) > 0 && f.empty !== null));
      return { measured: { folders: shown.folders.map(f => ({ ...f, holds: holds(f.name) })) }, matches: shown.folders.length > 0 && wrong.length === 0 };
    });

    await run({ id: "3", claim: "The notes in no folder are all listed, though the library loaded fewer.",
      expectation: "The 'not in a folder' section lists as many notes as notes_counts' unfiled count.",
      note: "Same page." }, async () => {
      return { measured: { want: expected.unfiled, got: shown.unfiled }, matches: shown.unfiled === expected.unfiled };
    });

    await run({ id: "4", claim: "A note shown only by its folder's own read can be dragged to another folder.",
      expectation: "A drop of an older note, one the library's own read did not bring, onto another folder sends notes_set_folder for it with that folder.",
      note: "Same page; the drop is a DOM drop event carrying the note's id, as a drag from the list sets it." }, async () => {
      const older = expected.notes.find(n => n.folderId !== null && n.id !== expected.newest);
      const other = folders.find(f => f.id !== older?.folderId);
      if (!older || !other) throw new Error("the fixtures have no older filed note and second folder");
      await cdp.evaluate(snippets.clearStubCalls());
      await cdp.evaluate(`(() => {
        const section = [...document.querySelectorAll('.notes-folder')].find(f => f.querySelector('.notes-folder-name')?.textContent.trim() === ${JSON.stringify(other.name)});
        const data = new DataTransfer(); data.setData('application/x-knegiswhisper-note', '${older.id}');
        section.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
        return true; })()`);
      await waitFor(cdp, `${snippets.stubCalls("notes_set_folder")}.length > 0`, "the move", 5000);
      const moves = await cdp.evaluate(snippets.stubCalls("notes_set_folder"));
      return { measured: { note: older.id, to: other.id, moves }, matches: moves.length === 1 && moves[0].id === older.id && moves[0].folderId === other.id };
    });

    await run({ id: "5", claim: "A folder whose own read fails says so with Retry, and the other groups still list their notes.",
      expectation: "With one folder's read refused: that folder says it couldn't read its notes and offers Retry, every other folder and the notes in no folder list all theirs; after Retry with the refusal lifted, that folder lists all its notes too.",
      note: "A fresh load; the library's own read cut again, and one folder's read refused until Retry." }, async () => {
      const target = folders.find(f => (expected.folders.find(c => c.folderId === f.id)?.count ?? 0) > 0 && !expected.notes.some(n => n.id === expected.newest && n.folderId === f.id));
      if (!target) throw new Error("no folder with only older notes");
      await cdp.send("Page.reload");
      await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))", "the fixture shell");
      await cdp.evaluate(snippets.removeFixtureBanner());
      await cdp.evaluate(CUT);
      await cdp.evaluate(`(() => { window.__refuseFolder = ${target.id}; const t = window.__TAURI_INTERNALS__; const orig = t.invoke.bind(t); t.invoke = async (cmd, args, opts) => {
        if (cmd === 'notes_list_summaries' && window.__refuseFolder !== null && args?.folderId === window.__refuseFolder) throw new Error('Synthetic read failure');
        return orig(cmd, args, opts); }; return true; })()`);
      await pressText(cdp, "button.nav-pill", "Notes");
      await waitFor(cdp, "[...document.querySelectorAll('.notes-folder-empty')].some(p => p.textContent.includes(\"Couldn't read this folder's notes\"))", "the failed folder", 8000);
      const during = await cdp.evaluate(SHOWN);
      const holds = (name) => expected.folders.find(c => c.folderId === folders.find(f => f.name === name)?.id)?.count ?? 0;
      const othersWhole = during.folders.filter(f => f.name !== target.name).every(f => f.listed === holds(f.name)) && during.unfiled === expected.unfiled;
      await cdp.evaluate("window.__refuseFolder = null; [...document.querySelectorAll('.notes-folder-empty button')].find(b => b.textContent.trim() === 'Retry').click(); true");
      await waitFor(cdp, `[...document.querySelectorAll('.notes-folder')].some(f => f.querySelector('.notes-folder-name')?.textContent.trim() === ${JSON.stringify(target.name)} && f.querySelectorAll('.notes-entry').length === ${holds(target.name)})`, "the folder after Retry", 8000);
      return { measured: { target: target.name, during, othersWhole }, matches: othersWhole };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "notes-library-counts.mjs")}\n`);
    else {
      const failed = failedChecks(await runNotesLibraryCounts(options));
      if (failed.length) {
        console.error(`notes-library-counts: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`notes-library-counts failed: ${error.message}`);
    process.exitCode = 1;
  }
}
