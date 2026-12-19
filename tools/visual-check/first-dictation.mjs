/** KNEG-653. A local destination without models, interrupted download, retry and practice. All inputs are simulated. */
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
  for (const type of ["keyDown", "keyUp"]) {
    const text = type === "keyDown" && key === "Enter" ? "\r" : undefined;
    await c.send("Input.dispatchKeyEvent", { type, key, code: key, windowsVirtualKeyCode, text });
  }
};
try {
  await c.send("Page.enable");
  await c.send("Emulation.setDeviceMetricsOverride", { width: 1120, height: 720, deviceScaleFactor: 1, mobile: false });
  await reload(c);
  const target = new URL(options.url);
  target.searchParams.set("setup", "interrupted");
  await c.send("Page.navigate", { url: target.href });
  await delay(500);
  await wait('Boolean(window.kw && location.search.includes("interrupted") && document.querySelector(".app-titlebar"))');
  await c.evaluate(removeFixtureBanner());
  await go("Dictation");
  await wait('Boolean(document.querySelector(".setup-local .action-iris"))');
  const read = () => c.evaluate('window.kw.setupReceipts()');
  const text = () => c.evaluate('document.querySelector(".setup-guide").innerText');
  const size = () => c.evaluate('document.querySelector(".setup-guide").scrollWidth <= document.querySelector(".setup-guide").clientWidth');
  assert.match(await text(), /63,657,290 bytes/);
  assert.match(await text(), /KB Whisper Base/);
  assert.match(await text(), /cloud service/i);
  assert.match(await text(), /Choose a different model/);
  assert.match(await c.evaluate('document.querySelector("#dictation-title").innerText'),/Set up local dictation/i);
  assert.equal(await size(),true);
  assert.deepEqual((await read()).downloads,[]);
  await c.evaluate('document.querySelector(".setup-choices").scrollIntoView({block:"center"})');
  await delay(380);
  await c.screenshot(resolve(out,"consent.png"));
  results.push("Opening setup shows model and runtime sizes, local behavior and alternatives before any download");

  await c.evaluate('document.querySelector(".setup-local button.action-iris").focus()');
  await key("Enter",13);
  await wait('document.querySelector(".setup-local").innerText.includes("Downloading")');
  await wait('document.querySelector(".setup-local").innerText.includes("Retry setup")');
  assert.deepEqual((await read()).downloads,[63657290]);
  assert.equal((await read()).model,null);
  await wait('document.querySelector(".setup-local").innerText.includes("55,295,450 bytes")');
  await c.screenshot(resolve(out,"retry.png"));
  await click(".setup-local .action-iris");
  await wait('document.querySelector(".setup-step").dataset.done === "true"');
  assert.deepEqual((await read()).downloads,[63657290,55295450]);
  assert.equal((await read()).model,"kb-whisper-base");
  assert.deepEqual((await read()).languages,["sv"]);
  results.push("Keyboard activation, interruption, progress, retry with cached engine and verified route choice");

  await click(".setup-step:nth-child(2) button");
  await wait('document.querySelector(".setup-step:nth-child(2)").dataset.done === "true"');
  assert.match(await text(), /Notepad/);
  await c.evaluate("window.kw.dictationFailed()");
  await delay(220);
  assert.equal(await c.evaluate('document.querySelector(".setup-count").innerText'),"2 / 3");
  await c.evaluate("window.kw.firstDictation()");
  await wait('document.querySelector(".setup-count").innerText === "3 / 3"');
  assert.match(await text(),/My first sentence/);
  await c.evaluate('document.querySelector(".setup-foot").scrollIntoView({block:"center"})');
  await delay(400);
  await c.screenshot(resolve(out,"practice.png"));
  await click(".setup-foot button");
  await wait('!document.querySelector(".setup-guide")');
  results.push("Mic check and external shortcut guidance, failed dictation does not count, inserted sentence finishes the guide");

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
