#!/usr/bin/env node
/**
 * Measures, against dev fixtures and never the application, the two contrast findings the owner
 * chose to fix on 2026-12-05 (KNEG-511): a text field's edge at rest against the ground around
 * it, which must reach 3:1, and the gradient the live words are drawn in, which must reach 4.5:1
 * along its whole length on the ground it sits on. Both themes, at 1000x720.
 * KNEG-695 gives only the two navigation searches button fills, tested against
 * their adjacent controls instead of the form-field edge.
 *
 * The ground is read, not assumed: the first ancestor with an opaque background, with any
 * translucent fills above it composited in. A field's edge is the colour of its inset ring.
 */
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { parseShellArgs, shellUsage } from "./args.mjs";
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { createReport, addCheck, failedChecks, renderMarkdown } from "./report.mjs";
import { pressText, reload, waitFor } from "./interactions.mjs";
import * as snippets from "./snippets.mjs";
import { isEntryPoint } from "../ci/entry.mjs";

/** Shared page-side helpers: colour parsing, compositing and WCAG contrast. */
const COLOUR = `
  const parse = (value) => {
    const m = value.match(/rgba?\\(([^)]+)\\)/);
    if (!m) return null;
    const parts = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
    return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
  };
  const over = (top, under) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a), a: 1 });
  const lum = (c) => [c.r, c.g, c.b].map((v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i], 0);
  const ratio = (a, b) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  const ground = (element) => {
    const layers = [];
    for (let node = element.parentElement; node; node = node.parentElement) {
      const fill = parse(getComputedStyle(node).backgroundColor);
      if (fill && fill.a > 0) { layers.push(fill); if (fill.a >= 1) break; }
    }
    let colour = { r: 255, g: 255, b: 255, a: 1 };
    if (layers.length && layers[layers.length - 1].a >= 1) colour = layers.pop();
    for (const layer of layers.reverse()) colour = over(layer, colour);
    return colour;
  };
  const hex = (c) => '#' + [c.r, c.g, c.b].map((v) => Math.round(v).toString(16).padStart(2, '0')).join('');
`;

const WRAPPERS = ".vocabulary-search, .providers-search, .panel-search, .transcript-find-field";

/**
 * Every field on screen, each required selector's own reading, and any input inside a wrapper
 * that draws a ring of its own (the wrapper's ring is the edge; a second one is a defect).
 * A ring counts only if it is inset, unblurred, unoffset and at least 1px wide.
 */
const fields = (required) => `(() => {
  ${COLOUR}
  const ringOf = (style) => {
    for (const part of style.boxShadow.split(/,(?![^(]*\\))/)) {
      if (!/inset/.test(part)) continue;
      const colour = part.match(/rgba?\\([^)]+\\)/);
      const lengths = [...part.replace(/rgba?\\([^)]+\\)/, '').matchAll(/(-?[0-9.]+)px/g)].map((m) => Number(m[1]));
      const [x = 0, y = 0, blur = 0, spread = 0] = lengths;
      if (colour && x === 0 && y === 0 && blur === 0 && spread >= 1) return parse(colour[0]);
    }
    return null;
  };
  const read = (element) => {
    const style = getComputedStyle(element);
    const edge = ringOf(style);
    const behind = ground(element);
    const button = element.matches(".panel-search") ? "button.panel-action"
      : element.matches(".app-titlebar .titlebar-search input") ? "button.nav-pill:not([aria-current]):not([aria-expanded=true]):not(:hover)" : null;
    const peer = button && document.querySelector(button);
    return { field: (element.getAttribute('aria-label') || element.getAttribute('placeholder') || element.className || element.tagName).toString().slice(0, 40),
      in: (element.parentElement?.className || element.parentElement?.tagName || '').toString().slice(0, 40), fill: style.backgroundColor,
      button, peerFill: peer ? getComputedStyle(peer).backgroundColor : null, border: style.borderWidth,
      height: Math.round(element.getBoundingClientRect().height), edge: edge ? hex(over(edge, behind)) : null, ground: hex(behind),
      contrast: edge ? Math.round(ratio(over(edge, behind), behind) * 100) / 100 : 0 };
  };
  const onScreen = (element) => {
    const box = element.getBoundingClientRect();
    const style = getComputedStyle(element);
    return box.width >= 40 && box.height >= 20 && box.bottom > 0 && box.top < innerHeight && style.visibility !== 'hidden' && style.display !== 'none';
  };
  const selectors = 'input:not([type="checkbox"], [type="radio"], [type="range"], [type="file"], [type="hidden"]), select, textarea, ${WRAPPERS}';
  const seen = [];
  for (const element of document.querySelectorAll(selectors)) {
    if (!onScreen(element)) continue;
    if (element.tagName === 'INPUT' && element.closest('${WRAPPERS}')) continue;
    if (element.matches('.meeting-name')) continue;
    // A select is drawn as a field only on a settings page, in the note menu and in the rename
    // form; anywhere else it is chromed as a button (styles.css: "A select is a button that
    // happens to remember its answer"), as the player's speed is beside Play and Skip.
    if (element.tagName === 'SELECT' && !element.closest('.content, .notes-context-menu, .transcript-rename')) continue;
    // A heading edited in place (a note's title) has no fill and is not drawn as a field.
    if ((parse(getComputedStyle(element).backgroundColor)?.a ?? 0) === 0) continue;
    seen.push(read(element));
  }
  const own = Object.fromEntries(${JSON.stringify(required)}.map((selector) => {
    const element = [...document.querySelectorAll(selector)].find(onScreen);
    return [selector, element ? read(element) : null];
  }));
  const innerRings = [...document.querySelectorAll('${WRAPPERS}')].filter(onScreen)
    .flatMap((wrapper) => [...wrapper.querySelectorAll('input')])
    .filter((input) => getComputedStyle(input).boxShadow !== 'none')
    .map((input) => ({ field: input.getAttribute('aria-label') || input.className, boxShadow: getComputedStyle(input).boxShadow }));
  return { fields: seen, own, innerRings };
})()`;

