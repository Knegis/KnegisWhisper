#!/usr/bin/env node
/**
 * Measures what the title bar's search says about search by meaning (KNEG-633, KNEG-634), against
 * invented fixtures, never the application. While search by meaning is off, the popup says so and
 * links to its switch on Settings > Local text models. While it is on and its search fails, the
 * popup says the meaning half didn't run, rather than reading as "nothing similar", and the word
 * results stay.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const QUERY = "roadmap";
const POPUP = `(() => ({
  note: document.querySelector('.titlebar-search-note')?.textContent.trim() ?? null,
  hint: Boolean(document.querySelector('button.titlebar-search-hint')),
  results: document.querySelectorAll('#titlebar-search-results [role=option]').length,
}))()`;

async function load(cdp, url) {
  await cdp.send("Page.navigate", { url });
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && window.kw)", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await cdp.evaluate(snippets.installInvokeStub());
}

async function search(cdp) {
  await cdp.evaluate("document.querySelector('.titlebar-search input').focus(); true");
  await cdp.send("Input.insertText", { text: QUERY });
  await waitFor(cdp, "document.querySelector('.titlebar-search-status')?.textContent !== 'Searching…'", "the words' results", 5000);
  await delay(800);
}

export async function runMeaningSearchNotes(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: false, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  const run = async (check, body) => {
    try { addCheck(report, { ...check, ...(await body()) }); }
    catch (error) { addCheck(report, { ...check, measured: { failedAt: error.message }, matches: false }); }
  };
  const on = `${options.url}${options.url.includes("?") ? "&" : "?"}semantic`;
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    report.header.fixtureBannerRemoved = true;

    await run({ id: "1", claim: "While search by meaning is off, the popup says so and links to its switch.",
      expectation: "A search with it off shows 'Search by meaning is off' under the results; pressing it opens Settings > Local text models.",
      note: "Fixtures without ?semantic, so search by meaning is off; the query typed in the title bar's field." }, async () => {
      await load(cdp, options.url);
      await search(cdp);
      const popup = await cdp.evaluate(POPUP);
      await cdp.evaluate("document.querySelector('button.titlebar-search-hint').click(); true");
      await waitFor(cdp, "document.querySelector('h1')?.textContent === 'Local text models'", "Local text models", 5000);
      const page = await cdp.evaluate("document.querySelector('h1')?.textContent");
      return { measured: { popup, page }, matches: popup.hint && (popup.note ?? "").includes("Search by meaning is off") && page === "Local text models" };
    });

    await run({ id: "2", claim: "While it is on and its search fails, the popup says the meaning half didn't run, and the word results stay.",
      expectation: "With semantic_search refused: 'Closest in meaning unavailable' with the reason, no off hint, and the word results still listed.",
      note: "Fixtures with ?semantic; semantic_search rejected by the invoke stub." }, async () => {
      await load(cdp, on);
      await cdp.evaluate(snippets.stubInvoke({ reject: { semantic_search: "Synthetic embedding failure" } }));
      await search(cdp);
      const popup = await cdp.evaluate(POPUP);
      return { measured: popup, matches: (popup.note ?? "").includes("Closest in meaning unavailable") && (popup.note ?? "").includes("Synthetic embedding failure") && !popup.hint && popup.results > 0 };
    });

    await run({ id: "3", claim: "While it is on and works, the popup adds neither line.",
      expectation: "With search by meaning on and answering: no unavailable line and no off hint.",
      note: "Fixtures with ?semantic, nothing refused." }, async () => {
      await load(cdp, on);
      await search(cdp);
      const popup = await cdp.evaluate(POPUP);
      return { measured: popup, matches: popup.note === null && !popup.hint };
    });

    await run({ id: "4", claim: "From the keyboard, the off line is reached with Tab, opens with Enter, and Escape on it leaves the search.",
      expectation: "Tab from the field focuses the off line; Escape there closes the popup and clears the field; a second search, Tab and Enter opens Local text models.",
      note: "Fixtures without ?semantic; a query that finds no notes, so the line is the only thing after the field; real CDP key presses." }, async () => {
      const key = async (key, code, keyCode) => {
        // Enter needs its text, or Chromium does not activate the focused button.
        await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode: keyCode, ...(key === "Enter" ? { text: "\r" } : {}) });
        await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: keyCode });
      };
      await load(cdp, options.url);
      await cdp.evaluate("document.querySelector('.titlebar-search input').focus(); true");
      await cdp.send("Input.insertText", { text: "zzqx nothing here" });
      await waitFor(cdp, "Boolean(document.querySelector('button.titlebar-search-hint'))", "the off line", 5000);
      await key("Tab", "Tab", 9);
      const focused = await cdp.evaluate("document.activeElement?.classList.contains('titlebar-search-hint') ?? false");
      await key("Escape", "Escape", 27);
      await delay(200);
      const afterEscape = await cdp.evaluate("({ open: Boolean(document.querySelector('.titlebar-search-popup')), query: document.querySelector('.titlebar-search input').value })");
      await cdp.evaluate("document.querySelector('.titlebar-search input').focus(); true");
      await cdp.send("Input.insertText", { text: "zzqx nothing here" });
      await waitFor(cdp, "Boolean(document.querySelector('button.titlebar-search-hint'))", "the off line again", 5000);
      await key("Tab", "Tab", 9);
      await key("Enter", "Enter", 13);
      await waitFor(cdp, "document.querySelector('h1')?.textContent === 'Local text models'", "Local text models", 5000);
      return { measured: { focused, afterEscape }, matches: focused && !afterEscape.open && afterEscape.query === "" };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "meaning-search-notes.mjs")}\n`);
    else {
      const failed = failedChecks(await runMeaningSearchNotes(options));
      if (failed.length) {
        console.error(`meaning-search-notes: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`meaning-search-notes failed: ${error.message}`);
    process.exitCode = 1;
  }
}
