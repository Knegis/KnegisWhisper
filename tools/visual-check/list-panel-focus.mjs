#!/usr/bin/env node
/**
 * Measures where keyboard focus is after the Notes list panel hides, against invented
 * fixtures, never the application (KNEG-581).
 *
 * The panel slides shut over 0.4s and is only invisible at the end of it. Every reading is
 * therefore taken after the slide as well as during it: focus that was dropped was dropped
 * when the slide ended.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, reload, waitFor, pressText } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

/** Longer than the slide (0.4s), so a reading after it is of the panel once invisible. */
const AFTER_SLIDE_MS = 700;
const FILTER = '#list-panel input[aria-label="Filter the library"]';
/** Where focus is: on the Show list button outside the panel, in the panel, on the page, or elsewhere. */
const FOCUS = `(() => {
  const active = document.activeElement;
  const panel = document.querySelector('#list-panel');
  return {
    onShowList: Boolean(active?.matches('button[aria-controls="list-panel"][aria-label="Show list"]')) && !panel.contains(active),
    inPanel: panel.contains(active),
    onPage: !active || active === document.body,
    panelHidden: panel.hidden,
    panelInert: panel.inert,
  };
})()`;

async function size(cdp, width, height) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
}

async function freshNotes(cdp) {
  await size(cdp, 1280, 800);
  await reload(cdp);
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await pressText(cdp, "button.nav-pill", "Notes");
  await waitFor(cdp, `Boolean(document.querySelector(${JSON.stringify(FILTER)})) && !document.querySelector('#list-panel').hidden`, "the open list panel");
}

const CHECKS = [
  {
    id: "1",
    claim: "The window narrows while focus is in the panel's filter field.",
    expectation: "With the panel hidden, at once and after the slide: focus is on the Show list button outside the panel, never on the page.",
    async measure(cdp) {
      await cdp.evaluate(`document.querySelector(${JSON.stringify(FILTER)}).focus()`);
      await size(cdp, 720, 520);
      await waitFor(cdp, "document.querySelector('#list-panel').hidden", "the panel to hide");
      await delay(60);
      const during = await cdp.evaluate(FOCUS);
      await delay(AFTER_SLIDE_MS);
      const after = await cdp.evaluate(FOCUS);
      return { measured: { during, after }, matches: during.onShowList && after.onShowList };
    },
  },
  {
    id: "2",
    claim: "A confirmation opened from the panel (Delete folder) is cancelled after the window narrowed behind it.",
    expectation: "The dialog closes, and after the slide focus is on the Show list button outside the panel, never on the page.",
    async measure(cdp) {
      // A real pointer press, so the button takes focus as it does for a person.
      await pressText(cdp, ".notes-folder-more", null);
      await waitFor(cdp, "Boolean(document.querySelector('.notes-context-menu'))", "the folder menu");
      await pressText(cdp, ".notes-context-menu button", "Delete folder");
      await waitFor(cdp, "Boolean(document.querySelector('dialog.confirm-dialog[open]'))", "the question");
      await size(cdp, 720, 520);
      await waitFor(cdp, "document.querySelector('#list-panel').hidden", "the panel to hide");
      await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
      await waitFor(cdp, "!document.querySelector('dialog.confirm-dialog[open]')", "the dialog to close");
      await delay(60);
      const during = await cdp.evaluate(FOCUS);
      await delay(AFTER_SLIDE_MS);
      const after = await cdp.evaluate(FOCUS);
      return { measured: { during, after }, matches: after.onShowList && !during.onPage };
    },
  },
  {
    id: "3",
    claim: "The panel is hidden with its own Hide list button, and its filter field is asked to take focus while it slides.",
    expectation: "At 0, 50, 100, 200 and 300 ms after the panel is marked hidden, timed in the page: the panel is hidden, the field does not take focus and focus is on the Show list button; the same after the slide.",
    async measure(cdp) {
      // Pressed and timed inside the page. A CDP pointer press pauses 150 ms after the release
      // (`press` in interactions.mjs), which is most of the first half of the slide, so the
      // first version of this check never saw the start of it.
      const tries = await cdp.evaluate(`(async () => {
        const field = document.querySelector(${JSON.stringify(FILTER)});
        const toggle = document.querySelector('#list-panel button.list-toggle');
        const panel = document.querySelector('#list-panel');
        toggle.focus();
        // The clock starts when the panel is marked hidden, which is when the slide starts:
        // the observer is told in the same task as React's commit, before anything is drawn.
        const marked = new Promise((done) => new MutationObserver((_, observer) => {
          if (panel.hidden) { observer.disconnect(); done(); }
        }).observe(panel, { attributes: true, attributeFilter: ['hidden'] }));
        toggle.click();
        await marked;
        const start = performance.now();
        const tries = [];
        for (const at of [0, 50, 100, 200, 300]) {
          const wait = at - (performance.now() - start);
          if (wait > 0) await new Promise((done) => setTimeout(done, wait));
          const ms = Math.round(performance.now() - start);
          const hidden = document.querySelector('#list-panel').hidden;
          field.focus();
          const tookFocus = document.activeElement === field;
          tries.push({ ms, hidden, tookFocus, ...${FOCUS} });
        }
        return tries;
      })()`);
      await delay(AFTER_SLIDE_MS);
      const after = await cdp.evaluate(FOCUS);
      const inSlide = tries.every((at) => at.ms < 400);
      return { measured: { tries, after },
        matches: tries.length === 5 && inSlide && tries.every((at) => at.hidden && !at.tookFocus && at.onShowList) && after.onShowList };
    },
  },
  {
    id: "4",
    claim: "The window narrows while the folder menu, opened from the panel, is still open.",
    expectation: "The resize closes the menu and hides the panel; at once and after the slide focus is on the Show list button outside the panel, never on the page.",
    async measure(cdp) {
      await pressText(cdp, ".notes-folder-more", null);
      await waitFor(cdp, "Boolean(document.querySelector('.notes-context-menu')?.contains(document.activeElement))", "the folder menu, holding focus");
      await size(cdp, 720, 520);
      await waitFor(cdp, "document.querySelector('#list-panel').hidden && !document.querySelector('.notes-context-menu')", "the panel to hide and the menu to close");
      await delay(60);
      const during = await cdp.evaluate(FOCUS);
      await delay(AFTER_SLIDE_MS);
      const after = await cdp.evaluate(FOCUS);
      return { measured: { during, after }, matches: during.onShowList && after.onShowList };
    },
  },
];

export async function runListPanelFocus(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: true, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    for (const { measure, ...check } of CHECKS) {
      const described = { ...check, note: "Fresh fixture load at 1280x800 on Notes, fixture banner removed. The window narrows to 720x520, which hides the panel." };
      try {
        await freshNotes(cdp);
        addCheck(report, { ...described, ...(await measure(cdp)) });
      } catch (error) {
        addCheck(report, { ...described, measured: { failedAt: error.message }, matches: false });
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "list-panel-focus.mjs")}\n`);
    else {
      const failed = failedChecks(await runListPanelFocus(options));
      if (failed.length) {
        console.error(`list-panel-focus: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`list-panel-focus failed: ${error.message}`);
    process.exitCode = 1;
  }
}
