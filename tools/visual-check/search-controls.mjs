/** KNEG-695. Compare the search pills in both themes and exercise pointer, keyboard and motion. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor, reload } from "./interactions.mjs";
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
  for (const type of ["rawKeyDown", "keyUp"]) {
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode });
  }
};
const read = () => c.evaluate(`(() => {
  const title = document.querySelector(".titlebar-search");
  const motion = getComputedStyle(title);
  const pill = (selector, peer) => {
    const element = document.querySelector(selector);
    const style = getComputedStyle(element);
    return {
      peer: getComputedStyle(document.querySelector(peer)).backgroundColor,
      fill: style.backgroundColor, ring: style.boxShadow.includes("inset"), border: style.borderWidth,
      outline: style.outlineStyle, stroke: style.outlineWidth, focused: element.matches(":focus-within"),
    };
  };
  return {
    basis: motion.flexBasis, duration: motion.transitionDuration, ease: motion.transitionTimingFunction,
    title: pill(".titlebar-search input", ".nav-pill:not([aria-current])"),
    notes: pill(".panel-search", ".notes-actions button.panel-action"),
  };
})()`);
const pointer = async selector => {
  const position = await c.evaluate(`(() => {
    const {x,y,width,height} = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2 };
  })()`);
  for (const type of ["mousePressed","mouseReleased"]) {
    await c.send("Input.dispatchMouseEvent", {type, ...position, button:"left", clickCount:1});
  }
};
try {
  await c.send("Page.enable");
  await c.send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  for (const scheme of ["light", "dark"]) {
    await c.send("Emulation.setEmulatedMedia", {features:[{name:"prefers-color-scheme",value:scheme},{name:"prefers-reduced-motion",value:"no-preference"}]});
    await reload(c);
    await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
    await c.evaluate(removeFixtureBanner());
    await go("Notes");
    await wait('Boolean(document.querySelector(".panel-search input") && document.querySelector(".notes-actions button.panel-action"))');
    await delay(800);
    const resting = await read();
    await c.screenshot(resolve(out,scheme+"-rest.png"));
    for (const field of [resting.title,resting.notes]) {
      assert.equal(field.ring,false);
      assert.equal(field.fill,field.peer);
      assert.equal(field.border,"0px");
    }
    assert.equal(resting.duration,"0.5s");
    assert.equal(resting.ease,"cubic-bezier(0.7, 0.01, 0.11, 0.96)");
    assert.equal(resting.basis,"320px");
    await pointer(".titlebar-search input");
    await delay(560);
    const open = await read();
    assert.equal(open.basis,"360px");
    assert.equal(open.title.ring,false);
    assert.equal(open.title.outline,"none");
    await key("Escape",27);
    await delay(560);
    assert.equal((await read()).basis,resting.basis);
    await pointer(".panel-search input");
    await delay(360);
    assert.equal((await read()).notes.outline,"none");
    await key("Tab",9);
    for (const type of ["keyDown","keyUp"]) {
      await c.send("Input.dispatchKeyEvent",{type, key:"Tab", code:"Tab", windowsVirtualKeyCode:9, modifiers:8});
    }
    await delay(400);
    const keyboard = await read();
    assert.ok(keyboard.notes.focused);
    assert.equal(keyboard.notes.ring,false);
    assert.equal(keyboard.notes.outline,"solid");
    assert.equal(keyboard.notes.stroke,"2px");
    await c.screenshot(resolve(out,scheme+"-keyboard.png"));
    const before = await c.evaluate('document.querySelectorAll(".notes-entry").length');
    await c.send("Input.insertText", {text:"no-title-matches-this-zz2018"});
    await wait('document.querySelectorAll(".notes-entry").length === 0');
    assert.ok(before > 0);
    results.push({scheme,resting,open,keyboard});
  }
  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log("Search controls verified in both themes");
} catch (error) {
  console.error(results, await c.evaluate("document.body.innerText.slice(0, 680)"));
  await c.screenshot(resolve(out, "failure.png"));
  throw error;
} finally {
  await c.close();
  await killBrowser(browser.child);
}
