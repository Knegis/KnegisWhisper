/** Support reports, redaction and clipboard fallback with synthetic commands. */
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
const wait = expression => waitFor(c, expression);
const click = selector => c.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
const key = async (key, windowsVirtualKeyCode) => {
  for (const type of ["keyDown", "keyUp"]) {
    const text = type === "keyDown" && key === "Enter" ? "\r" : undefined;
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode, text });
  }
};
const section = 'section[aria-label="Recent problems"]';
const press = value => c.evaluate(clickText(section + " button", value));
const has = value => wait(`document.querySelector('${section}')?.innerText.includes(${JSON.stringify(value)})`);
try {
  await c.send("Emulation.setDeviceMetricsOverride", { width: 720, height: 680, deviceScaleFactor: 1, mobile: false });
  await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
  await c.evaluate(removeFixtureBanner());
  await c.evaluate(`(() => {
    const real = window.__TAURI_INTERNALS__.invoke;
    window.diag = { fail: true, deny: true, copy: [] };
    Object.defineProperty(navigator, "clipboard", {value: {writeText: async text => {
      if (diag.deny) throw new Error("SENTINEL_COPY");
      diag.copy.push(text);
    }}});
    window.__TAURI_INTERNALS__.invoke = async (command, args, opt) => {
      const result = await real(command, args, opt);
      if (command !== "diagnostics") return result;
      if (diag.fail) throw new Error("SENTINEL_KEY");
      return { ...result, logFile: "SENTINEL_PATH", recent: [{
        code:"KW-INS-02", reference:"1b096210ef6e4cc89ce8a8e9dc3aa787",
        problem:"Automatic insertion failed. The transcript was kept in this session until dismissal.",
        action:"Check for partial text. Copy from Dictation recovery before quitting. If the clipboard is busy, show the transcript and select the text."
      }] };
    };
  })()`);
  await go("Settings");
  await wait('Boolean(document.querySelector(".settings-sheet[open]"))');
  await click(".sheet-advanced");
  await click('button.sheet-tile[data-view="diagnostics"]');
  await has("Retry");
  assert.doesNotMatch(await c.evaluate("document.body.innerText"), /SENTINEL_KEY/);
  await c.evaluate("diag.fail = false");
  await press("Retry");
  await has("KW-INS-02");
  await has("Reference 1b096210ef");
  await has("before quitting");
  results.push("Opening reads the latest reports. Retry recovers from a failed read without rendering a raw exception.");
  await press("Copy support details");
  await has("select the details");
  assert.equal(await c.evaluate("diag.copy.length"),0);
  await click(section+" details summary");
  const preview=await c.evaluate('document.querySelector(".support-preview").textContent');
  assert.match(preview,/KW-INS-02 1b096210ef6e4cc89ce8a8e9dc3aa787/);
  assert.doesNotMatch(preview,/SENTINEL|Automatic insertion|clipboard/);
  await c.evaluate("diag.deny = false");
  await press("Copy support details");
  await has("Support details copied");
  assert.deepEqual(await c.evaluate("diag.copy"),[preview]);
  await delay(200);
  assert.equal(await c.evaluate(`document.querySelector('${section}').scrollWidth <= document.querySelector('${section}').clientWidth + 1`),true);
  await c.screenshot(resolve(out,"support-720.png"));
  results.push("A denied clipboard offers manual copy. The support preview and successful clipboard write match and omit private text.");
  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log(results.join("\n"));
} catch (error) {
  console.error(results, await c.evaluate("document.body.innerText.slice(0, 680)"));
  await c.screenshot(resolve(out, "failure.png"));
  throw error;
} finally {
  await c.close();
  await killBrowser(browser.child);
}
