#!/usr/bin/env node
/**
 * Measures, against invented fixtures and never the application, transcript sections named by the
 * summary's topics (KNEG-449): time blocks until a summary names topics, the topics once it does,
 * and time blocks again once the person edits the summary. The fixtures' summary is written
 * without a model and names three topics, one for each third of the rows (`fixtureTopics`).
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

const NOTE = "Roadmap review — long transcript";
const OTHER = "Weekly sync — platform";
const TOPICS = ["Fixture topic: where things stand", "Fixture topic: the open questions", "Fixture topic: who does what next"];
const TITLES = "[...document.querySelectorAll('.transcript-section-title')].map(e => e.textContent.trim())";
const noteOpen = (title) => `(() => { const input = document.querySelector('.note-detail textarea[aria-label="Title"]'); return Boolean(input) && input.value === ${JSON.stringify(title)}; })()`;

async function open(cdp, title) {
  await cdp.evaluate(snippets.openNotesEntry(title));
  await waitFor(cdp, noteOpen(title), `"${title}" to open`);
  if (title === NOTE) await waitFor(cdp, `${TITLES}.length > 0`, "the transcript's sections");
  await delay(400);
}

const invoke = (cmd, args) => `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)})`;

// Supply the current revision on every regeneration, as the summary pane does.
const regenerate = `${invoke("note_summary_get", { id: 106 })}.then(s =>
  window.__TAURI_INTERNALS__.invoke("note_summary_generate", { id: 106, revision: s.revision, replaceEdited: true, retry: false }))`;

export async function runTranscriptTopics(options) {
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
    browser = await launchEdge({ ...options, out, width: 1440, height: 900 });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
    await reload(cdp);
    await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
    await cdp.evaluate(snippets.removeFixtureBanner());
    report.header.fixtureBannerRemoved = true;
    await cdp.evaluate(snippets.clickText("button.nav-pill", "Notes"));
    await waitFor(cdp, "Boolean(document.querySelector('.list-panel .notes-entry'))", "the Notes library");

    await run({ id: "1", claim: "With no summary, the transcript's sections are time blocks.",
      expectation: "Every section title reads as a clock range, \"m:ss – m:ss\".",
      note: "Fresh fixture load at 1440x900, banner removed, the long fixture note opened from the library." }, async () => {
      await open(cdp, NOTE);
      const titles = await cdp.evaluate(TITLES);
      return { measured: { titles }, matches: titles.length > 0 && titles.every((t) => /^\d+:\d\d – \d+:\d\d$/.test(t)) };
    });

    await run({ id: "2", claim: "Once a summary names topics, the sections are the topics, in order.",
      expectation: `After a summary is made and the note opened again, the section titles are exactly ${JSON.stringify(TOPICS)}, and every row is still in a section.`,
      note: "Summary settings given a provider and model, a summary made through the fixtures' note_summary_generate, then another note opened and this one again." }, async () => {
      await cdp.evaluate(`${invoke("summary_settings_set", { settings: { enabled: false, provider: "openai", model: "gpt-fixture", selfHostedUrl: null, enterprise: false, language: "match", contextBudget: 16384 } })}.then(() => true)`);
      const made = await cdp.evaluate(`${regenerate}.then(s => s.topics.length, e => String(e))`);
      await open(cdp, OTHER);
      await open(cdp, NOTE);
      const titles = await cdp.evaluate(TITLES);
      const lines = await cdp.evaluate("[...document.querySelectorAll('.transcript-section-count')].reduce((sum, e) => sum + parseInt(e.textContent, 10), 0)");
      // The note's rows, under 256 here, so the first page is all of them.
      const rows = await cdp.evaluate(`${invoke("note_transcript_rows", { id: 106 })}.then(p => p.rows.length)`);
      return { measured: { made, titles, lines, rows }, matches: made === 3 && JSON.stringify(titles) === JSON.stringify(TOPICS) && lines === rows };
    });

    await run({ id: "3", claim: "Adding a person, which makes the summary out of date, puts the time blocks back without reopening the note.",
      expectation: "With the topics showing, a person added through the note's own Add person form: every section title reads as a clock range, the note still open.",
      note: "A fresh summary made first; the form filled and submitted in the page (no CDP keystrokes); the fixtures mark the summary out of date, as Rust's freshness check does." }, async () => {
      await cdp.evaluate(`${regenerate}.then(() => true)`);
      await open(cdp, OTHER);
      await open(cdp, NOTE);
      const before = await cdp.evaluate(TITLES);
      await cdp.evaluate("[...document.querySelectorAll('.note-detail button')].find(b => b.textContent.trim() === 'Add person').click()");
      await waitFor(cdp, "Boolean(document.querySelector('form.note-people-form input[type=email]'))", "the Add person form");
      await cdp.evaluate(`(() => { const input = document.querySelector('form.note-people-form input[type=email]'); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set; set.call(input, 'bodil@example.com'); input.dispatchEvent(new Event('input', { bubbles: true })); return true; })()`);
      await delay(100);
      await cdp.evaluate("document.querySelector('form.note-people-form').requestSubmit()");
      let timedOut = false;
      try { await waitFor(cdp, `${TITLES}.every(t => /^\\d+:\\d\\d – \\d+:\\d\\d$/.test(t))`, "the time blocks to come back", 5000); }
      catch { timedOut = true; }
      const people = await cdp.evaluate("[...document.querySelectorAll('.note-people-list li')].map(li => li.textContent.trim())");
      const summary = await cdp.evaluate(`${invoke("note_summary_get", { id: 106 })}.then(s => ({ outdated: s.outdated, edited: s.edited, topics: s.topics.length }))`);
      const after = await cdp.evaluate(TITLES);
      const stillOpen = await cdp.evaluate(noteOpen(NOTE));
      return { measured: { before, after, stillOpen, timedOut, people, summary },
        matches: !timedOut && JSON.stringify(before) === JSON.stringify(TOPICS) && after.every((t) => /^\d+:\d\d – \d+:\d\d$/.test(t)) && stillOpen };
    });

    await run({ id: "4", claim: "Once the person edits the summary, the sections are time blocks again.",
      expectation: "After an edit saved through note_summary_update and the note opened again, every section title reads as a clock range.",
      note: "The edit is the fixtures' note_summary_update, as the summary pane's save sends it, on a summary made fresh again first." }, async () => {
      await cdp.evaluate(`${regenerate}.then(() => true)`);
      await cdp.evaluate(`${invoke("note_summary_get", { id: 106 })}.then(s => ${"window.__TAURI_INTERNALS__"}.invoke('note_summary_update', { id: 106, revision: s.revision, content: 'Edited by hand.' }))`);
      await open(cdp, OTHER);
      await open(cdp, NOTE);
      const titles = await cdp.evaluate(TITLES);
      return { measured: { titles }, matches: titles.length > 0 && titles.every((t) => /^\d+:\d\d – \d+:\d\d$/.test(t)) };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "transcript-topics.mjs")}\n`);
    else {
      const failed = failedChecks(await runTranscriptTopics(options));
      if (failed.length) {
        console.error(`transcript-topics: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`transcript-topics failed: ${error.message}`);
    process.exitCode = 1;
  }
}
