#!/usr/bin/env node
/**
 * Measures, against dev fixtures, the form that gives transcript lines to another speaker
 * (KNEG-578): two people under one label split, two labels for one person merged, lines put back,
 * and where keyboard focus is after each.
 *
 * Fixture note 106 is the long transcript (`fixtureTranscript.ts`): "Maja", "Jonas" and a third
 * speaker nobody named, with lines nobody is known to have said and one line with no time. Its
 * lines are all drawn, so a line's place in the document is its index. What a move writes, and when
 * it is refused, is pinned by `cargo test`; the fixture copies only the outcome.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { delay, press, pressText, reload, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

const WIDE = { width: 1440, height: 900 };
const SMALL = { width: 720, height: 520 };
const TITLE = "Roadmap review — long transcript";
const FORM = "form.transcript-change";
const CHANGE = "button.transcript-change-speaker";
const SHIFT = 8;

async function openNote(cdp, size = WIDE, scheme = "light") {
  await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
  await cdp.send("Emulation.setDeviceMetricsOverride", { ...size, deviceScaleFactor: 1, mobile: false });
  await reload(cdp);
  await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))", "the fixture shell");
  await cdp.evaluate(snippets.removeFixtureBanner());
  await cdp.evaluate(snippets.markColorScheme(scheme));
  await cdp.evaluate(snippets.clickText("button.nav-pill", "Notes"));
  await waitFor(cdp, "Boolean(document.querySelector('.list-panel .notes-entry'))", "the Notes library");
  await cdp.evaluate(snippets.openNotesEntry(TITLE));
  if (size === SMALL) {
    await waitFor(cdp, "[...document.querySelectorAll('.note-detail [role=\"tab\"]')].some((tab) => tab.textContent.trim() === 'Transcript')", "the note's tabs");
    await cdp.evaluate(snippets.clickText('.note-detail [role="tab"]', "Transcript"));
  }
  await waitFor(cdp, "document.querySelectorAll('.transcript-line').length > 40 && document.querySelector('.transcript-line').offsetParent !== null", "the transcript's lines");
  await delay(200);
}

/** A real pointer press on line `index`, in its last words, so no word is pressed in a line drawn word by word. */
async function pressLine(cdp, index, modifiers = 0) {
  const point = await cdp.evaluate(`(() => {
    const line = document.querySelectorAll('.transcript-line')[${index}];
    line.scrollIntoView({ block: 'center' });
    const r = line.getBoundingClientRect();
    return { x: r.right - 3, y: r.bottom - 4 };
  })()`);
  await press(cdp, point, { modifiers });
}

async function key(cdp, name, code, windowsVirtualKeyCode, modifiers = 0) {
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: name, code, windowsVirtualKeyCode, modifiers, text: name === "Enter" ? "\r" : undefined });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: name, code, windowsVirtualKeyCode, modifiers });
  await delay(200);
}
const focusLine = (cdp, index) => cdp.evaluate(`document.querySelectorAll('.transcript-line')[${index}].focus()`);
const formOpen = (cdp) => waitFor(cdp, `Boolean(document.querySelector('${FORM} input:focus'))`, "the form, with focus in its field");
const formGone = (cdp) => waitFor(cdp, `!document.querySelector('${FORM}')`, "the form to close");

/** Who each line is under, by index, and what the page says about the last move. */
const state = (cdp) => cdp.evaluate(`(() => {
  const lines = [...document.querySelectorAll('.transcript-line')];
  const active = document.activeElement;
  return {
    speakers: lines.map((line) => line.closest('.transcript-turn').querySelector('.transcript-speaker')?.textContent.trim() ?? null),
    selected: lines.flatMap((line, index) => line.getAttribute('aria-selected') === 'true' ? [index] : []),
    said: document.querySelector('.transcript-moved').textContent,
    focusedLine: lines.indexOf(active),
    onPage: !active || active === document.body,
  };
})()`);

