#!/usr/bin/env node
/**
 * Measures search by meaning (KNEG-73) against invented fixtures, never the application: the
 * section on Settings > Local text models through install, the switch and its count, and the
 * title bar's "Closest in meaning" group while it is on and not while it is off. The fixtures have
 * no model; their "meaning" is a shared word, so this measures the screens and the wiring, not the
 * ranking, which was measured against the real model and server (docs/ENGINEERING_LOG.md).
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, reload, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const SECTION = "document.querySelector('[data-meaning-search]')";
const sectionState = `(() => {
  const s = ${SECTION};
  if (!s) return null;
  const sw = s.querySelector('input[role=switch]');
  return {
    buttons: [...s.querySelectorAll(':scope > button')].map(b => b.textContent.trim()),
    switch: sw ? sw.checked : null,
    rows: [...s.querySelectorAll('.row')].map(r => r.textContent.replace(/\\s+/g, ' ').trim()),
  };
})()`;
const QUERY = "localisation pass days";
const popup = `(() => {
  const p = document.querySelector('.titlebar-search-popup');
  if (!p) return null;
  return {
    group: Boolean(p.querySelector('.titlebar-search-group')),
    words: [...p.querySelectorAll('[id^=titlebar-hit-]')].length,
    meaning: [...p.querySelectorAll('[id^=titlebar-meaning-]')].map(b => b.id),
  };
})()`;

async function ask(cdp, query) {
  await cdp.evaluate(`(() => { const input = document.querySelector('.app-titlebar .titlebar-search input'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; input.focus(); set.call(input, ''); input.dispatchEvent(new Event('input', { bubbles: true })); set.call(input, ${JSON.stringify(query)}); input.dispatchEvent(new Event('input', { bubbles: true })); return true; })()`);
  await delay(700);
  return cdp.evaluate(popup);
}

export async function runMeaningSearch(options) {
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
    browser = await launchEdge({ ...options, out, width: 1280, height: 800 });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await reload(cdp);
    await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
    await cdp.evaluate(snippets.removeFixtureBanner());
    report.header.fixtureBannerRemoved = true;

    await run({ id: "1", claim: "Before the model is installed, the section offers Install with its size and no switch.",
      expectation: "On Settings > Local text models, the search-by-meaning section has one button, \"Install (635 MB)\", and no switch.",
      note: "Fresh fixture load at 1280x800; the screen opened through the Settings sheet." }, async () => {
      await cdp.evaluate(snippets.openSettingsScreen("Local text models"));
      await waitFor(cdp, `Boolean(${SECTION})`, "the search by meaning section");
      const state = await cdp.evaluate(sectionState);
      return { measured: state, matches: JSON.stringify(state.buttons) === JSON.stringify(["Install (635 MB)"]) && state.switch === null };
    });

    await run({ id: "2", claim: "Installed, the switch turns it on and the count says every line was read.",
      expectation: "After Install: a switch, off, and Remove; after the switch: on, and a \"Lines read\" row reading \"All N lines\".",
      note: "Install and the switch pressed in the page; the fixtures install at once and read every line at once." }, async () => {
      await cdp.evaluate(`[...${SECTION}.querySelectorAll('button')].find(b => b.textContent.startsWith('Install')).click()`);
      await waitFor(cdp, `Boolean(${SECTION}.querySelector('input[role=switch]'))`, "the switch");
      const installed = await cdp.evaluate(sectionState);
      await cdp.evaluate(`${SECTION}.querySelector('input[role=switch]').click()`);
      await waitFor(cdp, `${SECTION}.querySelector('input[role=switch]').checked && ${SECTION}.querySelectorAll('.row').length > 0`, "the count");
      const on = await cdp.evaluate(sectionState);
      return { measured: { installed, on },
        matches: installed.switch === false && installed.buttons.includes("Remove") && on.switch === true && on.rows.some((r) => /Lines read\s*All \d+ lines/.test(r)) };
    });

    await run({ id: "3", claim: "While it is on, the title bar lists lines by meaning after the words' hits, and one opens its note.",
      expectation: "A \"Closest in meaning\" label and at least one line option after the words' options; pressing the first opens that note.",
      note: "The question typed into the title bar's field in the page; the first meaning option pressed in the page." }, async () => {
      await cdp.evaluate("document.querySelector('dialog.settings-sheet[open]')?.close(); true");
      await cdp.evaluate(snippets.clickText("button.nav-pill", "Notes"));
      await waitFor(cdp, "Boolean(document.querySelector('.list-panel .notes-entry'))", "the Notes library");
      const state = await ask(cdp, QUERY);
      const first = state?.meaning[0] ?? null;
      let opened = null;
      if (first) {
        const title = await cdp.evaluate(`document.getElementById(${JSON.stringify(first)}).querySelector('strong').textContent.trim()`);
        await cdp.evaluate(`document.getElementById(${JSON.stringify(first)}).click()`);
        await delay(800);
        opened = { title, open: await cdp.evaluate(`(document.querySelector('.note-detail textarea[aria-label="Title"]')?.value ?? null)`) };
      }
      return { measured: { state, opened }, matches: state !== null && state.group && state.meaning.length > 0 && opened !== null && opened.open === opened.title };
    });

    await run({ id: "4", claim: "Turned off, the title bar lists no lines by meaning.",
      expectation: "After the switch is turned off, the same question shows no \"Closest in meaning\" label and no line option.",
      note: "The switch turned off on its screen, then the same question asked again." }, async () => {
      await cdp.evaluate(snippets.openSettingsScreen("Local text models"));
      await waitFor(cdp, `Boolean(${SECTION}?.querySelector('input[role=switch]'))`, "the switch");
      await cdp.evaluate(`${SECTION}.querySelector('input[role=switch]').click()`);
      await waitFor(cdp, `!${SECTION}.querySelector('input[role=switch]').checked`, "the switch to be off");
      await cdp.evaluate("document.querySelector('dialog.settings-sheet[open]')?.close(); true");
      const state = await ask(cdp, QUERY);
      return { measured: { state }, matches: state !== null && !state.group && state.meaning.length === 0 };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "meaning-search.mjs")}\n`);
    else {
      const failed = failedChecks(await runMeaningSearch(options));
      if (failed.length) {
        console.error(`meaning-search: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`meaning-search failed: ${error.message}`);
    process.exitCode = 1;
  }
}
