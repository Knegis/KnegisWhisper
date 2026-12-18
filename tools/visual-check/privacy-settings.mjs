/** Keyboard, privacy modes and shared input preferences over fictional data. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor } from "./interactions.mjs";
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
const tile = id => click('button.sheet-tile[data-view="' + id + '"]');
const sheet = async () => {
  await go("Settings");
  await wait('Boolean(document.querySelector(".settings-sheet[open]"))');
};
const mode = name => wait('Boolean(document.querySelector(\'.task-grid .processing-route[data-mode="' + name + '"]\'))');
const invoke = (command, args = {}) => c.evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)}, ${JSON.stringify(args)})`);
const choose = value => c.evaluate(`(() => {
  const selector = document.querySelector(".view select");
  selector.value = ${JSON.stringify(value)};
  selector.dispatchEvent(new Event("change", { bubbles: true }));
})()`);
try {
  await c.send("Emulation.setDeviceMetricsOverride", { width: 1120, height: 690, deviceScaleFactor: 1, mobile: false });
  await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
  await c.evaluate(removeFixtureBanner());
  await go("Dictation");
  await mode("Cloud");
  assert.match(await c.evaluate('document.querySelector(".task-grid .processing-route").innerText'), /OpenAI/);
  await invoke("dictation_use_local", { useLocal: true });
  await go("Meetings");
  await mode("Cloud");
  await go("Dictation");
  await mode("Hybrid");
  await delay(350);
  await c.screenshot(resolve(out,"hybrid.png"));
  results.push("Cloud and hybrid reflect the actual audio and cleanup choices.");
  await sheet();
  await delay(500);
  await c.screenshot(resolve(out,"sheet.png"));
  await click(".sheet-advanced");
  assert.equal(await c.evaluate("document.activeElement.dataset.view"), "transcription");
  await wait('document.querySelector(".sheet-tile[tabindex=\\\"0\\\"]")?.dataset.view === "transcription"');
  await c.evaluate('document.querySelector(".sheet-close").focus()');
  await key("Tab",9);
  assert.equal(await c.evaluate("document.activeElement.dataset.view"), "transcription");
  await key("Home",36);
  assert.equal(await c.evaluate('document.activeElement.dataset.view'), "microphone");
  for (const id of ["languages","intelligence","privacy"]) {
    await key("ArrowRight",39);
    assert.equal(await c.evaluate('document.activeElement.dataset.view'),id);
  }
  await key("Enter",13);
  await wait('Boolean(document.querySelector("[data-surface=\'settings.privacy\'] [role=switch]:enabled"))');
  await click('[data-surface="settings.privacy"] [role=switch]');
  await wait('Boolean(document.querySelector("[data-surface=\'settings.privacy\'] [role=switch]:checked:enabled"))');
  const status = await invoke("processing_status");
  assert.equal(status.localOnly,true);
  assert.equal(status.cleanup.state,"off");
  assert.equal(status.speech.onDevice,true);
  await delay(400);
  await c.screenshot(resolve(out,"privacy.png"));
  const homeSwitch = '[data-surface="settings.privacy.home"] [role=switch]';
  await click(homeSwitch);
  await wait('Boolean(document.querySelector(\'[data-surface="settings.privacy.home"] [role=switch]:checked:enabled\'))');
  assert.equal(await invoke("home_titles_hidden"), true);
  await go("Home");
  await wait('document.querySelector(".home-privacy-toggle")?.textContent === "Show titles"');
  assert.equal(await c.evaluate('document.querySelector(".home-view").outerHTML.includes("Platform standup")'), false);
  await click(".home-privacy-toggle");
  await wait('document.querySelector(".home-privacy-toggle")?.textContent === "Hide titles"');
  assert.equal(await invoke("home_titles_hidden"),false);
  await go("Dictation");
  await mode("Fully local");
  results.push("Keyboard selection and Local only persist after navigation.");
  await sheet();
  await tile("microphone");
  await wait('Boolean(document.querySelector(".view select:enabled"))');
  const mic = "Headset (Jabra Evolve2 65)";
  await choose(mic);
  await wait('document.querySelector(".view select:enabled")?.value === ' + JSON.stringify(mic));
  assert.equal(await invoke("dictation_device"),mic);
  await click(".view button.primary");
  await wait('document.querySelector(".view p[role=status]")?.innerText.includes("Jabra")');
  await c.screenshot(resolve(out,"microphone.png"));
  await sheet();
  await tile("languages");
  await wait('document.querySelector("h1")?.textContent === "Languages" && Boolean(document.querySelector(".view select:enabled option[value=sv]"))');
  await choose("sv");
  await wait('document.querySelector(".view select:enabled")?.value === "sv"');
  assert.equal(await invoke("meeting_language"),"sv");
  await c.screenshot(resolve(out,"languages.png"));
  results.push("Microphone check and meeting language use the shared preferences.");
  await sheet();
  await tile("privacy");
  await wait('Boolean(document.querySelector("[data-surface=\'settings.privacy\'] [role=switch]:checked:enabled"))');
  await click('[data-surface="settings.privacy"] [role=switch]');
  await wait('Boolean(document.querySelector("[data-surface=\'settings.privacy\'] [role=switch]:not(:checked):enabled"))');
  assert.equal((await invoke("processing_status")).cleanup.state,"off");
  await go("Dictation");
  await mode("Fully local");
  results.push("Turning off Local only does not restore a previous cloud destination.");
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
