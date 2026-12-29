/** KNEG-658, KNEG-700. Activity opens from Home or an import without replaying work. */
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
  await c.send("Emulation.setDeviceMetricsOverride", { width: 720, height: 640, deviceScaleFactor: 1, mobile: false });
  await reload(c);
  await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
  await c.evaluate(removeFixtureBanner());
  const fromHome = async () => {
    await go("Home");
    await wait('Boolean(document.querySelector(".home-activity"))');
    await click(".home-activity");
    await wait('Boolean(document.querySelector(".activity-overview"))');
  };
  const fit = () => c.evaluate(`(() => {
    const field = document.querySelector(".titlebar-search input").getBoundingClientRect();
    const nav = document.querySelector(".nav-pills").getBoundingClientRect();
    const close = document.querySelector("button.window-close").getBoundingClientRect();
    const body = document.querySelector(".split-main");
    return field.width >= 130 && field.left >= nav.right && close.right <= innerWidth && body.scrollWidth <= body.clientWidth;
  })()`);
  assert.equal(await fit(), true, "720px header and activity");
  await c.evaluate(`(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.trace = [];
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      trace.push({command, args});
      if (command === "activity_snapshot" && window.refuse) throw Error("synthetic read fault");
      if (command === "pick_import_file") return { id: "retry-pick", path: "C:\\\\fixture.wav" };
      const result = await invoke(command, args);
      if (command !== "activity_snapshot" || window.empty) return result;
      const item = {noteId:null, title:null, destination:null, completed:null, total:null, updatedAt:"2026-09-01 10:15:00"};
      result.records = [
        {...item, kind:"import", operation:"retry-1", stage:"interrupted"},
        {...item, kind:"summary", operation:"101.4", stage:"failed", title:"Weekly sync", noteId:101, completed:2, total:5},
        {...item, kind:"download", operation:"download-2", stage:"downloading", title:"example-speech-model", destination:"speech", completed:2097152, total:4194304},
        {...item, kind:"meeting", operation:"102", stage:"succeeded", title:"Customer call", noteId:102},
      ];
      return result;
    };
    kw.interrupted("20260901-101500-3f2a9c1e.wav", true, "Recovery test");
  })()`);
  await go("Home");
  await wait('document.querySelector(".home-activity strong")?.textContent==="1 interrupted recording to recover"');
  const summary = await c.evaluate('document.querySelector(".home-activity").innerText');
  assert.match(summary, /2 other items need attention · 1 in progress/);
  assert.doesNotMatch(summary, /Recovery test|Weekly sync|example-speech-model|Customer call/);
  assert.equal(await fit(), true);
  await c.screenshot(resolve(out,"home-recovery.png"));
  await click(".home-activity");
  await wait('Boolean(document.querySelector(\'[aria-label="Recover Recovery test"]\'))');
  assert.match(await c.evaluate('document.querySelector(".activity-overview [role=status]").innerText'),/1 in progress · 3 need attention · 1 recently finished/);
  const items = await c.evaluate('document.querySelector(".activity-view").innerText');
  assert.match(items, /2 of 5 sections/);
  assert.match(items, /2.0 MiB of 4.0 MiB for this file/);
  assert.match(items, /Audio stays on this computer/);
  assert.equal(await fit(), true);
  await c.screenshot(resolve(out,"small.png"));
  results.push("Keyboard controls, summary sections, real byte counts, an interrupted meeting, and working search at 720px");
  await click('[aria-label^="Open setup"]');
  await wait('Boolean(document.querySelector(".content-transcription"))');
  await click('[aria-label="Go back"]');
  await wait('Boolean(document.querySelector(".activity-overview"))');
  await c.evaluate('document.querySelector(\'[aria-label^="Retry import"]\').focus()');
  await key("Enter",13);
  await wait('Boolean(document.querySelector(".content-notes-upload")?.innerText.includes("Choose the file again"))');
  assert.equal(await c.evaluate('trace.some(x => ["media_import_audio","media_import_video","local_model_install","meeting_recover_recording"].includes(x.command))'),false);
  await click(".import-choose");
  await wait('Boolean(document.querySelector(".import-picked"))');
  await c.evaluate('document.querySelector(".import-run .primary").focus()');
  await key("Enter",13);
  await key("Enter",13);
  await wait('trace.some(x => x.command === "media_import_audio")');
  await wait('Boolean(document.querySelector(".import-done .import-open"))');
  assert.deepEqual(await c.evaluate('trace.filter(x => x.command === "media_import_audio").map(x => x.args.retryOf)'), ["retry-1"]);
  results.push("Retry returns to consent and file selection. Repeated Enter submits only one request linked to the failed operation");
  await c.evaluate(clickText(".content-notes-upload button", "View Activity"));
  await wait('Boolean(document.querySelector(".activity-overview"))');
  assert.equal(await c.evaluate('document.querySelector(".nav-pill[aria-current=page]").textContent'),"Home");
  await click('[aria-label="Go back"]');
  await wait('Boolean(document.querySelector(".content-notes-upload")?.innerText.includes("Choose the file again"))');
  await click('[aria-label="Go forward"]');
  await wait('Boolean(document.querySelector(\'[aria-label="Recover Recovery test"]\'))');
  assert.equal(await c.evaluate('trace.filter(x => x.command === "media_import_audio").length'),1);
  results.push("Download setup returns to Activity. View Activity from an import preserves Back and Forward without restarting it");
  await c.evaluate('document.querySelector(\'[aria-label="Recover Recovery test"]\').focus()');
  await key("Enter",13);
  await wait('Boolean(document.querySelector(".activity-view")?.innerText.includes("Open recovered note"))');
  assert.equal(await c.evaluate('trace.filter(x => x.command === "meeting_recover_recording").length'),1);
  assert.equal(await c.evaluate('Boolean(document.querySelector(\'[aria-label="Recover Recovery test"]\'))'),false);
  await click('[aria-label^="Review and retry"]');
  await wait('Boolean(document.querySelector("[data-summary-action]"))');
  assert.equal(await c.evaluate('trace.some(x => x.command === "summary_generate")'), false);
  results.push("A successful recovery drops its action and links the saved note. A failed summary opens the review surface");
  await fromHome();
  await c.evaluate("window.refuse = true");
  await click(".activity-overview button");
  await wait('Boolean(document.querySelector(".content-activity [role=alert]"))');
  await c.evaluate("window.refuse = false; window.empty = true");
  await click(".content-activity [role=alert] button");
  await wait('Boolean(document.querySelector(".activity-empty"))');
  await c.evaluate("window.empty = false");
  await c.evaluate('kw.meetingProgress({ revision: 1, progress: {operationId: 18, kind:"stop", stage:"saving-note", elapsedSeconds:12} })');
  await click(".activity-overview button");
  await wait('Boolean(document.querySelector(".activity-row .meeting-progress"))');
  await c.send("Emulation.setDeviceMetricsOverride", { width: 1120, height: 760, deviceScaleFactor: 1, mobile: false });
  await delay(350);
  assert.equal(await fit(), true);
  await c.screenshot(resolve(out,"meeting.png"));
  await click(".activity-row .activity-actions button");
  await wait('!document.querySelector(".activity-view")');
  results.push("Recoverable read failure and visible meeting finalisation leave navigation available");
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
