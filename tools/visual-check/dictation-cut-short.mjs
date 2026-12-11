#!/usr/bin/env node
/**
 * Measures that a dictation cut short at the most a dictation keeps says so (KNEG-602), against
 * invented fixtures, never the application: `kw.dictationCutShort()` adds the history row Rust's
 * `record` writes for one and sends the outcome Rust sends. Nothing here records for 30 minutes.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const NOTE = "Only the first 30 minutes were kept";

export async function runDictationCutShort(options) {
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
    await waitFor(cdp, "Boolean(document.querySelector('.history-rows'))", "Dictation's history");
    await cdp.evaluate("kw.dictationCutShort(); true");

    await run({ id: "1", claim: "Dictation's result line says the dictation was cut short, how much was kept, and that the rest wasn't.",
      expectation: `The line under the controls reads 'Inserted … characters' and '${NOTE}', and isn't styled as an error.` }, async () => {
      await waitFor(cdp, `[...document.querySelectorAll('.control-note')].some(p => p.textContent.includes(${JSON.stringify(NOTE)}))`, "the result line", 5000);
      const line = await cdp.evaluate(`(() => { const p = [...document.querySelectorAll('.control-note')].find(p => p.textContent.includes(${JSON.stringify(NOTE)})); return { text: p.textContent, error: p.classList.contains('error') }; })()`);
      return { measured: line, matches: line.text.startsWith("Inserted ") && line.text.includes("wasn't recorded") && !line.error };
    });

    await run({ id: "2", claim: "Its history row says the same under its text, and reads as typed, not failed.",
      expectation: `The newest history row shows the dictation's text, '${NOTE}.' in its meta line, and no failure dot.` }, async () => {
      await waitFor(cdp, `(document.querySelector('.history-row .history-row-meta')?.textContent ?? '').includes(${JSON.stringify(NOTE)})`, "the history row", 5000);
      const row = await cdp.evaluate(`(() => { const li = document.querySelector('.history-row'); return { text: li.querySelector('.history-row-body').textContent, meta: li.querySelector('.history-row-meta').textContent, dot: Boolean(li.querySelector('.history-row-dot')) }; })()`);
      return { measured: row, matches: row.text.includes("first half hour") && row.meta.includes(`${NOTE}.`) && !row.dot };
    });
    await cdp.screenshot(resolve(out, "dictation.png"));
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "dictation-cut-short.mjs")}\n`);
    else {
      const failed = failedChecks(await runDictationCutShort(options));
      if (failed.length) {
        console.error(`dictation-cut-short: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`dictation-cut-short failed: ${error.message}`);
    process.exitCode = 1;
  }
}
