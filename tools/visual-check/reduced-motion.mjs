/** KNEG-683. Opening and resizing must leave an operable UI with reduced motion. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { measureSearchHit } from "./transcript-column.mjs";
import { connectCdp } from "./cdp.mjs";
import { waitFor, reload } from "./interactions.mjs";
import { clickText, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2)), out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out });
const c = await connectCdp(browser.target.webSocketDebuggerUrl);
const results = [];
const go = name => c.evaluate(clickText("button.nav-pill", name));
const wait = expression => waitFor(c, expression);
const click = selector => c.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
const key = async (key, windowsVirtualKeyCode) => {
  for (const type of ["keyDown", "keyUp"]) {
    const text = type === "keyDown" && key === "Enter" ? "\r" : undefined;
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode, text });
  }
};
try {
  await c.send("Page.enable");
  await c.send("Emulation.setEmulatedMedia", {features:[{name:"prefers-reduced-motion",value:"reduce"}]});
  await c.send("Emulation.setDeviceMetricsOverride", { width:1280, height:800, deviceScaleFactor:1, mobile:false });
  await reload(c);
  const microphone = 'button[aria-label^="Microphone:"]';
  await wait(`Boolean(window.kw && document.querySelector('${microphone}'))`);
  await c.evaluate(removeFixtureBanner());
  assert.equal(await c.evaluate('matchMedia("(prefers-reduced-motion: reduce)").matches'),true);
  await click(microphone);
  await wait("Boolean(document.querySelector('.chip-menu'))");
  // Visibility is set only after measuring the menu. A transition that keeps
  // it hidden through focus() strands the keyboard on the page even on fast machines.
  const menu = await c.evaluate(`(() => {
    const menu = document.querySelector('.chip-menu');
    const focused = menu.contains(document.activeElement);
    const style = getComputedStyle(menu);
    return { focused, visibility:style.visibility, duration:style.transitionDuration };
  })()`);
  assert.equal(menu.focused, true, JSON.stringify(menu));
  assert.equal(menu.visibility, "visible");
  await key("Escape",27);
  await wait("!document.querySelector('.chip-menu')");
  assert.equal(await c.evaluate(`document.activeElement.matches('${microphone}')`),true);
  results.push("New menu accepts keyboard focus immediately and Escape returns to the opener");
  await go("Notes");
  // Wait for the selected note to replace its loading placeholder before
  // toggling. The replacement Show list button lives in that note's header.
  await wait("Boolean(document.querySelector('.ProseMirror[contenteditable=true]') && document.querySelector('#list-panel button.list-toggle'))");
  for (const expanded of [false,true]) {
    await c.evaluate("document.querySelector('button.list-toggle').focus()");
    await key("Enter", 13);
    await wait(`document.activeElement?.matches('button.list-toggle[aria-expanded="${expanded}"]')`);
    assert.equal(await c.evaluate("document.getElementById('list-panel').inert"), !expanded);
  }
  results.push("Showing and hiding the Notes list both preserve focus");
  await click(".titlebar-search input");
  await c.evaluate("document.querySelector('.titlebar-search input').focus()");
  await wait("getComputedStyle(document.querySelector('.titlebar-search')).flexBasis === '360px'");
  assert.equal(await c.evaluate("getComputedStyle(document.querySelector('.titlebar-search')).transitionDuration"), "0s");
  results.push("Search still expands with no motion");
  const hit = await measureSearchHit(c, out, true);
  await writeFile(resolve(out, "search-hit.json"), JSON.stringify(hit, null, 2));
  assert.equal(hit.matches, true, JSON.stringify(hit.measured));
  results.push("The search hit stays above the player when the Transcript tab opens");
  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log(results.join("\n"));
} catch (error) {
  console.error(results, await c.evaluate("({ active: document.activeElement?.outerHTML.slice(0, 250), panel: document.getElementById('list-panel')?.hidden })"));
  await c.screenshot(resolve(out, "failure.png"));
  throw error;
} finally {
  await c.close();
  await killBrowser(browser.child);
}
