#!/usr/bin/env node
/**
 * Measures Take notes (KNEG-369) against invented fixtures, never the application: the Meetings
 * page offers it only while a meeting is recorded and asks Rust to bring the meeting window
 * forward on its notes; the meeting window, asked, shows its notes tab and puts the keyboard in
 * the editor, or on the button that uncovers the notes when they are covered for a screen share.
 * The window's focus and placement are Rust's and are not measured here.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, pressText, reload, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const TAKE_NOTES = `[...document.querySelectorAll('.live-actions button')].find(b => b.textContent.trim() === 'Take notes') ?? null`;
const ASK = "window.dispatchEvent(new CustomEvent('meeting-notes-focus', { detail: null })); true";
const PANEL_STATE = `(() => {
  const tab = [...document.querySelectorAll('.notify-tabs [role=tab]')].find(b => b.getAttribute('aria-selected') === 'true');
  const active = document.activeElement;
  return {
    tab: tab?.textContent.trim() ?? null,
    focus: active?.matches('.ProseMirror') ? 'editor' : active?.tagName === 'BUTTON' ? 'button: ' + active.textContent.trim() : (active?.tagName ?? null),
  };
})()`;

async function freshMeetings(cdp) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
  await reload(cdp);
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await cdp.evaluate(snippets.installInvokeStub());
  await pressText(cdp, "button.nav-pill", "Meetings");
  await waitFor(cdp, "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Start recording' && !b.disabled)", "Start recording");
}

async function meetingWindow(cdp, url, excluded) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 440, height: 560, deviceScaleFactor: 1, mobile: false });
  await cdp.send("Page.navigate", { url: "about:blank" });
  await cdp.send("Page.navigate", { url: `${url}#meeting` });
  await waitFor(cdp, "typeof window.kw?.meetingState === 'function'", "the meeting window's fixtures");
  if (excluded) {
    // As floating-windows.mjs does: the window reports itself excluded from capture, so the notes are not covered.
    await cdp.evaluate(`(() => { const t = window.__TAURI_INTERNALS__; const orig = t.invoke.bind(t); t.invoke = async (cmd, args, opts) => { const r = await orig(cmd, args, opts); return cmd.startsWith('meeting_status') || cmd === 'get_meeting_status' ? { ...r, notificationExcluded: { state: 'active', evidence: 'stub' } } : r; }; return true; })()`);
  }
  await cdp.evaluate("kw.meetingState('recording'); true");
  await waitFor(cdp, "Boolean(document.querySelector('.notify-panel .notify-tabs'))", "the recording panel");
  await delay(500);
  // Start from the other tab with the keyboard elsewhere, so the ask has something to change.
  await cdp.evaluate("[...document.querySelectorAll('.notify-tabs [role=tab]')].find(b => b.textContent.trim() === 'Transcript').click(); document.activeElement?.blur(); true");
  await delay(200);
}

export async function runMeetingTakeNotes(options) {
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

    await run({ id: "1", claim: "With no meeting, the Meetings page offers no Take notes.",
      expectation: "Start recording shown, and no Take notes button.",
      note: "Fresh fixture load at 1280x800, banner removed, Meetings opened from the rail." }, async () => {
      await freshMeetings(cdp);
      report.header.fixtureBannerRemoved = true;
      const present = await cdp.evaluate(`Boolean(${TAKE_NOTES})`);
      return { measured: { takeNotes: present }, matches: present === false };
    });

    await run({ id: "2", claim: "While a meeting is recorded, Take notes is beside Discard and asks Rust once.",
      expectation: "After Start recording, Take notes sits before Discard in the meeting's actions; one press sends meeting_notes_focus once, with no arguments, and no error is shown.",
      note: "Same load; Start recording pressed with a real CDP pointer press, then Take notes the same way." }, async () => {
      await pressText(cdp, "button", "Start recording");
      await waitFor(cdp, `Boolean(${TAKE_NOTES})`, "Take notes");
      const order = await cdp.evaluate("[...document.querySelectorAll('.live-actions button')].map(b => b.textContent.trim())");
      await cdp.evaluate(snippets.clearStubCalls());
      await pressText(cdp, ".live-actions button", "Take notes");
      await waitFor(cdp, `${snippets.stubCalls("meeting_notes_focus")}.length > 0`, "the call");
      await delay(200);
      const calls = await cdp.evaluate(snippets.stubCalls("meeting_notes_focus"));
      const errors = await cdp.evaluate("[...document.querySelectorAll('.error, [role=alert]')].map(e => e.textContent.trim()).filter(Boolean)");
      return { measured: { order, calls, errors },
        matches: order.indexOf("Take notes") >= 0 && order.indexOf("Take notes") < order.indexOf("Discard") && calls.length === 1
          && Object.keys(calls[0] ?? {}).length === 0 && errors.length === 0 };
    });

    await run({ id: "3", claim: "Asked, the meeting window shows its notes and puts the keyboard in the editor.",
      expectation: "From the Transcript tab with nothing focused: My notes selected and the editor focused.",
      note: "The meeting window's own page (#meeting) at 440x560, recording, reported excluded from capture so the notes are not covered; the ask is the DOM event Rust's window_ipc::deliver dispatches." }, async () => {
      await meetingWindow(cdp, options.url, true);
      const before = await cdp.evaluate(PANEL_STATE);
      await cdp.evaluate(ASK);
      await delay(300);
      const after = await cdp.evaluate(PANEL_STATE);
      return { measured: { before, after }, matches: before.tab === "Transcript" && after.tab === "My notes" && after.focus === "editor" };
    });

    await run({ id: "4", claim: "When the notes are covered for a screen share, the ask does not uncover them.",
      expectation: "My notes selected, the keyboard on 'Show notes and calendar for this meeting', and the draft still not shown.",
      note: "The meeting window at 440x560, recording, not excluded from capture (the fixtures' default), so the notes are covered." }, async () => {
      await meetingWindow(cdp, options.url, false);
      await cdp.evaluate(ASK);
      await delay(300);
      const after = await cdp.evaluate(PANEL_STATE);
      const uncovered = await cdp.evaluate("Boolean(document.querySelector('.notify-panel .ProseMirror'))");
      return { measured: { after, uncovered },
        matches: after.tab === "My notes" && after.focus === "button: Show notes and calendar for this meeting" && uncovered === false };
    });
    await run({ id: "5", claim: "Asked while the notes are still loading, the window puts the keyboard in the editor once it is ready.",
      expectation: "At the ask the notes section reads 'Loading your notes…'; once they load, with no second ask, My notes is selected and the editor focused.",
      note: "The meeting window at 440x560, reported excluded from capture, with meeting_notes_get held back 1.5 s by a wrapper so the ask lands while the notes load." }, async () => {
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 440, height: 560, deviceScaleFactor: 1, mobile: false });
      await cdp.send("Page.navigate", { url: "about:blank" });
      await cdp.send("Page.navigate", { url: `${options.url}#meeting` });
      await waitFor(cdp, "typeof window.kw?.meetingState === 'function'", "the meeting window's fixtures");
      await cdp.evaluate(`(() => { const t = window.__TAURI_INTERNALS__; const orig = t.invoke.bind(t); t.invoke = async (cmd, args, opts) => { if (cmd === 'meeting_notes_get') await new Promise(r => setTimeout(r, 1500)); const r = await orig(cmd, args, opts); return cmd.startsWith('meeting_status') || cmd === 'get_meeting_status' ? { ...r, notificationExcluded: { state: 'active', evidence: 'stub' } } : r; }; return true; })()`);
      await cdp.evaluate("kw.meetingState('recording'); true");
      await waitFor(cdp, "Boolean(document.querySelector('.notify-panel .notify-tabs'))", "the recording panel");
      await waitFor(cdp, "document.querySelector('.notify-panel [role=tabpanel]:not([hidden])')?.textContent.includes('Loading your notes')", "the notes to be loading");
      const atAsk = await cdp.evaluate("document.querySelector('.notify-panel [role=tabpanel]:not([hidden])')?.textContent.trim().slice(0, 60) ?? null");
      await cdp.evaluate(ASK);
      await waitFor(cdp, "Boolean(document.querySelector('.notify-panel .ProseMirror'))", "the editor", 10000);
      await delay(600);
      const after = await cdp.evaluate(PANEL_STATE);
      return { measured: { atAsk, after }, matches: (atAsk ?? "").includes("Loading your notes") && after.tab === "My notes" && after.focus === "editor" };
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "meeting-take-notes.mjs")}\n`);
    else {
      const failed = failedChecks(await runMeetingTakeNotes(options));
      if (failed.length) {
        console.error(`meeting-take-notes: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`meeting-take-notes failed: ${error.message}`);
    process.exitCode = 1;
  }
}
