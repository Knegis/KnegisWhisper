#!/usr/bin/env node
/** Measures the three destructive questions against invented fixtures, never the application. */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, reload, waitFor, pressText } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const HISTORY_QUESTION = "Clear dictation history? Every saved dictation is deleted from this computer, not only the ones listed here. This can't be undone.";
const CALENDAR_QUESTION = "Disconnect Google Calendar? The sign-in for axel@example.com and the events copied from it are removed from this computer. Your notes aren't changed, and you can connect again.";
const VOICE_QUESTION = "Forget the voice “Ada”? Its voice data is deleted from this computer, so this person is no longer named automatically in new meetings. Names already saved in notes stay.";
const ACTIONS = [
  { label: "Clear history", question: HISTORY_QUESTION, cmd: "history_clear", selector: '[data-surface="dictation.history"] button' },
  { label: "Disconnect", question: CALENDAR_QUESTION, cmd: "calendar_disconnect", selector: '[data-calendar-provider="google"] button', args: { provider: "google" }, screen: "Calendar" },
  { label: "Forget voice", question: VOICE_QUESTION, cmd: "known_voice_delete", selector: '.known-voice button', args: { id: 1 }, screen: "Meetings" },
];

async function freshScreen(cdp, action) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1000, height: 720, deviceScaleFactor: 1, mobile: false });
  await reload(cdp);
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await cdp.evaluate(snippets.installInvokeStub());
  if (action.cmd === "known_voice_delete") {
    await cdp.evaluate(snippets.stubInvoke({ merge: { known_voices_status: {
      enabled: true, ready: true, reason: null, voices: [{ id: 1, displayName: "Ada", compatible: true }],
    } } }));
  }
  if (action.screen) {
    await cdp.evaluate(snippets.openSettingsScreen(action.screen));
  } else {
    await pressText(cdp, "button.nav-pill", "Dictation");
    await waitFor(cdp, "Boolean(document.querySelector('[data-surface=\"dictation.history\"]'))", "dictation history");
    await pressText(cdp, action.selector, "History options");
  }
  await waitFor(cdp, `([...document.querySelectorAll(${JSON.stringify(action.selector)})].some(button => button.textContent.trim() === ${JSON.stringify(action.label)} && !button.disabled))`, action.label);
}

export async function runDestructiveConfirms(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: false, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    for (const [index, action] of ACTIONS.entries()) {
      for (const answer of [false, true]) {
        const check = {
          id: String(index * 2 + (answer ? 2 : 1)),
          claim: `${action.label}, answered ${answer ? "yes" : "no"}.`,
          expectation: `One question, exactly "${action.question}"; ${answer ? `one ${action.cmd} call with the expected arguments` : `no ${action.cmd} call, dialog closed, focus back on ${action.label}, and its dialog action labelled ${action.label} with danger`}.`,
          note: "Fresh fixture load at 1000x720, fixture banner removed, invoke stub installed. The action is pressed with a real CDP pointer press.",
        };
        try {
          await freshScreen(cdp, action);
          report.header.fixtureBannerRemoved = true;
          await cdp.evaluate(snippets.clearStubCalls());
          await cdp.evaluate(snippets.scriptConfirm(answer));
          await pressText(cdp, action.selector, action.label);
          await waitFor(cdp, `${snippets.confirmQuestions()}.length > 0`, "the question");
          await waitFor(cdp, "!document.querySelector('dialog.confirm-dialog[open]')", "the dialog to close");
          if (answer) await waitFor(cdp, `${snippets.stubCalls(action.cmd)}.length > 0`, action.cmd);
          await delay(150);
          const questions = await cdp.evaluate(snippets.confirmQuestions());
          const buttons = await cdp.evaluate(snippets.confirmButtons());
          const calls = await cdp.evaluate(snippets.stubCalls(action.cmd));
          const closed = await cdp.evaluate("!document.querySelector('dialog.confirm-dialog[open]')");
          const focused = await cdp.evaluate(`([...document.querySelectorAll(${JSON.stringify(action.selector)})].find(button => button.textContent.trim() === ${JSON.stringify(action.label)})) === document.activeElement`);
          const correctArgs = !action.args || Object.entries(action.args).every(([key, value]) => calls[0]?.[key] === value);
          addCheck(report, { ...check, measured: { questions, buttons, calls, closed, focused },
            matches: questions.length === 1 && questions[0] === action.question
              && (answer ? calls.length === 1 && correctArgs
                : calls.length === 0 && closed && focused && buttons.length === 1 && buttons[0].text === action.label && buttons[0].danger === true),
          });
        } catch (error) {
          addCheck(report, { ...check, measured: { failedAt: error.message }, matches: false });
        }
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "destructive-confirms.mjs")}\n`);
    else {
      const failed = failedChecks(await runDestructiveConfirms(options));
      if (failed.length) {
        console.error(`destructive-confirms: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`destructive-confirms failed: ${error.message}`);
    process.exitCode = 1;
  }
}