const GRADIENT = `(() => {
  ${COLOUR}
  const text = document.querySelector('.live-row-open .live-text');
  const value = getComputedStyle(document.documentElement).getPropertyValue('--dusk-text');
  const stops = [...value.matchAll(/#([0-9a-f]{6})\\s+([0-9.]+)%/gi)].map(m => ({ c: { r: parseInt(m[1].slice(0, 2), 16), g: parseInt(m[1].slice(2, 4), 16), b: parseInt(m[1].slice(4, 6), 16), a: 1 }, at: Number(m[2]) / 100 }));
  const behind = text ? ground(text) : null;
  let worst = null;
  if (behind && stops.length > 1) {
    for (let t = 0; t <= 1.0001; t += 0.005) {
      let k = 0; while (k < stops.length - 2 && t > stops[k + 1].at) k += 1;
      const a = stops[k], b = stops[k + 1]; const u = Math.min(1, Math.max(0, (t - a.at) / (b.at - a.at)));
      const c = { r: a.c.r + (b.c.r - a.c.r) * u, g: a.c.g + (b.c.g - a.c.g) * u, b: a.c.b + (b.c.b - a.c.b) * u, a: 1 };
      const r = ratio(c, behind);
      if (!worst || r < worst.contrast) worst = { contrast: Math.round(r * 100) / 100, at: Math.round(t * 1000) / 1000, colour: hex(c) };
    }
  }
  return { drawn: Boolean(text), fontSize: text ? getComputedStyle(text).fontSize : null, ground: behind ? hex(behind) : null, stops: stops.length, worst };
})()`;

const NOTE = "Weekly sync — platform";
const openNote = async (cdp) => {
  await cdp.evaluate(snippets.clickText("button.nav-pill", "Notes"));
  await waitFor(cdp, "Boolean(document.querySelector('.list-panel .notes-entry'))", "the Notes library");
  await cdp.evaluate(snippets.openNotesEntry(NOTE));
  await waitFor(cdp, "Boolean(document.querySelector('button.transcript-speaker'))", "the transcript's speakers");
};
const settled = () => new Promise((done) => setTimeout(done, 400));

/** Each screen names the field styles it must measure, as selectors. */
const SCREENS = [
  { name: "Notes library, title bar and New folder", required: [".panel-search", ".app-titlebar .titlebar-search input", '.notes-tool-panel input[aria-label="Folder name"]'],
    open: async (cdp) => {
      await pressText(cdp, "button.nav-pill", "Notes");
      await waitFor(cdp, "Boolean(document.querySelector('.panel-search'))", "the library filter");
      await cdp.evaluate("document.querySelector('button.panel-tool[aria-label=\"New folder\"]').click()");
      await waitFor(cdp, "Boolean(document.querySelector('.notes-tool-panel input'))", "the New folder field");
      await cdp.evaluate("document.activeElement?.blur()");
      await settled();
    } },
  { name: "a note's transcript: Find and Rename", required: [".transcript-find-field", "form.transcript-rename input"], wide: true,
    open: async (cdp) => {
      await openNote(cdp);
      await cdp.evaluate("document.querySelector('button.transcript-find').click()");
      await waitFor(cdp, "Boolean(document.querySelector('.transcript-find-field'))", "Find");
      await cdp.evaluate("document.querySelector('button.transcript-speaker').click()");
      await waitFor(cdp, "Boolean(document.querySelector('form.transcript-rename input'))", "the rename form");
      await cdp.evaluate("document.activeElement?.blur()");
      await settled();
    } },
  { name: "Settings > Vocabulary", required: [".vocabulary-search", ".vocabulary-add input"],
    open: async (cdp) => { await cdp.evaluate(snippets.openSettingsScreen("Vocabulary")); await waitFor(cdp, "Boolean(document.querySelector('.vocabulary-search'))", "the vocabulary search"); } },
  { name: "Settings > Providers", required: [".providers-search"],
    open: async (cdp) => { await cdp.evaluate(snippets.openSettingsScreen("Providers")); await waitFor(cdp, "Boolean(document.querySelector('.providers-search'))", "the providers search"); } },
  { name: "Settings > Meetings", required: [".content textarea"],
    open: async (cdp) => {
      await cdp.evaluate(snippets.openSettingsScreen("Meetings"));
      await waitFor(cdp, "Boolean(document.querySelector('.content textarea'))", "a textarea");
      await cdp.evaluate("document.querySelector('.content textarea').scrollIntoView({ block: 'center' })");
      await settled();
    } },
];

