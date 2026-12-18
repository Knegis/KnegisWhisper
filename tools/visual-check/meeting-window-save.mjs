#!/usr/bin/env node
/** KNEG-652. Press Stop once while the meeting window has an unsaved draft. Uses synthetic fixtures only. */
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

    await run({ id: "2", claim: "Stop includes the unsaved draft even after a rejected save.",
      expectation: "The first press sends the latest edit with its session, without a second save attempt." }, async () => {
      await cdp.evaluate(snippets.clearStubCalls());
      await pressStop(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "the stop", 5000);
      const stops = await cdp.evaluate(snippets.stubCalls("meeting_stop"));
      const order = await cdp.evaluate("window.__chipStub.log.map(c => c.cmd).filter(c => c === 'meeting_stop' || c === 'meeting_notes_update')");
      const sent = stops[0]?.lastEdit?.[1]?.includes(TYPED);
      return { measured: { stops: stops.length, order, sent },
        matches: stops.length === 1 && order[0] === "meeting_stop" && !!stops[0].sessionId && sent };
    });
    await run({ id: "3", claim: "A stalled save and repeated presses still lead to one immediate Stop.",
      expectation: "One stop request arrives within a second while notes replies are held." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ delay: { meeting_notes_update: 6000, meeting_stop: 500 } }));
      await typeNote(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_notes_update")}.length > 0`, "the slow disk write", 5000);
      await cdp.evaluate("(() => { const b = document.querySelector('.notify-record'); b.click(); b.click(); return true; })()");
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "the stop", 1000);
      await delay(700);
      const stops = await cdp.evaluate(snippets.stubCalls("meeting_stop"));
      return { measured: { stops: stops.length }, matches: stops.length === 1 && stops[0].lastEdit[1].includes(TYPED) };
    });
    await run({ id: "4", claim: "Retry clears the save error while still recording.",
      expectation: "Retry save succeeds, the error is gone and Stop works." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: "Synthetic save failure" } }));
      await typeNote(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes(\"Couldn't save\"))", "the save failure", 5000);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: null } }));
      await cdp.evaluate("[...document.querySelectorAll('.notify-panel button')].find(b => b.textContent.trim() === 'Retry save').click(); true");
      await waitFor(cdp, "!document.querySelector('.notify-panel [role=alert]')", "the save error to clear", 5000);
      const state = await cdp.evaluate(STATE);
      await cdp.evaluate(snippets.clearStubCalls());
      await pressStop(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "the stop", 5000);
      return { measured: state, matches: !state.anyway && !state.alerts.some(a => a.includes("Couldn't save")) };
    });

    await run({ id: "5", claim: "A Stop that fails while the notes can't save says why, and keeps the draft.",
      expectation: "With meeting_notes_update and meeting_stop both refused, Stop shows its error and the text stays in the editor.",
      note: "A fresh meeting window page; both commands rejected by the invoke stub." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate(snippets.stubInvoke({ reject: { meeting_notes_update: "Synthetic save failure", meeting_stop: "Synthetic stop failure" } }));
      await typeNote(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes(\"Couldn't save\"))", "the save failure", 5000);
      await pressStop(cdp);
      await waitFor(cdp, "[...document.querySelectorAll('.notify-panel [role=alert]')].some(e => e.textContent.includes('Synthetic stop failure'))", "the stop's error", 5000);
      const state = await cdp.evaluate(STATE);
      return { measured: state, matches: (state.editor ?? "").includes(TYPED) && !state.anyway && state.alerts.some(a => a.includes("Synthetic stop failure")) };
    });
    await run({ id: "stop-immediately", claim: "Stop includes typing from the previous input event.",
      expectation: "The last edit is present without waiting for a debounced editor callback." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await typeNote(cdp);
      await pressStop(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_stop")}.length > 0`, "immediate Stop", 1000);
      const stops = await cdp.evaluate(snippets.stubCalls("meeting_stop"));
      const sent = stops[0]?.lastEdit?.[1]?.includes(TYPED);
      return { measured: { stops: stops.length, sent }, matches: stops.length === 1 && !!sent };
    });

    await run({ id: "6", claim: "A hidden indicator or stale document cannot authorize capture.",
      expectation: "Only a visible status in the current document answers the one-use challenge." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await cdp.evaluate("kw.meetingState('starting'); true");
      await waitFor(cdp,"document.querySelector('[data-recording-indicator]')?.textContent.includes('Preparing')","the starting indicator");
      await cdp.evaluate(snippets.clearStubCalls());
      const request = (id, documentId = "fixture-panel") => cdp.evaluate(`window.dispatchEvent(new CustomEvent("meeting-indicator-request",{ detail:${JSON.stringify({documentId, sessionId:"test", requestId:id})} })); true`);
      await request("stale","previous");
      await delay(100);
      await cdp.evaluate("document.querySelector('[data-recording-indicator]').style.display = 'none'; true");
      await request("hidden");
      await delay(100);
      await cdp.evaluate("document.querySelector('[data-recording-indicator]').style.display = ''; true");
      await request("shown");
      await waitFor(cdp, `${snippets.stubCalls("meeting_indicator_ack")}.length > 0`, "a painted acknowledgement");
      await request("shown");
      await delay(100);
      const replies = await cdp.evaluate(snippets.stubCalls("meeting_indicator_ack"));
      return { measured: { replies }, matches: replies.length === 1 && replies[0]?.requestId === "shown" };
    });
    await run({ id: "7", claim: "Main-window Stop collects a current edit without waiting for disk.",
      expectation: "Only the matching session sends an acknowledgement after staging the edit." }, async () => {
      await recordingWithNotes(cdp, options.url);
      await typeNote(cdp);
      await waitFor(cdp, `${snippets.stubCalls("meeting_notes_stage")}.length > 0`, "the staged note");
      const [edit] = await cdp.evaluate(snippets.stubCalls("meeting_notes_stage"));
      await cdp.evaluate(snippets.clearStubCalls());
      for (const sessionId of ["previous",edit.sessionId]) {
        await cdp.evaluate(`window.dispatchEvent(new CustomEvent("meeting-notes-handoff",{ detail:${JSON.stringify({documentId:edit.documentId,sessionId,requestId:sessionId})} })); true`);
      }
      await waitFor(cdp, `${snippets.stubCalls("meeting_notes_flush_ack")}.length > 0`, "the frozen draft");
      const order = await cdp.evaluate("window.__chipStub.log.map(c => c.cmd).filter(c => ['meeting_notes_stage','meeting_notes_flush_ack'].includes(c))");
      const replies = await cdp.evaluate(snippets.stubCalls("meeting_notes_flush_ack"));
      return { measured: { order, count: replies.length }, matches: replies.length === 1 && replies[0].sessionId === edit.sessionId && order.join() === 'meeting_notes_stage,meeting_notes_flush_ack' };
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
