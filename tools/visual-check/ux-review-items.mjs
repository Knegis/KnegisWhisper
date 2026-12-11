#!/usr/bin/env node
/**
 * Measures three small changes from the 2026-12-10 UX review, against invented fixtures, never
 * the application: the setup guide can be opened again from Dictation (KNEG-632); a running
 * meeting application's name goes on either detection list with one press (KNEG-635); and while a
 * meeting is saved, the Meetings page says what Quit does (KNEG-631).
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

const AGAIN = "[...document.querySelectorAll('.task-guide-again button')].find(b => b.textContent.trim() === 'Show the setup guide') ?? null";

export async function runUxReviewItems(options) {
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
    await cdp.evaluate(snippets.installInvokeStub());

    await run({ id: "1", claim: "With the setup guide closed for good, Dictation still offers it, and it opens for the visit.",
      expectation: "No guide on Dictation (the fixtures' guide is done); 'Show the setup guide' at the foot of the task; pressing it shows the guide and the link goes; closing the guide brings the link back.",
      note: "Fixtures without ?setup, so the stored answer keeps the guide away." }, async () => {
      await waitFor(cdp, "Boolean(document.querySelector('.task-grid'))", "Dictation");
      const before = await cdp.evaluate(`({ guide: Boolean(document.querySelector('.setup-guide')), link: Boolean(${AGAIN}) })`);
      // Pressed from where it is, at the foot of the scrolled page, with a real pointer press.
      await pressText(cdp, ".task-guide-again button", "Show the setup guide");
      await waitFor(cdp, "Boolean(document.querySelector('.setup-guide'))", "the guide", 5000);
      await delay(400);
      const open = await cdp.evaluate(`(() => { const r = document.querySelector('.setup-guide').getBoundingClientRect(); return { guide: true, link: Boolean(${AGAIN}), top: Math.round(r.top), inView: r.top >= 0 && r.top < innerHeight }; })()`);
      const close = await cdp.evaluate("[...document.querySelectorAll('.setup-guide button')].map(b => b.textContent.trim())");
      await cdp.evaluate("[...document.querySelectorAll('.setup-guide button')].at(-1).click(); true");
      await waitFor(cdp, `!document.querySelector('.setup-guide') && Boolean(${AGAIN})`, "the guide closed", 5000);
      return { measured: { before, open, close }, matches: !before.guide && before.link && !open.link && open.inView };
    });

    await run({ id: "2", claim: "A running meeting application is silenced with one press, by the name it was detected as.",
      expectation: "On Settings > Meetings, 'Never count' beside a running application saves the lists with its name on the second and not the first, and the second text box shows it. There is no 'Count as a meeting' there: everything listed is already counted.",
      note: "The fixtures' running applications, the folded list opened; saves read from the invoke stub's log." }, async () => {
      await pressText(cdp, "button.nav-pill", "Settings");
      // The tile's text starts with its icon's letters, so it is found by how it ends.
      await cdp.evaluate("[...document.querySelectorAll('button.sheet-tile')].find(t => t.textContent.trim().endsWith('Meetings settings')).click(); true");
      await waitFor(cdp, "Boolean(document.querySelector('[data-surface=\"settings.meetings\"]'))", "Settings > Meetings", 5000);
      await cdp.evaluate("[...document.querySelectorAll('summary')].find(s => s.textContent.includes('Meeting applications running now'))?.click(); true");
      await waitFor(cdp, "Boolean(document.querySelector('.detected-app-actions button'))", "the actions", 5000);
      const labels = await cdp.evaluate("[...document.querySelectorAll('.detected-app-actions button')].map(b => b.textContent.trim())");
      const name = await cdp.evaluate("document.querySelector('.detected-app-actions button').getAttribute('aria-label').replace(/^Never count /, '').replace(/ as a meeting$/, '')");
      // From a list box left unchanged, as a person tabbing through would: its blur
      // has nothing to save, so the press makes the one write.
      await cdp.evaluate("document.querySelector('textarea[aria-label^=\"Program names that never count\"]').focus(); true");
      await cdp.evaluate(snippets.clearStubCalls());
      await pressText(cdp, ".detected-app-actions button", "Never count");
      await waitFor(cdp, `${snippets.stubCalls("meeting_set_detect_lists")}.length > 0`, "the save", 5000);
      await delay(300);
      await delay(500);
      const saves = await cdp.evaluate(snippets.stubCalls("meeting_set_detect_lists"));
      // One reload after the one save; the unchanged box's blur adds none.
      const reloads = (await cdp.evaluate(snippets.stubCalls("meeting_detect_lists"))).length;
      const lists = saves.at(-1).lists;
      const box = await cdp.evaluate("document.querySelector('textarea[aria-label^=\"Program names that never count\"]').value");
      const has = (list, n) => list.some(x => x.toLowerCase() === n.toLowerCase());
      return { measured: { labels, name, lists, box, saves: saves.length, reloads },
        matches: !labels.includes("Count as a meeting") && has(lists.block, name) && !has(lists.allow, name) && box.toLowerCase().includes(name.toLowerCase()) && saves.length === 1 && reloads === 1 };
    });

    await run({ id: "3", claim: "While a meeting is saved, the Meetings page says what Quit does.",
      expectation: "In the finishing state, the page says Quit asks first and can keep the recording for Recover.",
      note: "Meetings opened, the fixtures' meeting put into 'finishing' with kw.meetingState." }, async () => {
      await pressText(cdp, "button.nav-pill", "Meetings");
      await waitFor(cdp, "Boolean(document.querySelector('.task-grid'))", "Meetings", 5000);
      await cdp.evaluate("kw.meetingState('recording'); true");
      await delay(500);
      await cdp.evaluate("kw.meetingState('finishing'); true");
      await waitFor(cdp, "Boolean(document.querySelector('.live-finishing'))", "the finishing view", 5000);
      const notes = await cdp.evaluate("[...document.querySelectorAll('.live-finishing-note')].map(n => n.textContent.trim())");
      return { measured: { notes }, matches: notes.some(n => n.startsWith("Quit from the tray asks first") && n.includes("Recover")) };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "ux-review-items.mjs")}\n`);
    else {
      const failed = failedChecks(await runUxReviewItems(options));
      if (failed.length) {
        console.error(`ux-review-items: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`ux-review-items failed: ${error.message}`);
    process.exitCode = 1;
  }
}