export async function runFieldEdges(options) {
  const out = resolve(options.out);
  await mkdir(out, { recursive: true });
  const report = createReport({ url: options.url, fixtureBannerRemoved: false, timestamp: new Date().toISOString(),
    measurementScope: "measured in headless Edge against dev fixtures, not in the Tauri window" });
  let browser, cdp;
  let id = 0;
  try {
    browser = await launchEdge({ ...options, out });
    report.header.edgeVersion = browser.version.Browser ?? browser.version;
    cdp = await connectCdp(browser.target.webSocketDebuggerUrl);
    await cdp.send("Page.enable");
    for (const scheme of ["light", "dark"]) {
      await cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }] });
      for (const screen of SCREENS) {
        id += 1;
        const check = {
          id: String(id),
          claim: `${scheme}: on ${screen.name}, the header and Notes searches match adjacent buttons. Other fields retain a 3:1 edge. No input draws a second ring.`,
          expectation: `Each of ${screen.required.join(" | ")} measured; the two navigation searches have button fills and no ring. Each other field has an inset ring at least 1px wide, unblurred and unoffset, that is 3:1 or more on its ground; no input inside a search box has a box-shadow.`,
          note: `Fresh fixture load at ${screen.wide ? "1440x900" : "1000x720"}, banner removed, focus moved off any field; fields smaller than 40x20, off screen or with no fill (a title edited in place) are skipped, as are the meeting name on its own white fill and a select drawn as a button (the player's speed).`,
        };
        try {
          await cdp.send("Emulation.setDeviceMetricsOverride", { ...(screen.wide ? { width: 1440, height: 900 } : { width: 1000, height: 720 }), deviceScaleFactor: 1, mobile: false });
          await reload(cdp);
          await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar') && document.querySelector('.split-main, .content'))", "the fixture shell");
          await cdp.evaluate(snippets.removeFixtureBanner());
          report.header.fixtureBannerRemoved = true;
          await screen.open(cdp);
          await settled(); // Let the previously active navigation button finish its transition.
          const measured = await cdp.evaluate(fields(screen.required));
          const good = field => field !== null && (field.button
            ? field.edge === null && field.border === "0px" && field.peerFill === field.fill
            : field.edge !== null && field.contrast >= 3);
          addCheck(report, { ...check, measured,
            matches: Object.values(measured.own).every(good) && measured.fields.every(good) && measured.innerRings.length === 0 });
        } catch (error) {
          addCheck(report, { ...check, measured: { failedAt: error.message }, matches: false });
        }
      }
      id += 1;
      const live = {
        id: String(id),
        claim: `${scheme}: the gradient the live words are drawn in reaches 4.5:1 along its whole length on their ground.`,
        expectation: "The live row is drawn; sampled every 0.5% of --dusk-text, the lowest contrast against the composited ground is 4.5:1 or more.",
        note: "A meeting is started in the fixtures from the Meetings page, a partial line is sent through window.kw.transcript, and the row is read while it is open.",
      };
      try {
        await reload(cdp);
        await waitFor(cdp, "Boolean(document.querySelector('.app-titlebar'))", "the fixture shell");
        await cdp.evaluate(snippets.removeFixtureBanner());
        await pressText(cdp, "button.nav-pill", "Meetings");
        await waitFor(cdp, "[...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Start recording' && !b.disabled)", "Start recording");
        await pressText(cdp, "button", "Start recording");
        await waitFor(cdp, "![...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Start recording') && typeof window.kw?.transcript === 'function'", "the meeting to start");
        // Words still being heard: the fixtures' own emitter, as Rust sends a partial.
        await cdp.evaluate("window.kw.transcript('These are the words still being heard in the meeting', false)");
        await waitFor(cdp, "Boolean(document.querySelector('.live-row-open .live-text'))", "a live row", 20000);
        const measured = await cdp.evaluate(GRADIENT);
        addCheck(report, { ...live, measured, matches: measured.drawn && measured.stops > 1 && measured.worst !== null && measured.worst.contrast >= 4.5 });
      } catch (error) {
        addCheck(report, { ...live, measured: { failedAt: error.message }, matches: false });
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
    if (options.help) process.stdout.write(`${shellUsage().replace("shell-title-bar.mjs", "field-edges.mjs")}\n`);
    else {
      const failed = failedChecks(await runFieldEdges(options));
      if (failed.length) {
        console.error(`field-edges: ${failed.length} check(s) false: ${failed.join(", ")}`);
        process.exitCode = 1;
      }
    }
  } catch (error) {
    console.error(`field-edges failed: ${error.message}`);
    process.exitCode = 1;
  }
}
