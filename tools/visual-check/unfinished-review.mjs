#!/usr/bin/env node
/**
 * Measures the Meetings row for recordings with no note against invented fixtures, never the
 * application: the list waits behind Review however few there are (KNEG-575, the owner's
 * decision of 2026-12-05), and Review opens it with Recover and Delete on each.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { pressText, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const withCount = (url, count) => {
  const target = new URL(url);
  target.searchParams.set("interrupted", String(count));
  return target.href;
};

const ROW = `(() => {
  const row = document.querySelector('.unfinished');
  const review = [...(row?.querySelectorAll('.unfinished-head button') ?? [])][0] ?? null;
  const items = [...document.querySelectorAll('.unfinished-item')];
  return {
    summary: row?.querySelector('.unfinished-count')?.textContent.trim() ?? null,
    review: review ? { text: review.textContent.trim(), expanded: review.getAttribute('aria-expanded') } : null,
    items: items.length,
    actions: items.map(item => [...item.querySelectorAll('button')].map(button => button.textContent.trim())),
    deleteAll: [...document.querySelectorAll('.unfinished-all')].map(button => button.textContent.trim()),
  };
})()`;

async function openMeetings(cdp, url) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await cdp.send("Page.navigate", { url });
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await pressText(cdp, "button.nav-pill", "Meetings");
  await waitFor(cdp, "Boolean(document.querySelector('.unfinished .unfinished-head button'))", "the unfinished row");
}

export async function runUnfinishedReview(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: false, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  try {
    browser = await launchEdge({ ...options, out, url: withCount(options.url, 1) });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");

    for (const count of [1, 3]) {
      const closed = {
        id: count === 1 ? "1" : "3",
        claim: `With ${count} recording${count === 1 ? "" : "s"} with no note, the list waits behind Review.`,
        expectation: `"${count} unfinished recording${count === 1 ? "" : "s"}", a Review button with aria-expanded="false", and no listed recording.`,
        note: `Fresh fixture load at 1280x800 with ?interrupted=${count}, fixture banner removed, Meetings opened from the rail with a real CDP pointer press.`,
      };
      try {
        await openMeetings(cdp, withCount(options.url, count));
        report.header.fixtureBannerRemoved = true;
        const measured = await cdp.evaluate(ROW);
        addCheck(report, { ...closed, measured,
          matches: measured.summary === `${count} unfinished recording${count === 1 ? "" : "s"}`
            && measured.review?.text === "Review" && measured.review.expanded === "false" && measured.items === 0 });
      } catch (error) {
        addCheck(report, { ...closed, measured: { failedAt: error.message }, matches: false });
      }

      const open = {
        id: count === 1 ? "2" : "4",
        claim: `Review opens the ${count === 1 ? "one recording" : `${count} recordings`} with Recover and Delete on each.`,
        expectation: `Hide with aria-expanded="true", ${count} listed, each with Recover and Delete; ${count === 1 ? "no Delete all" : `"Delete all ${count}"`}.`,
        note: "Review pressed with a real CDP pointer press on the same load.",
      };
      try {
        await pressText(cdp, ".unfinished-head button", "Review");
        await waitFor(cdp, `document.querySelectorAll('.unfinished-item').length === ${count}`, "the list");
        const measured = await cdp.evaluate(ROW);
        addCheck(report, { ...open, measured,
          matches: measured.review?.text === "Hide" && measured.review.expanded === "true" && measured.items === count
            && measured.actions.every(labels => labels.includes("Recover") && labels.includes("Delete"))
            && (count === 1 ? measured.deleteAll.length === 0 : measured.deleteAll.length === 1 && measured.deleteAll[0] === `Delete all ${count}`) });
      } catch (error) {
        addCheck(report, { ...open, measured: { failedAt: error.message }, matches: false });
      }
    }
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "unfinished-review.mjs")}\n`);
    else {
      const failed = failedChecks(await runUnfinishedReview(options));
      if (failed.length) {
        console.error(`unfinished-review: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`unfinished-review failed: ${error.message}`);
    process.exitCode = 1;
  }
}
