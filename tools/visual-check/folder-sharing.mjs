#!/usr/bin/env node
/** Measures the actual sharing UI against invented browser data, not native IPC. */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { clickText, clickSelector, removeFixtureBanner } from "./snippets.mjs";

const options = parseShellArgs(process.argv.slice(2));
const targetUrl = new URL(options.url);
targetUrl.searchParams.set("sharingSlow", "1");
const url = targetUrl.href;
const out = resolve(options.out);
await mkdir(out, { recursive: true });
const browser = await launchEdge({ ...options, out, url });
const cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
const checks = [];
async function wait(expression) {
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) { if (await cdp.evaluate(expression)) return; await new Promise(resolveWait => setTimeout(resolveWait, 100)); }
  throw new Error(`Timed out: ${expression}`);
}
async function check(name, expression) {
  const passed = await cdp.evaluate(expression);
  checks.push({ name, passed });
  if (!passed) throw new Error(`${name}; focus: ${await cdp.evaluate("document.activeElement?.outerHTML.slice(0, 300)")}`);
}
try {
  await wait("Boolean(document.querySelector('.app-titlebar'))");
  await cdp.evaluate(removeFixtureBanner());
  await cdp.evaluate(clickText("button.nav-pill", "Notes"));
  await wait("Boolean(document.querySelector('.notes-folder-more'))");
  await cdp.evaluate(clickSelector(".notes-folder-more"));
  await wait("Boolean(document.querySelector('.notes-context-menu'))");
  await cdp.evaluate(clickText(".notes-context-menu button", "Share folder…"));
  await wait("Boolean(document.querySelector('dialog[open] .folder-sharing-notes input'))");
  const checked = names => `JSON.stringify([...document.querySelectorAll('dialog[open] fieldset label')].filter(el=>el.querySelector('input').checked).map(el=>el.textContent)) === ${JSON.stringify(JSON.stringify(names))}`;
  const preset = name => cdp.evaluate(clickText("dialog[open] .folder-sharing-presets button", name));
  const summaryOnly = checked(["Summaries"]);
  const speakerNotice = "document.querySelector('.folder-sharing-count').innerText.includes('restore earlier speaker labels')";
  await check("Default includes only summaries", summaryOnly);
  await check("Summary-only sharing omits the speaker notice", "!" + speakerNotice);
  await check("Recipients get a snapshot and see the content count", "document.querySelector('.folder-sharing').innerText.includes('snapshot') && document.querySelector('.folder-sharing-count').innerText.includes('1 of')");
  const firstFolder = await cdp.evaluate("document.querySelector('.folder-sharing h3').textContent");
  await preset("Standard");
  await check("Standard excludes personal text and audio", checked(["Summaries","Transcripts"]));
  await check("Sharing transcripts explains that earlier speaker labels can be restored", speakerNotice);
  await preset("Everything");
  await check("Everything explicitly adds private text and audio", checked(["Summaries","Transcripts","Personal notes","Recordings"]));
  await check("Private content is disclosed", "document.querySelector('.sharing-private').textContent.includes('personal notes and recordings')");
  await preset("Standard");
  await cdp.evaluate(clickText("dialog[open] button", "Select none"));
  await check("The notice clears without a selected transcript", "!" + speakerNotice);
  await check("An empty selection cannot export", "[...document.querySelectorAll('dialog[open] button')].find(button => button.textContent === 'Save sharing file…').disabled");
  await cdp.evaluate(clickText("dialog[open] button", "Select all"));
  await cdp.evaluate("[...document.querySelectorAll('dialog[open] fieldset label')].find(label => label.textContent==='Transcripts').querySelector('input').click()");
  await check("Excluding transcripts explains summary links", "document.querySelector('dialog[open]').textContent.includes('Summary source links will be removed')");
  await cdp.screenshot(resolve(out, "share-wide.png"));
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 720, height: 520, deviceScaleFactor: 1, mobile: false });
  await check("Sharing dialog fits minimum window", "(() => {const dialog=document.querySelector('dialog[open]');const rect=dialog.getBoundingClientRect();return rect.left>=0&&rect.right<=innerWidth&&rect.top>=0&&rect.bottom<=innerHeight&&dialog.scrollWidth<=dialog.clientWidth})()");
  await cdp.screenshot(resolve(out, "share-narrow.png"));
  await preset("Everything");
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await wait("!document.querySelector('dialog[open]')");
  await wait("document.activeElement?.getAttribute('aria-controls')==='list-panel'");
  await check("Closing returns focus when the opener is hidden", "document.activeElement?.getAttribute('aria-controls')==='list-panel'");
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1000, height: 720, deviceScaleFactor: 1, mobile: false });
  await cdp.evaluate("new Promise(resolveFrame => requestAnimationFrame(() => requestAnimationFrame(resolveFrame)))");
  await cdp.evaluate(clickSelector('button[aria-controls="list-panel"]'));
  await wait("!document.querySelector('#list-panel').hidden");
  // The press hands focus to the panel's own toggle on the next frame; a menu opened before that loses it.
  await wait("document.activeElement?.matches('button.list-toggle')");
  await cdp.evaluate("document.querySelectorAll('.notes-folder-more')[1].click()");
  await wait("Boolean(document.querySelector('.notes-context-menu'))");
  await cdp.evaluate(clickText(".notes-context-menu button", "Share folder…"));
  await wait("Boolean(document.querySelector('dialog[open] .folder-sharing-notes input'))");
  await check("A different folder discards previous Everything consent", summaryOnly + " && document.querySelector('.folder-sharing h3').textContent !== " + JSON.stringify(firstFolder));
  await cdp.evaluate(clickText("dialog[open] button", "Save sharing file…"));
  await wait("document.querySelector('dialog[open]')?.textContent.includes('Copying notes and recordings')");
  await check("Export sends the safe fields to the native command", "(async()=>{const {preview:{options:o}}=await window.__TAURI_INTERNALS__.invoke('folder_share_status'); return o.summaries && !o.recordings && !o.transcripts && !o.personalNotes})()");
  await cdp.evaluate(clickText("dialog[open] button", "Keep working"));
  await wait("!document.querySelector('dialog[open]')");
  await cdp.evaluate(clickText("button.nav-pill", "Dictation"));
  await wait("!document.querySelector('.notes-folder-more')");
  await cdp.evaluate(clickText("button.nav-pill", "Notes"));
  await wait("Boolean(document.querySelector('dialog[open]'))");
  await check("Returning to Notes reconnects to the running operation", "document.querySelector('dialog[open]').textContent.includes('Copying notes and recordings')");
  await wait("Boolean(document.querySelector('dialog[open] .folder-sharing-path'))");
  await check("Export success displays saved location", "document.querySelector('dialog[open]').textContent.includes('Project.knegis')");
  await cdp.evaluate(clickText("dialog[open] button", "Close"));
  await wait("!document.querySelector('dialog[open]')");
  // Pressed again if the menu is not there: closing the dialog hands focus back to what opened it,
  // and focus leaving the menu closes it.
  for (let attempt = 0; attempt < 5 && !(await cdp.evaluate("Boolean(document.querySelector('.notes-context-menu'))")); attempt++) {
    await cdp.evaluate(clickText(".list-panel button", "Import"));
    await new Promise(resolveWait => setTimeout(resolveWait, 400));
  }
  await wait("Boolean(document.querySelector('.notes-context-menu'))");
  await cdp.evaluate(clickText(".notes-context-menu button", "Shared folder…"));
  await wait("Boolean(document.querySelector('dialog[open] .folder-sharing-name input'))");
  await check("Import preview explains independent copy", "document.querySelector('dialog[open]').textContent.includes('Existing folders and notes won’t change')");
  await cdp.screenshot(resolve(out, "import-preview.png"));
  await cdp.evaluate(clickText("dialog[open] button", "Import folder"));
  await wait("document.querySelector('dialog[open]')?.textContent.includes('1 note imported.')");
  await cdp.evaluate(clickText("dialog[open] button", "Close"));
  await wait("!document.querySelector('dialog[open]')");
  await check("Imported folder and note appear in library", "[...document.querySelectorAll('.notes-folder-name')].some(element=>element.textContent==='Shared project')&&document.querySelector('.note-detail').textContent.includes('Invented shared personal notes')");
  await cdp.screenshot(resolve(out, "imported.png"));
} finally {
  await writeFile(resolve(out, "report.json"), JSON.stringify({ evidence: "Headless Edge with invented browser fixtures; not native app validation", checks }, null, 2));
  await cdp.close(); await killBrowser(browser.child);
}
console.log(`Sharing UI: ${checks.length} checks passed; ${out}`);
