/** KNEG-696. Device-free live changes from both recording surfaces and provider limits. */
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
try {
  const snippets = await import("./snippets.mjs");
  const select = ".live-language select";
  const set = code => c.evaluate(`(() => {
    const pick=document.querySelector(".live-language select");
    window.kw.holdLanguage();
    pick.focus(); pick.value=${JSON.stringify(code)}; pick.dispatchEvent(new Event("change",{bubbles:true})); return true;
  })()`);
  const recording = async () => {
    await c.evaluate('kw.liveLanguage("meeting:local","sv"); kw.meetingState("recording"); true');
    await wait('document.querySelector(".live-language select")?.value === "sv"');
  };
  const change = async () => {
    await set("en");
    await wait('document.querySelector(".live-language [role=status]")?.textContent.includes("Switching to English")');
    assert.equal(await c.evaluate('document.querySelector(".live-language select").getAttribute("aria-disabled")'),"true");
    const stop = await c.evaluate('document.querySelector(".notify-record,.glass-action-signal")?.disabled');
    assert.equal(stop,false);
    await c.evaluate("kw.releaseLanguage(); true");
    await wait('document.querySelector(".live-language [role=status]")?.textContent.includes("English from 0:07")');
    assert.equal(await c.evaluate('document.querySelector(".live-language select").value'), "en");
    assert.equal(await c.evaluate('document.activeElement===document.querySelector(".live-language select")'),true);
  };
  await c.send("Page.enable");
  for (const width of [720,1280]) {
    await c.send("Emulation.setDeviceMetricsOverride", { width, height: width===720?550:790, deviceScaleFactor:1, mobile:false });
    await reload(c);
    await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
    await c.evaluate(removeFixtureBanner());
    await go("Meetings");
    await recording();
    await change();
    await c.evaluate('document.querySelector(".live-language select").scrollIntoView({block:"center"}); true');
    await delay(350);
    await c.screenshot(resolve(out,"live-"+width+".png"));
    assert.equal(await c.evaluate('document.documentElement.scrollWidth <= window.innerWidth'),true);
    await c.evaluate('kw.liveLanguage("meeting:deepgram","sv",true); true');
    await wait('Boolean(document.querySelector(".live-language summary"))');
    await click(".live-language summary");
    assert.equal(await c.evaluate('document.querySelector(".live-language details").innerText.includes("delete the audio")'),true);
    assert.equal(await c.evaluate(`Boolean(document.querySelector("${select}"))`),false);
    results.push(width+"px active language, pending acknowledgement, effective time, unswitchable provider and deletion notice");
  }
  await c.send("Emulation.setDeviceMetricsOverride", { width:440, height:560, deviceScaleFactor:1, mobile:false });
  await c.send("Page.navigate",{url:"about:blank"});
  await c.send("Page.navigate",{url:options.url+"#meeting"});
  await wait("typeof window.kw?.meetingState === 'function'");
  await c.evaluate(removeFixtureBanner());
  await c.evaluate(snippets.installInvokeStub());
  await c.evaluate(snippets.stubInvoke({merge:{meeting_status:{notificationExcluded:{state:"active",evidence:"stub"}}}}));
  await recording();
  await wait('Boolean(document.querySelector(".notify-panel .ProseMirror[contenteditable=true]"))');
  await c.evaluate('document.querySelector(".ProseMirror").focus(); true');
  await c.send("Input.insertText", {text:"Keep these notes"});
  await change();
  assert.equal(await c.evaluate('document.querySelector(".ProseMirror").textContent'),"Keep these notes");
  await c.screenshot(resolve(out,"panel.png"));
  await set("");
  await wait('document.querySelector(".live-language [role=status]")?.textContent.includes("Switching")');
  await click(".notify-record");
  await wait(`${snippets.stubCalls("meeting_stop")}.length === 1`);
  const [stop] = await c.evaluate(snippets.stubCalls("meeting_stop"));
  assert.ok(stop.lastEdit[1].includes("Keep these notes"));
  await wait('(async()=> (await window.__TAURI_INTERNALS__.invoke("meeting_status")).state === "idle")()');
  // Normal fixture commands return a status without publishing native window events.
  await c.evaluate('kw.meetingState("idle"); true');
  await wait('!document.querySelector(".notify-panel")');
  await c.evaluate("kw.releaseLanguage(); true");
  await wait('(async()=> (await window.__TAURI_INTERNALS__.invoke("meeting_status")).liveLanguage === null)()');
  assert.equal(await c.evaluate('Boolean(document.querySelector(".live-language"))'),false);
  results.push("Recording panel retains typed notes and Stop works during a pending switch");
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
