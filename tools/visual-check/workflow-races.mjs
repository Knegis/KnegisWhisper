/** Delay and reorder real component requests over synthetic data only. */
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { delay, waitFor } from "./interactions.mjs";
import { clickText, openNotesEntry, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2)), out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out });
const c = await connectCdp(browser.target.webSocketDebuggerUrl);
const results = [];
const go = name => c.evaluate(clickText("button.nav-pill", name));
const wait = expression => waitFor(c, expression);
const click = selector => c.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);
const count = name => c.evaluate(`window.trace.filter(command => command === ${JSON.stringify(name)}).length`);
const delayNext = name => c.evaluate(`window.waitForReply = ${JSON.stringify(name)}`);
// The development build mounts a note twice, so it asks for the rows twice. Holding only the first
// request lets the second one end the loading state before it can be looked at.
const delayEvery = name => c.evaluate(`window.holdEvery = ${JSON.stringify(name)}`);
const release = async () => {
  await c.evaluate("window.releaseReply(); window.releaseReply = null");
  await delay(120);
};

try {
  await wait('Boolean(window.kw && document.querySelector(".app-titlebar"))');
  await c.evaluate(removeFixtureBanner());
  await c.evaluate(`(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.trace = [];
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      trace.push(command);
      const held = command === window.waitForReply || command === window.holdEvery;
      if (command === window.waitForReply) window.waitForReply = null;
      if (command === window.refuse) throw Error("Synthetic refusal");
      if (command === "note_transcript_rows" && window.emptyRows) return { rows: [], speakers: [], continuation: null };
      const response = await invoke(command, args);
      if (held) await new Promise(resolve => {
        const earlier = window.releaseReply;
        window.releaseReply = () => { window.holdEvery = null; earlier?.(); resolve(); };
      });
      return response;
    };
    kw.interrupted("20260901-101500-3f2a9c1e.wav", true, "Carry over");
    window.refuse = "meeting_recoverable_recordings";
  })()`);
  await go("Meetings");
  await wait('Boolean(document.querySelector(".recent [role=alert]"))');
  await c.evaluate("window.refuse = null");
  await click(".recent [role=alert] button");
  await wait('Boolean(document.querySelector(".unfinished-head button"))');
  await click(".unfinished-head button");
  await delayNext("meeting_recover_recording");
  await c.evaluate(`const recover = document.querySelector(".unfinished-actions button"); recover.click(); recover.click();`);
  await wait('Boolean(window.releaseReply && document.querySelector(".unfinished-actions button:disabled"))');
  assert.equal(await count("meeting_recover_recording"), 1);
  await release();
  await wait('!document.querySelector(".unfinished-head")');
  results.push("Failed recovery list retries, double-click submits once, successful recovery clears list");

  await delayNext("meeting_status");
  await c.evaluate('window.dispatchEvent(new CustomEvent("meeting-plan-changed"))');
  await wait("Boolean(window.releaseReply)");
  await c.evaluate('window.kw.meetingState("recording")');
  await wait('Boolean(document.querySelector(".meeting-live"))');
  await release();
  assert.ok(await c.evaluate('Boolean(document.querySelector(".meeting-live"))'));
  results.push("A late idle snapshot cannot reverse a recording event");

  await c.evaluate('window.kw.transcript("Kept after Stop", true)');
  await wait('document.body.innerText.includes("Kept after Stop")');
  await delayNext("meeting_stop");
  await c.evaluate(`const stopButton = [...document.querySelectorAll(".live-actions button")].find(b => b.textContent.includes("Stop")); stopButton.click(); stopButton.click();`);
  await wait("Boolean(window.releaseReply)");
  await wait('document.body.innerText.includes("Record another")');
  assert.equal(await count("meeting_stop"), 1);
  await c.evaluate(clickText(".live-actions button", "Record another"));
  await wait('Boolean(document.querySelector(".control-start:enabled"))');
  await click(".control-start");
  await wait('Boolean(document.querySelector(".meeting-live"))');
  await c.evaluate('window.kw.transcript("Second meeting", true)');
  await release();
  await wait('document.body.innerText.includes("Second meeting")');
  assert.ok(await c.evaluate('!document.body.innerText.includes("Kept after Stop")'));
  results.push("One Stop, event before reply and no earlier captions on a second start");

  await c.evaluate('window.kw.meetingState("idle")');
  await go("Notes");
  await wait('Boolean(document.querySelector(".notes-entry"))');
  await wait('Boolean(document.querySelector(".note-title:enabled"))');
  const first = await c.evaluate('document.querySelector(".note-title").value');
  const target = "Roadmap review — long transcript";
  if (first === target) {
    await c.evaluate(`[...document.querySelectorAll(".notes-entry")].find(entry => !entry.textContent.includes("Roadmap review")).click()`);
    await wait('!document.querySelector(".note-title")?.value.includes("Roadmap review")');
  }
  await delayEvery("note_transcript_rows");
  await c.evaluate(openNotesEntry(target));
  await wait('Boolean(window.releaseReply && document.body.textContent.includes("Loading transcript and recording"))');
  await c.evaluate('window.refuse = "note_transcript_rows"');
  await c.evaluate(`[...document.querySelectorAll(".notes-entry")].find(entry => !entry.textContent.includes("Roadmap review")).click()`);
  await wait('Boolean(document.querySelector(".note-side-body .error"))');
  await release();
  assert.ok(await c.evaluate('document.querySelector(".note-side-body .error")?.textContent.includes("Synthetic refusal")'));
  await c.evaluate('window.refuse = null; window.emptyRows = true');
  await click(".note-side-body .error button");
  await wait('document.querySelector(".note-side-body")?.textContent.includes("This note has no transcript.")');
  results.push("Pending, failed and empty transcript states survive a delayed reply for another note");

  await click('.note-tabs [id$="-replay"]');
  await wait('Boolean(document.querySelector(".note-tabs [id$=-replay][aria-selected=true]"))');
  await delay(300);
  const hiddenCount = await count("note_summary_get");
  await delay(2200);
  assert.equal(await count("note_summary_get"), hiddenCount);
  await click('.note-tabs [id$="-notes"]');
  await wait('Boolean(document.querySelector(".note-tabs [id$=-notes][aria-selected=true]"))');
  await delay(250);
  assert.equal(await count("note_summary_get"), hiddenCount + 1);
  results.push("The hidden summary does not poll and refreshes once on return");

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
