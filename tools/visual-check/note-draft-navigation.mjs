/** KNEG-587: note drafts survive real top-level page switches over invented fixtures. */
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
const pill = name => c.evaluate(clickText("button.nav-pill", name));
const decision = name => c.evaluate(clickText(".settings-drafts-dialog button", name));
const page = name => waitFor(c, `document.querySelector('button.nav-pill[aria-current="page"]')?.textContent.trim() === ${JSON.stringify(name)}`);
const noDialog = () => waitFor(c, '!document.querySelector(".settings-drafts-dialog")');
const dialog = async title => {
  await waitFor(c, 'Boolean(document.querySelector(".settings-drafts-dialog[open]"))');
  assert.equal(await c.evaluate('document.querySelector(".settings-drafts-dialog h2").textContent'), "Unsaved changes");
  assert.deepEqual(await c.evaluate('[...document.querySelectorAll(".settings-drafts-dialog li")].map(item => item.textContent)'), [`Note “${title}”`]);
};
const openNote = async title => {
  await pill("Notes"); await page("Notes");
  await waitFor(c, 'Boolean(document.querySelector(".notes-entry"))');
  await c.evaluate(openNotesEntry(title));
  await waitFor(c, 'document.querySelector(".note-title")?.disabled === false');
  assert.equal(await c.evaluate('document.querySelector(".note-title").value'), title);
};
const editTitle = async title => {
  await c.evaluate('document.querySelector(".note-title").focus(); document.querySelector(".note-title").select(); document.querySelector(".note-title").addEventListener("input", () => { window.__noteEditAt = performance.now(); }, { once: true })');
  await c.send("Input.insertText", { text: title });
};
const failed = () => waitFor(c, 'document.querySelector(".save-status[role=alert]")?.textContent.includes("Couldn\'t save")');
const attempts = () => c.evaluate("window.__noteWriteAttempts");

try {
  await waitFor(c, 'Boolean(document.querySelector(".app-titlebar") && window.kw)');
  await c.evaluate(removeFixtureBanner());
  await c.evaluate(`(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__noteWriteAttempts = 0; window.__failNoteWrites = false; window.__draftDialogAppearances = 0;
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === 'notes_update') {
        window.__noteWriteAttempts++;
        if (window.__failNoteWrites) throw Error('Synthetic note write failure');
        if (window.__loseNoteReply) {
          window.__loseNoteReply = false;
          await original(command, args);
          throw { code: "unknown-commit", message: "Synthetic acknowledgement lost" };
        }
      }
      return original(command, args);
    };
    new MutationObserver(records => {
      for (const record of records) for (const node of record.addedNodes) {
        if (node instanceof Element && (node.matches('.settings-drafts-dialog') || node.querySelector('.settings-drafts-dialog'))) window.__draftDialogAppearances++;
      }
    }).observe(document.body, { childList: true, subtree: true });
  })()`);

  await openNote("Roadmap review — long transcript");
  const savedTitle = "Navigation fixture saved";
  await editTitle(savedTitle);
  await waitFor(c, 'document.querySelector(".save-status[role=status]")?.textContent === "Saved"');
  await pill("Dictation"); await page("Dictation"); await noDialog();
  await openNote(savedTitle);
  results.push("successful autosave navigates and persists");

  await waitFor(c, 'Boolean(document.querySelector(".note-prose .ProseMirror[contenteditable=true]"))');
  await c.evaluate('document.querySelector(".note-prose .ProseMirror").focus(); true');
  await c.send("Input.insertText", {text:"Persistent body marker"});
  await pill("Dictation"); await page("Dictation"); await noDialog();
  await openNote(savedTitle);
  await waitFor(c, 'document.querySelector(".note-prose .ProseMirror")?.textContent.includes("Persistent body marker")');
  results.push("navigation immediately after a body edit keeps that edit");

  const debounceTitle = "Navigation fixture debounce";
  const beforeDebounce = await attempts();
  await editTitle(debounceTitle);
  // Dispatch navigation in the next CDP call, before the 800 ms autosave timer.
  await c.evaluate(`if (performance.now() - window.__noteEditAt >= 800) throw Error('Missed the debounce window'); ${clickText("button.nav-pill", "Dictation")}`);
  await page("Dictation"); await noDialog();
  assert.equal(await attempts(), beforeDebounce + 1);
  assert.equal(await c.evaluate("window.__draftDialogAppearances"), 0, "successful controls never open the dialog");
  await openNote(debounceTitle);
  results.push("navigation flushes a debounced edit without a dialog");

  const beforeLost = await attempts();
  await c.evaluate("window.__loseNoteReply = true");
  const acknowledgedTitle = "Saved once despite losing the reply";
  await editTitle(acknowledgedTitle);
  await failed();
  await c.evaluate(clickText(".save-status button", "Retry save"));
  await waitFor(c, 'document.querySelector(".save-status[role=status]")?.textContent === "Saved"');
  assert.equal(await attempts(), beforeLost + 1, "read-back confirms a committed edit without rewriting");
  await pill("Dictation"); await page("Dictation"); await noDialog();
  await openNote(acknowledgedTitle);
  results.push("losing a committed reply does not duplicate or discard the edit");

  await c.evaluate("window.__failNoteWrites = true");
  const retryTitle = "Navigation fixture retained";
  await editTitle(retryTitle); await failed();
  const beforeStay = await attempts();
  await pill("Dictation"); await dialog(retryTitle);
  assert.equal(await attempts(), beforeStay, "navigation does not retry a failed draft");
  await decision("Stay"); await noDialog(); await page("Notes");
  assert.equal(await c.evaluate('document.querySelector(".note-title").value'), retryTitle);
  await failed();
  assert.equal(await attempts(), beforeStay, "Stay does not retry a failed draft");
  results.push("Stay retains the failed draft and error on Notes");

  await pill("Dictation"); await dialog(retryTitle); await decision("Save changes");
  await waitFor(c, 'document.querySelector(".settings-drafts-dialog[open] [role=alert]")?.textContent.includes("Synthetic note write failure")');
  await page("Notes");
  assert.equal(await attempts(), beforeStay + 1);
  assert.equal(await c.evaluate('document.querySelector(".note-title").value'), retryTitle);
  await c.evaluate("window.__failNoteWrites = false");
  await decision("Save changes"); await page("Dictation"); await noDialog();
  await openNote(retryTitle);
  results.push("Save keeps a failure open, then retries and persists after recovery");

  await c.evaluate("window.__failNoteWrites = true");
  const discardedTitle = "Navigation fixture discard  ";
  await editTitle(discardedTitle); await failed();
  const beforeDiscard = await attempts();
  await pill("Dictation"); await dialog(discardedTitle.trim());
  await delay(1200);
  assert.equal(await attempts(), beforeDiscard, "title blur must not retry a failed draft while the dialog is open");
  await decision("Discard changes");
  await page("Dictation"); await noDialog(); await delay(900);
  assert.equal(await attempts(), beforeDiscard, "settle, discard and unmount must not attempt a write");
  await c.evaluate("window.__failNoteWrites = false");
  await openNote(retryTitle);
  assert.equal(await c.evaluate('Boolean(document.querySelector(".save-status[role=alert]"))'), false);
  assert.equal(await attempts(), beforeDiscard);
  results.push("Discard navigates without a write and reopens the last saved title");

  await writeFile(resolve(out, "results.json"), JSON.stringify(results, null, 2));
  console.log(JSON.stringify(results, null, 2));
} catch (error) {
  await c.screenshot(resolve(out, "failure.png")); throw error;
} finally { await c.close(); await killBrowser(browser.child); }