const formState = (cdp) => cdp.evaluate(`(() => {
  const form = document.querySelector('${FORM}');
  if (!form) return null;
  const group = (name) => [...form.querySelectorAll('[role="group"][aria-label="' + name + '"] button')];
  const read = (buttons) => buttons.map((button) => button.textContent.trim());
  const submit = form.querySelector('button[type="submit"]');
  return {
    name: form.getAttribute('aria-label'),
    value: form.querySelector('input').value,
    inNote: read(group('Speakers in this note')),
    scope: read(group('Lines to move')),
    scopePressed: read(group('Lines to move').filter((button) => button.getAttribute('aria-pressed') === 'true')),
    actions: read([...form.querySelectorAll('.transcript-rename-actions button')]),
    submitDisabled: submit.disabled,
    error: form.querySelector('.error')?.textContent ?? null,
  };
})()`);

const at = (speakers, indexes) => indexes.map((index) => speakers[index]);

const CHECKS = [
  {
    id: "1",
    claim: "Lines said by someone else under the same label are selected and given to a new person.",
    expectation: "With Jonas's lines 3 to 5 selected, Change speaker is in the header; the form has focus in its field, offers Maja and Speaker 3, \"These 3 lines\" chosen, and no move yet. Typing Bodil Ek and Enter: those three lines are hers, Jonas keeps line 8, the lines stay selected, the page says so, and focus is on a line.",
    async measure(cdp, shot) {
      await openNote(cdp);
      const buttonBefore = await cdp.evaluate(`Boolean(document.querySelector('${CHANGE}'))`);
      await pressLine(cdp, 3);
      await pressLine(cdp, 5, SHIFT);
      await pressText(cdp, CHANGE, "Change speaker");
      await formOpen(cdp);
      const form = await formState(cdp);
      await shot("01-form-wide-light.png");
      await cdp.send("Input.insertText", { text: "Bodil Ek" });
      await delay(100);
      const ready = await formState(cdp);
      await key(cdp, "Enter", "Enter", 13);
      await formGone(cdp);
      await delay(150);
      const after = await state(cdp);
      await shot("01-moved-wide-light.png");
      return {
        measured: { buttonBefore, form, ready: ready.actions, after: { ...after, speakers: at(after.speakers, [2, 3, 4, 5, 6, 8]) } },
        matches: !buttonBefore && form.name === "Change speaker for 3 lines" && form.inNote.join() === "Maja,Speaker 3"
          && form.scope.join() === "These 3 lines,Every line by Jonas" && form.scopePressed.join() === "These 3 lines"
          && form.actions.join() === "Cancel,Move 3 lines" && form.submitDisabled && !ready.submitDisabled
          && at(after.speakers, [2, 3, 4, 5, 6, 8]).join() === "Maja,Bodil Ek,Bodil Ek,Bodil Ek,Maja,Jonas"
          && after.selected.join() === "3,4,5" && after.said === "Moved 3 lines to Bodil Ek." && [3, 4, 5].includes(after.focusedLine),
      };
    },
  },
  {
    id: "2",
    claim: "One person under two labels is merged, from the keyboard alone.",
    expectation: "Shift+F2 on line 7 selects it and opens the form; with Jonas and \"Every line by Speaker 3\" chosen, the button counts all of Speaker 3's lines; after it no line is Speaker 3's and focus is on line 7.",
    async measure(cdp) {
      await openNote(cdp);
      const before = await state(cdp);
      const count = before.speakers.filter((name) => name === "Speaker 3").length;
      await focusLine(cdp, 7);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      const opened = await state(cdp);
      await pressText(cdp, `${FORM} button`, "Jonas");
      await pressText(cdp, `${FORM} button`, "Every line by Speaker 3");
      const form = await formState(cdp);
      await pressText(cdp, `${FORM} button`, `Move ${count} lines`);
      await formGone(cdp);
      await delay(150);
      const after = await state(cdp);
      return {
        measured: { count, selected: opened.selected, form, left: after.speakers.filter((name) => name === "Speaker 3").length, said: after.said, focusedLine: after.focusedLine, onPage: after.onPage },
        matches: count > 1 && opened.selected.join() === "7" && form.value === "Jonas" && form.actions.includes(`Move ${count} lines`)
          && !after.speakers.includes("Speaker 3") && after.speakers[7] === "Jonas" && after.said === `Moved ${count} lines to Jonas.` && after.focusedLine === 7,
      };
    },
  },
  {
    id: "3",
    claim: "A moved line can be put back, and only a moved one is offered that.",
    expectation: "Line 4's form first offers Cancel and Move alone; after it was moved to Maja its form also offers Use the detected speaker, which makes it Jonas's again.",
    async measure(cdp) {
      await openNote(cdp);
      await focusLine(cdp, 4);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      const first = await formState(cdp);
      await pressText(cdp, `${FORM} button`, "Maja");
      await pressText(cdp, `${FORM} button`, "Move 1 line");
      await formGone(cdp);
      const moved = await state(cdp);
      await focusLine(cdp, 4);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      const second = await formState(cdp);
      await pressText(cdp, `${FORM} button`, "Use the detected speaker");
      await formGone(cdp);
      await delay(150);
      const back = await state(cdp);
      return {
        measured: { first: first.actions, moved: at(moved.speakers, [3, 4, 5]), second: second.actions, back: at(back.speakers, [3, 4, 5]), said: back.said, focusedLine: back.focusedLine },
        matches: first.actions.join() === "Cancel,Move 1 line" && at(moved.speakers, [3, 4, 5]).join() === "Jonas,Maja,Jonas"
          && second.actions.join() === "Use the detected speaker,Cancel,Move 1 line" && at(back.speakers, [3, 4, 5]).join() === "Jonas,Jonas,Jonas"
          && back.said === "Put 1 line back to the detected speaker." && back.focusedLine === 4,
      };
    },
  },
  {
    id: "4",
    claim: "The turn a line was alone in goes away with the move, and focus does not.",
    expectation: "Line 6, Maja's one line between Jonas and Speaker 3, given to Jonas: it joins his turn above, and focus is on it, not on the page.",
    async measure(cdp) {
      await openNote(cdp);
      const turns = () => cdp.evaluate("document.querySelectorAll('.transcript-turn').length");
      const before = await turns();
      await focusLine(cdp, 6);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      await pressText(cdp, `${FORM} button`, "Jonas");
      await pressText(cdp, `${FORM} button`, "Move 1 line");
      await formGone(cdp);
      await delay(150);
      const after = await state(cdp);
      const left = await turns();
      return { measured: { before, left, speaker: after.speakers[6], focusedLine: after.focusedLine, onPage: after.onPage },
        matches: left === before - 1 && after.speakers[6] === "Jonas" && after.focusedLine === 6 };
    },
  },
  {
    id: "5",
    claim: "Nothing changes when the form is cancelled, or when the selection is cleared under it.",
    expectation: "Escape in the field: no form, the same speakers, focus on the line it was opened from. Clear on the player card while it is open: no form, no Change speaker button, focus not on the page.",
    async measure(cdp) {
      await openNote(cdp);
      const before = await state(cdp);
      await focusLine(cdp, 8);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      await cdp.send("Input.insertText", { text: "Nobody" });
      await key(cdp, "Escape", "Escape", 27);
      const escaped = await state(cdp);
      const closed = await cdp.evaluate(`!document.querySelector('${FORM}')`);
      await focusLine(cdp, 8);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      await pressText(cdp, "button.player-header-clear", null);
      await formGone(cdp);
      await delay(150);
      const cleared = await state(cdp);
      const button = await cdp.evaluate(`Boolean(document.querySelector('${CHANGE}'))`);
      return {
        measured: { closed, focusedLine: escaped.focusedLine, button, selected: cleared.selected, onPage: cleared.onPage },
        matches: closed && escaped.speakers.join() === before.speakers.join() && escaped.focusedLine === 8
          && cleared.speakers.join() === before.speakers.join() && !button && cleared.selected.length === 0 && !cleared.onPage,
      };
    },
  },
  {
    id: "6",
    claim: "A line nobody is known to have said, and a line with no time, can be given to someone; F2 alone still renames.",
    expectation: "Shift+F2 on the first line with no speaker, then Maja: it is hers, with no \"every line\" offered. Shift+F2 on the line with no time, then Jonas: it is his, and it was never selected. F2 on line 3 opens the rename form. With Find open the button is away and Shift+F2 still opens the form.",
    async measure(cdp) {
      await openNote(cdp);
      const unknown = (await state(cdp)).speakers.indexOf(null);
      await focusLine(cdp, unknown);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      const form = await formState(cdp);
      await pressText(cdp, `${FORM} button`, "Maja");
      await pressText(cdp, `${FORM} button`, "Move 1 line");
      await formGone(cdp);
      const untimed = await cdp.evaluate("[...document.querySelectorAll('.transcript-line')].findIndex((line) => line.classList.contains('transcript-row-muted'))");
      const before = await state(cdp);
      await focusLine(cdp, untimed);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      const open = await state(cdp);
      await pressText(cdp, `${FORM} button`, "Jonas");
      await pressText(cdp, `${FORM} button`, "Move 1 line");
      await formGone(cdp);
      const after = await state(cdp);
      await focusLine(cdp, 3);
      await key(cdp, "F2", "F2", 113);
      const rename = await cdp.evaluate(`Boolean(document.querySelector('form.transcript-rename[aria-label="Name for Jonas"]'))`);
      await key(cdp, "Escape", "Escape", 27);
      await pressText(cdp, "button.transcript-find", null);
      await waitFor(cdp, "Boolean(document.querySelector('.transcript-findbar'))", "Find");
      await pressLine(cdp, 8);
      const find = { button: await cdp.evaluate(`Boolean(document.querySelector('${CHANGE}'))`) };
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      find.form = (await formState(cdp)).name;
      return {
        measured: { unknown, scope: form.scope, given: before.speakers[unknown], untimed, untimedBefore: before.speakers[untimed], untimedAfter: after.speakers[untimed], selectedWhileOpen: open.selected, rename, find },
        matches: unknown > 0 && form.scope.length === 0 && before.speakers[unknown] === "Maja" && untimed > 0
          && before.speakers[untimed] === "Maja" && after.speakers[untimed] === "Jonas" && !open.selected.includes(untimed) && rename
          && !find.button && find.form === "Change speaker for 1 line",
      };
    },
  },
  {
    id: "7",
    claim: "The button and the form are drawn in the transcript's own pieces, and nothing leaves them, in either scheme or at the smallest window.",
    expectation: "At 1440x900 light and dark and at 720x520: the button is 36px high, beside Find without overlapping it or the label; no part of the form is outside it; no sideways scroll. The button's and the status line's text are at least 4.5:1 on what is behind them.",
    async measure(cdp, shot) {
      const measured = {};
      for (const [name, size, scheme] of [["light-wide", WIDE, "light"], ["dark-wide", WIDE, "dark"], ["light-small", SMALL, "light"]]) {
        await openNote(cdp, size, scheme);
        await pressLine(cdp, 3);
        await pressText(cdp, CHANGE, "Change speaker");
        await formOpen(cdp);
        await delay(300);
        await shot(`07-form-${name}.png`);
        const form = await cdp.evaluate(`(() => {
          const form = document.querySelector('${FORM}');
          const box = form.getBoundingClientRect();
          const button = document.querySelector('${CHANGE}').getBoundingClientRect();
          const find = document.querySelector('button.transcript-find').getBoundingClientRect();
          const label = document.createRange();
          label.selectNodeContents(document.querySelector('.transcript-label'));
          return {
            buttonHeight: button.height,
            gapToFind: Math.round(find.left - button.right),
            gapToLabel: Math.round(button.left - label.getBoundingClientRect().right),
            outside: [...form.querySelectorAll('label, input, button')].filter((part) => { const r = part.getBoundingClientRect(); return r.left < box.left - 0.5 || r.right > box.right + 0.5 || r.right > innerWidth; }).map((part) => part.textContent.trim() || part.tagName),
            overflow: form.scrollWidth - form.clientWidth,
            pageOverflow: document.documentElement.scrollWidth - innerWidth,
          };
        })()`);
        await pressText(cdp, `${FORM} button`, "Maja");
        await pressText(cdp, `${FORM} button`, "Move 1 line");
        await formGone(cdp);
        await cdp.evaluate("document.querySelector('.transcript-moved').scrollIntoView({ block: 'center' })");
        await delay(200);
        await shot(`07-said-${name}.png`);
        const contrast = await cdp.evaluate(CONTRAST);
        measured[name] = { ...form, contrast };
      }
      const good = (d) => d.buttonHeight === 36 && d.gapToFind >= 0 && d.gapToLabel >= 0 && d.outside.length === 0 && d.overflow <= 0 && d.pageOverflow <= 0
        && d.contrast.button >= 4.5 && d.contrast.said >= 4.5;
      return { measured, matches: Object.values(measured).every(good) };
    },
  },
  {
    id: "8",
    claim: "Changing the selection resets the choice to move every line.",
    expectation: "After choosing every line by Jonas, selecting a single line by Maja limits the move to that line. Her other lines stay with her.",
    async measure(cdp) {
      await openNote(cdp);
      await focusLine(cdp, 3);
      await key(cdp, "F2", "F2", 113, SHIFT);
      await formOpen(cdp);
      await pressText(cdp, FORM + " button", "Speaker 3");
      await pressText(cdp, FORM + " button", "Every line by Jonas");
      const initial = await formState(cdp);
      await pressLine(cdp, 6);
      const next = await formState(cdp);
      if (next?.scopePressed.join() !== "This line") return { measured: { initial, next }, matches: false };
      await pressText(cdp, FORM + " button", "Move 1 line");
      await formGone(cdp);
      const after = await state(cdp);
      const speakers = at(after.speakers, [2, 3, 6]);
      return {
        measured: { initial, next, speakers },
        matches: initial.scopePressed.join() === "Every line by Jonas" && speakers.join() === "Maja,Jonas,Speaker 3",
      };
    },
  },
];

