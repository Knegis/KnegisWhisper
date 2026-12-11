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
      return { unfiled: all.filter(n => n.folderId === null).length, folders: Object.entries(folders).map(([folderId, count]) => ({ folderId: Number(folderId), count })) };
    })()`);
    const folders = await cdp.evaluate("window.__TAURI_INTERNALS__.invoke('folders_list')");
    await cdp.evaluate(CUT);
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
