/** Trace keyboard navigation and visible geometry in both workspace layouts (KNEG-668). */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor, reload } from "./interactions.mjs";
import { clickText, openNotesEntry, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2)), out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out });
const c = await connectCdp(browser.target.webSocketDebuggerUrl);
const results = [];
const go = name => c.evaluate(clickText("button.nav-pill", name));
const key = async (key, windowsVirtualKeyCode) => {
  for (const type of ["rawKeyDown", "keyUp"]) {
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode });
  }
};
const expectTab = name => waitFor(c, `document.activeElement?.textContent === "${name}" &&
  document.activeElement.matches('.note-tabs [role=tab][aria-selected=true]') &&
  !document.getElementById(document.activeElement.getAttribute('aria-controls')).hidden`, name + " tab has focus");
async function measure(page, width, selectors) {
  await c.evaluate("document.fonts.ready.then(() => true)");
  await delay(400);
  const state = await c.evaluate(`(() => {
    const visible = [...document.querySelectorAll(${JSON.stringify(selectors)})].filter(node => node.getClientRects().length);
    return {
      overflow: document.documentElement.scrollWidth - innerWidth,
      active: document.activeElement?.getAttribute("role") || document.activeElement?.className,
      controls: visible.map(node => {
        const {x,y,width,height} = node.getBoundingClientRect();
        return [node.getAttribute("aria-label") || node.textContent.trim(), ...[x,y,width,height].map(Math.round)];
      }),
    };
  })()`);
  assert.ok(state.overflow <= 0);
  assert.ok(state.controls.length > 0);
  for (const [label, x, , w] of state.controls) assert.ok(x >= -1 && x + w <= width + 1, label + " fits horizontally");
  results.push({ page, width, ...state });
  await c.screenshot(resolve(out, page + "-" + width + ".png"));
}

try {
  await c.send("Page.enable");
  for (const [width, height] of [[1600, 980], [1120, 690]]) {
    await c.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    await reload(c);
    await waitFor(c, 'Boolean(document.querySelector(".app-titlebar") && window.kw)');
    await c.evaluate(removeFixtureBanner());
    await go("Meetings");
    await waitFor(c, 'Boolean(document.querySelector(".control-start:enabled") && document.querySelector(".recent"))');
    await c.evaluate('document.querySelector(".control-start").focus()');
    await measure("meetings", width, ".control-start, .upcoming h2, .recent h2");
    await key("Tab", 9);
    const next = await c.evaluate('document.activeElement.outerHTML.slice(0, 80)');
    assert.ok(!next.includes("control-start") && !next.startsWith("<body"), "Tab moves off Start");
    results.push({ next });
    await go("Notes");
    await waitFor(c, 'Boolean(document.querySelector(".notes-entry"))');
    await c.evaluate(openNotesEntry("Roadmap review — long transcript"));
    await waitFor(c, 'Boolean(document.querySelector(".note-title:enabled") && document.querySelector(".transcript"))');
    await c.evaluate('document.querySelector(".note-tabs [aria-selected=true]").focus()');
    await expectTab("Notes");
    await measure("notes", width, ".note-tabs button, .note-title, .note-actions button");
    await key("End", 35);
    await expectTab("Replay");
    await measure("replay", width, ".note-tabs button, .note-actions button");
    await key("ArrowRight", 39);
    await expectTab("Notes");
    await key("ArrowLeft", 37);
    await expectTab("Replay");
    await key("Home", 36);
    await expectTab("Notes");
    await go("Meetings");
    await waitFor(c, 'Boolean(document.querySelector(".control-start:enabled"))');
  }
  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log("Both layouts passed keyboard and horizontal overflow checks.");
} catch (error) {
  console.error(await c.evaluate('document.body.innerText.slice(0, 420)'));
  await c.screenshot(resolve(out, "failure.png"));
  throw error;
} finally {
  await c.close();
  await killBrowser(browser.child);
}
