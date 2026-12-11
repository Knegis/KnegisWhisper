#!/usr/bin/env node
/**
 * Measures that a dictation cut short at the most a dictation keeps says so (KNEG-602), against
 * invented fixtures, never the application: `kw.dictationCutShort()` adds the history row Rust's
 * `record` writes for one, and sends the outcome to the dashboard and the minutes to the floating
 * microphone, as Rust's `report` does. Nothing here records for 30 minutes, and Rust reporting a
 * button's finish (`toggle_and_report`) is not exercised: the fixtures don't model it.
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

    await run({ id: "3", claim: "The floating microphone says the same, where a person dictating is looking, with no dictated text.",
      expectation: `On the floating microphone (#overlay), after the same outcome: a banner reading '${NOTE}', not an alert, not shown as an error, and none of the dictated text; Dismiss removes it.`,
      note: "The dashboard may be on another page or hidden in the tray; the review of 3b47e70." }, async () => {
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 280, height: 360, deviceScaleFactor: 1, mobile: false });
      await cdp.send("Page.navigate", { url: "about:blank" });
      await cdp.send("Page.navigate", { url: `${options.url.replace(/[#?].*$/, "")}#overlay` });
      await waitFor(cdp, "Boolean(window.kw && document.querySelector('.overlay, .microphone'))", "the floating microphone");
      await cdp.evaluate("kw.dictationState('idle'); kw.overlayFloating(); true");
      await new Promise((r) => setTimeout(r, 400));
      await cdp.evaluate("kw.dictationCutShort(); true");
      await waitFor(cdp, "Boolean(document.querySelector('.microphone-notice'))", "the notice", 5000);
      const banner = await cdp.evaluate(`(() => { const n = document.querySelector('.microphone-notice'); return { text: n.textContent, role: n.getAttribute('role'), tone: n.querySelector('.status-dot')?.dataset.tone ?? null, error: Boolean(document.querySelector('.microphone-error:not(.microphone-notice)')), body: document.body.textContent.includes('first half hour of a long dictation') }; })()`);
      await cdp.screenshot(resolve(out, "floating-microphone.png"));
      await cdp.evaluate("document.querySelector('.microphone-notice .microphone-error-close').click(); true");
      await new Promise((r) => setTimeout(r, 200));
      const dismissed = await cdp.evaluate("!document.querySelector('.microphone-notice')");
      return { measured: { ...banner, dismissed },
        matches: banner.text.includes(NOTE) && banner.role === "status" && banner.tone === "off" && !banner.error && !banner.body && dismissed };
    });

    await run({ id: "4", claim: "A dictation started by the shortcut clears what the floating microphone said last, and a cut-short notice replaces a stale error.",
      expectation: "On #overlay, with no press of its own button: an undismissed failure is cleared when the next dictation starts recording, and the notice for that dictation then shows; a failure still showing when a cut-short notice arrives gives way to it; an undismissed notice is cleared when the next dictation starts.",
      note: "The review of 8208148. State changes are the fixtures' dictation-state events, as Rust's are." }, async () => {
      const shown = () => cdp.evaluate("({ error: Boolean(document.querySelector('.microphone-error:not(.microphone-notice)')), notice: Boolean(document.querySelector('.microphone-notice')) })");
      const settle = () => new Promise((r) => setTimeout(r, 250));
      await cdp.evaluate("kw.dictationFailed(); true"); await settle();
      const failed = await shown();
      await cdp.evaluate("kw.dictationState('recording'); true"); await settle();
      const started = await shown();
      await cdp.evaluate("kw.dictationState('idle'); kw.dictationCutShort(); true"); await settle();
      const cut = await shown();
      await cdp.evaluate("kw.dictationFailed(); kw.dictationCutShort(); true"); await settle();
      const errorThenCut = await shown();
      await cdp.evaluate("kw.dictationState('recording'); true"); await settle();
      const nextStarted = await shown();
      await cdp.evaluate("kw.dictationState('idle'); true");
      return { measured: { failed, started, cut, errorThenCut, nextStarted },
        matches: failed.error && !started.error && !started.notice && cut.notice && !cut.error
          && errorThenCut.notice && !errorThenCut.error && !nextStarted.notice && !nextStarted.error };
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
