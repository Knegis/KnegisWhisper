#!/usr/bin/env node
/**
 * Measures what a failed notes save costs in the meeting window (KNEG-592), against invented
 * fixtures, never the application. With `meeting_notes_update` refused, a note typed in the
 * window stays on screen with the failure and Retry. The window's own Stop does not stop the
 * meeting while the latest edit is unsaved: it says so and offers Stop recording anyway, as the
 * Meetings page does (KNEG-418), which stops without asking the window again.
 *
 * Each window is its own page here, so Stop pressed on the Meetings page, which asks this window
 * over an event, is not reached; that path is the Meetings page's own and is not measured here.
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

const TYPED = "Decision: ship on Friday";
const ANYWAY = "[...document.querySelectorAll('.notify-panel button')].find(b => b.textContent.trim() === 'Stop recording anyway') ?? null";
const STATE = `(() => ({
  editor: document.querySelector('.notify-panel .ProseMirror')?.textContent ?? null,
  alerts: [...document.querySelectorAll('.notify-panel [role=alert], .notify-panel [role=status]')].map(e => e.textContent.trim()).filter(Boolean),
  anyway: Boolean(${ANYWAY}),
}))()`;

async function recordingWithNotes(cdp, url) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 440, height: 560, deviceScaleFactor: 1, mobile: false });
  await cdp.send("Page.navigate", { url: "about:blank" });
  await cdp.send("Page.navigate", { url: `${url}#meeting` });
  await waitFor(cdp, "typeof window.kw?.meetingState === 'function'", "the meeting window's fixtures");
  await cdp.evaluate(snippets.installInvokeStub());
  // Reported excluded from capture, so the notes are not covered (as meeting-take-notes.mjs does).
  await cdp.evaluate(snippets.stubInvoke({ merge: { meeting_status: { notificationExcluded: { state: "active", evidence: "stub" } } } }));
  await cdp.evaluate("kw.meetingState('recording'); true");
  await waitFor(cdp, "Boolean(document.querySelector('.notify-panel .ProseMirror[contenteditable=true]'))", "the notes editor");
  await delay(300);
}

async function typeNote(cdp) {
  await cdp.evaluate("document.querySelector('.notify-panel .ProseMirror').focus(); true");
  await cdp.send("Input.insertText", { text: TYPED });
}

async function pressStop(cdp) {
  await cdp.evaluate("document.querySelector('.notify-panel .notify-record').click(); true");
}

export async function runMeetingWindowSave(options) {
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

    await run({ id: "1", claim: "A note whose save is refused stays on screen, with the failure and Retry.",
      expectation: "After typing with meeting_notes_update refused, the editor still holds the text, the window says it couldn't save, and offers Retry save.",
      note: "The meeting window's page (#meeting) at 440x560, recording; meeting_notes_update rejected by the invoke stub." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: "Synthetic save failure" } }));
      await typeNote(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes(\"Couldn't save\"))", "the save failure", 5000);
      const state = await cdp.evaluate(STATE);
      return { measured: state, matches: (state.editor ?? "").includes(TYPED) && state.alerts.some(a => a.includes("Retry save")) };
    });

    await run({ id: "2", claim: "The window's Stop does not stop the meeting while the latest edit is unsaved, and says what Stop recording anyway costs.",
      expectation: "Stop pressed: no meeting_stop call, the meeting still recording, the text still in the editor, and a Stop recording anyway button beside a sentence saying the most recent edit may be missing.",
      note: "Same page; Stop pressed in the window's header." }, async () => {
      await cdp.evaluate(snippets.clearStubCalls());
      await pressStop(cdp);
      await waitFor(cdp, `Boolean(${ANYWAY})`, "Stop recording anyway", 5000);
      const state = await cdp.evaluate(STATE);
      const stops = await cdp.evaluate(snippets.stubCalls("meeting_stop"));
      return { measured: { ...state, stops: stops.length },
        matches: stops.length === 0 && (state.editor ?? "").includes(TYPED) && state.anyway
          && state.alerts.some(a => a.includes("most recent edit may be missing")) };
    });

    await run({ id: "3", claim: "Stop recording anyway stops the meeting without trying the failed save first.",
      expectation: "One meeting_stop call after the press, and no meeting_notes_update before it. A save after it, from the window's unmount, is expected and refused by Rust.",
      note: "Same page; Stop recording anyway pressed." }, async () => {
      await cdp.evaluate(snippets.clearStubCalls());
      await cdp.evaluate(`(${ANYWAY}).click(); true`);
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "the stop", 5000);
      await delay(300);
      const stops = await cdp.evaluate(snippets.stubCalls("meeting_stop"));
      const order = await cdp.evaluate("window.__chipStub.log.map(c => c.cmd).filter(c => c === 'meeting_stop' || c === 'meeting_notes_update')");
      const savedFirst = order.indexOf("meeting_notes_update") !== -1 && order.indexOf("meeting_notes_update") < order.indexOf("meeting_stop");
      return { measured: { stops: stops.length, order }, matches: stops.length === 1 && !savedFirst };
    });

    await run({ id: "4", claim: "A retry that succeeds takes the Stop recording anyway offer away again.",
      expectation: "With the refusal lifted, Retry save saves, the failure and Stop recording anyway are gone, and Stop then stops the meeting.",
      note: "A fresh meeting window page; refused save, Stop pressed, then the refusal lifted and Retry save pressed." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: "Synthetic save failure" } }));
      await typeNote(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes(\"Couldn't save\"))", "the save failure", 5000);
      await pressStop(cdp);
      await waitFor(cdp, `Boolean(${ANYWAY})`, "Stop recording anyway", 5000);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: null } }));
      await cdp.evaluate("[...document.querySelectorAll('.notify-panel button')].find(b => b.textContent.trim() === 'Retry save').click(); true");
      await waitFor(cdp, `!${ANYWAY}`, "the offer to go", 5000);
      const state = await cdp.evaluate(STATE);
      await cdp.evaluate(snippets.clearStubCalls());
      await pressStop(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "the stop", 5000);
      return { measured: state, matches: !state.anyway && !state.alerts.some(a => a.includes("Couldn't save")) };
    });

    await run({ id: "5", claim: "A Stop that fails while the notes can't save says why, and keeps the draft and the offer.",
      expectation: "With meeting_notes_update and meeting_stop both refused, Stop recording anyway shows the stop's error, the text stays in the editor, and the offer stays.",
      note: "A fresh meeting window page; both commands rejected by the invoke stub." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: "Synthetic save failure", meeting_stop: "Synthetic stop failure" } }));
      await typeNote(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes(\"Couldn't save\"))", "the save failure", 5000);
      await pressStop(cdp);
      await waitFor(cdp, `Boolean(${ANYWAY})`, "Stop recording anyway", 5000);
      await cdp.evaluate(`(${ANYWAY}).click(); true`);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes('Synthetic stop failure'))", "the stop's error", 5000);
      const state = await cdp.evaluate(STATE);
      return { measured: state, matches: (state.editor ?? "").includes(TYPED) && state.anyway && state.alerts.some(a => a.includes("Synthetic stop failure")) };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "meeting-window-save.mjs")}\n`);
    else {
      const failed = failedChecks(await runMeetingWindowSave(options));
      if (failed.length) {
        console.error(`meeting-window-save: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`meeting-window-save failed: ${error.message}`);
    process.exitCode = 1;
  }
}
