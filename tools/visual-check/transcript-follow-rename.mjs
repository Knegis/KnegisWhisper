/** KNEG-453/454 regression checks. Only invented browser fixtures are changed. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, reload, waitFor, press } from "./interactions.mjs";
import { clickText, openNotesEntry, centerOfText, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2));
const out = resolve(options.out);
await mkdir(out, { recursive: true });
let browser, cdp;
const results = [];
const key = async name => {
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: name });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: name });
  await delay(100);
};
const follow = () => cdp.evaluate("document.querySelector('.follow-chip')?.getAttribute('aria-pressed') === 'true'");
const click = async selector => press(cdp, await cdp.evaluate(centerOfText(selector, null)));

// A long library and a short window used to let Follow scroll the entire Notes
// workspace. Press actual text without scrollIntoView moving it for the test.
async function checkBottomLines(scheme) {
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 749, deviceScaleFactor: 1.5, mobile: false });
  await waitFor(cdp, "document.querySelector('.note-side-player audio')?.readyState >= 1");
  const positions = () => cdp.evaluate(`(() => {
    const read = selector => {
      const node = document.querySelector(selector);
      return [node.getBoundingClientRect().top, node.scrollTop];
    };
    return {
      library: read(".list-panel"), note: read(".note-body"),
      transcript: read(".note-side-body"), player: read(".note-side-player"),
    };
  })()`);
  // The final line and another fully visible line above it, with more text
  // below the fold. Neither click should move the reader's place.
  for (const [index, seconds, fromEnd] of [[-1, 680, 0], [-3, 658, 95]]) {
    await cdp.evaluate(`(() => {
      const body = document.querySelector(".note-side-body");
      body.scrollTop = body.scrollHeight - body.clientHeight - ${fromEnd};
    })()`);
    await waitFor(cdp, "document.querySelector('.follow-chip').getAttribute('aria-pressed') === 'false'");
    const point = await cdp.evaluate(`(() => {
      const line = [...document.querySelectorAll(".note-side .transcript-line")].at(${index});
      const rect = line.querySelector(".transcript-text").getBoundingClientRect();
      return { x: rect.left + 10, y: rect.top + 10 };
    })()`);
    const before = await positions();
    await press(cdp, point);
    await waitFor(cdp, `[...document.querySelectorAll(".note-side .transcript-line")].at(${index}).matches('[aria-current=true][aria-selected=true]')
      && document.querySelector(".note-side-player audio").currentTime >= ${seconds}`, "the clicked line to play");
    await delay(700); // Let the smooth reveal and its correction finish.
    assert.equal(await follow(), true);
    assert.deepEqual(await positions(), before, "playing visible text must keep Notes and the transcript in place");
    if (fromEnd === 0) {
      await cdp.screenshot(`${out}/${scheme}-last-line.png`);
      // Explicit centring still goes through the browser's reveal path.
      await click(".follow-chip");
      assert.equal(await follow(), false);
      await click(".follow-chip");
      await delay(700);
      assert.equal(await follow(), true);
      assert.deepEqual(await positions(), before, "centring the last line must stay inside the transcript");
    }
    await cdp.evaluate("document.querySelector('.note-side-player audio').pause()");
  }
}

try {
  browser = await launchEdge({ ...options, out, extraArgs: ["--inprivate"] });
  cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
  await cdp.send("Page.enable");
  for (const scheme of ["light", "dark"]) for (const width of [1000, 1440]) {
    await cdp.send("Emulation.setDeviceMetricsOverride", { width, height: 900, deviceScaleFactor: 1, mobile: false });
    await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
    await reload(cdp);
    await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))");
    await cdp.evaluate(removeFixtureBanner());
    await cdp.evaluate(clickText("button.nav-pill", "Notes"));
    await waitFor(cdp, "Boolean(document.querySelector('.notes-entry'))");
    await cdp.evaluate(openNotesEntry("Roadmap review — long transcript"));
    if (width < 1280) {
      await waitFor(cdp, "Boolean(document.querySelector('.note-detail [role=tab]'))");
      await cdp.evaluate(clickText(".note-detail [role=tab]", "Transcript"));
    }
    await waitFor(cdp, "document.querySelectorAll('.transcript-line').length === 54 && Boolean(document.querySelector('.follow-chip'))");
    await delay(350);
    const scroller = width < 1280 ? ".notes-main" : ".note-side-body";
    assert.equal(await follow(), true);
    assert.equal(await cdp.evaluate("[...document.querySelectorAll('.transcript-speaker')].filter(e => e.tagName === 'BUTTON' && e.tabIndex >= 0).length"), 0);
    assert.equal(await cdp.evaluate("[...document.querySelectorAll('.transcript-line')].filter(e => e.tabIndex === 0).length"), 1);
    await cdp.evaluate(`document.querySelector(${JSON.stringify(scroller)}).scrollTop += 150`);
    await waitFor(cdp, "document.querySelector('.follow-chip')?.getAttribute('aria-pressed') === 'false'", "unowned scroll releases Follow");
    await click(".follow-chip");
    await delay(700);
    assert.equal(await follow(), true, "app recenter keeps Follow on");
    await cdp.evaluate("document.querySelector('.transcript-line').focus({preventScroll:true})");
    await key("F2");
    await waitFor(cdp, "Boolean(document.querySelector('.transcript-rename input:focus'))");
    assert.equal(await follow(), false, "renaming releases Follow");
    await click(".follow-chip");
    assert.equal(await follow(), false, "Follow cannot restart while renaming");
    await click(".transcript-rename input");
    await key("Escape");
    assert.equal(await cdp.evaluate("document.activeElement === document.querySelector('.transcript-line')"), true);
    assert.equal(await follow(), false);
    const word = await cdp.evaluate("Boolean(document.querySelector('.transcript-line .transcript-word'))");
    if (word) {
      await cdp.evaluate("document.querySelector('.transcript-line .transcript-word').focus({preventScroll:true})");
      await key("F2");
      await waitFor(cdp, "Boolean(document.querySelector('.transcript-rename input:focus'))");
      await key("Escape");
    }
    await click(".follow-chip");
    // Interrupt the app's glide immediately; there is no 400 ms immunity.
    const point = await cdp.evaluate(centerOfText(scroller, null));
    await cdp.send("Input.dispatchMouseEvent", { type: "mouseWheel", ...point, deltaX: 0, deltaY: 160 });
    await waitFor(cdp, "document.querySelector('.follow-chip')?.getAttribute('aria-pressed') === 'false'", "wheel interrupts reveal");
    await cdp.screenshot(`${out}/${scheme}-${width}.png`);
    const checks = ["bounded rename Tab stops", "unowned scroll", "owned reveal", "F2 rename", "rename blocks Follow", "focus restoration", "word F2", "wheel interruption"];
    if (width === 1440) {
      await checkBottomLines(scheme);
      checks.push("bottom-line playback and recentering at 1280x749");
    }
    results.push({ scheme, width, checks });
  }
  await writeFile(`${out}/report.json`, JSON.stringify({ scope: "headless Edge, invented fixtures", results }, null, 2));
  console.log(JSON.stringify({ passed: results.length, results }));
} finally {
  if (cdp) await cdp.close();
  if (browser) await killBrowser(browser.child);
}