/** WCAG contrast of the button's and the status line's text over the stacked backgrounds behind them. */
const CONTRAST = `(() => {
  const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  const over = (colours) => {
    canvas.clearRect(0, 0, 1, 1);
    for (const colour of colours) { canvas.fillStyle = colour; canvas.fillRect(0, 0, 1, 1); }
    return [...canvas.getImageData(0, 0, 1, 1).data].slice(0, 3);
  };
  const light = ([r, g, b]) => [r, g, b].map((c) => c / 255).map((c) => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4).reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
  const ratio = (element) => {
    const behind = [];
    for (let at = element; at; at = at.parentElement) behind.unshift(getComputedStyle(at).backgroundColor);
    const ground = ['white', ...behind];
    const [a, b] = [light(over(ground)), light(over([...ground, getComputedStyle(element).color]))].sort((x, y) => y - x);
    return Math.round((a + 0.05) / (b + 0.05) * 100) / 100;
  };
  return { button: ratio(document.querySelector('${CHANGE}')), said: ratio(document.querySelector('.transcript-moved')) };
})()`;

export async function runChangeSpeaker(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: true, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    for (const { measure, ...check } of CHECKS) {
      const screenshots = [];
      const shot = async (name) => { await cdp.screenshot(resolve(out, name)); screenshots.push(name); };
      const described = { ...check, note: "Fresh fixture load of note 106, fixture banner removed." };
      try {
        addCheck(report, { ...described, ...(await measure(cdp, shot)), screenshots });
      } catch (error) {
        addCheck(report, { ...described, measured: { failedAt: error.message }, matches: false, screenshots });
      }
    }
  } catch (error) {
    addCheck(report, { id: "setup", claim: "The fixture browser starts.", expectation: "Headless Edge exposes the fixture page.", measured: { failedAt: error.message }, matches: false });
  } finally {
    try { await cdp?.close(); }
    finally {
      await killBrowser(browser?.child);
      const markdown = renderMarkdown(report);
      await writeFile(resolve(out, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
      await writeFile(resolve(out, "report.md"), markdown);
      process.stdout.write(markdown);
    }
  }
  return report;
}

if (isEntryPoint(import.meta.url)) {
  try {
    const options = parseShellArgs(process.argv.slice(2));
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "change-speaker.mjs")}\n`);
    else {
      const failed = failedChecks(await runChangeSpeaker(options));
      if (failed.length) {
        console.error(`change-speaker: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`change-speaker failed: ${error.message}`);
    process.exitCode = 1;
  }
}
