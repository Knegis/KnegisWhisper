#!/usr/bin/env node
/**
 * Renders a board of the approved design and the matching screen of the app at
 * one size, and saves the two side by side, so "does it match?" is a look rather
 * than an opinion formed by reading CSS.
 *
 *   node tools/visual-check/design-compare.mjs --url http://127.0.0.1:5197/ \
 *     --boards <folder with *.dc.html> --runtime <dc-runtime.js> \
 *     --out target/design-compare [--only Dictation,Notes] [--sizes 1280x800,1000x720] \
 *     [--scheme light]
 *
 * The boards live in the design canvas, not in this repository, so their folder
 * and the canvas's runtime are arguments. A board loads `./support.js`; this
 * serves the runtime at that name, which is all the canvas's own page adds.
 *
 * The app side is the Vite dev server's fixtures, so every picture here is
 * "measured in headless Edge against dev fixtures, not in the Tauri window".
 * Browser control uses a private pipe. Supply a separate fixture server with --url.
 */
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { serve } from "./design-server.mjs";

import { killBrowser, launchPrivateEdge } from "./browser.mjs";
import { removeFixtureBanner } from "./snippets.mjs";

const delay = (ms) => new Promise((done) => setTimeout(done, ms));

function parse(argv) {
  const out = { sizes: "1280x800", scheme: "light", only: null, settle: 1800 };
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i].replace(/^--/, "");
    if (key === "port") continue; // Older callers may still supply a debugger port.
    if (!(key in out) && !["url", "boards", "runtime", "out"].includes(key)) throw new Error(`Unknown argument ${argv[i]}`);
    out[key] = argv[i + 1];
  }
  for (const needed of ["url", "boards", "runtime", "out"]) {
    if (!out[needed]) throw new Error(`--${needed} is required`);
  }
  return out;
}

/**
 * How to reach each board's screen in the fixtures: the text of what to press,
 * in order. A step is `[selector, text]`.
 */
const SETTINGS = (tile) => [["button.nav-pill", "Settings"], ["button.sheet-tile", tile]];
const SCREENS = {
  Dictation: [],
  Meetings: [["button", "Meetings"]],
  Notes: [["button", "Notes"], ["first", ".notes-entry[title^='Weekly sync']"]],
  NotesEmpty: [["button", "Notes"]],
  Import: [["button", "Notes"], ["button", "Import"], ["button", "Audio or video"]],
  Settings: [["button.nav-pill", "Settings"]],
  Shortcuts: SETTINGS("Shortcuts"),
  MeetingSettings: SETTINGS("Meetings"),
  Vocabulary: SETTINGS("Vocabulary"),
  Transcription: SETTINGS("Transcription"),
  Intelligence: SETTINGS("Cleanup & summaries"),
  LocalModels: SETTINGS("Local text models"),
  Providers: SETTINGS("Providers"),
  Calendar: SETTINGS("Calendar"),
  LocalApi: SETTINGS("Local API"),
  Cli: SETTINGS("CLI"),
  Mcp: SETTINGS("MCP"),
  Diagnostics: SETTINGS("Diagnostics"),
};


async function go(client, url, settle) {
  await client.send("Page.navigate", { url });
  await delay(settle);
}

async function press(client, [selector, text]) {
  if (selector === "first") {
    await client.evaluate(`(() => { const el = document.querySelector(${JSON.stringify(text)}); if (!el) throw new Error('no ' + ${JSON.stringify(text)}); el.click(); })()`);
  } else {
    await client.evaluate(`(() => {
      const wanted = ${JSON.stringify(text)}.toLowerCase();
      const hit = [...document.querySelectorAll(${JSON.stringify(selector)})]
        .find((item) => item.textContent.trim().toLowerCase() === wanted
          || item.querySelector?.('.sheet-tile-label')?.firstChild?.textContent.trim().toLowerCase() === wanted);
      if (!hit) throw new Error('Could not find ' + wanted);
      hit.click();
    })()`);
  }
  await delay(500);
}

const options = parse(process.argv.slice(2));
const out = resolve(options.out);
await mkdir(out, { recursive: true });
const { server, port, prefix } = await serve({ boards: resolve(options.boards), runtime: resolve(options.runtime), out });
const base = `http://127.0.0.1:${port}${prefix}`;
const profile = await mkdtemp(join(tmpdir(), "kw-design-edge-"));
let edge;
const failures = [];
try {
  edge = await launchPrivateEdge(profile);
  const { client } = edge;
  await client.send("Page.enable");
  await client.send("Runtime.enable");
  await client.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: options.scheme }] });
  const names = options.only ? options.only.split(",") : Object.keys(SCREENS);
  if (names.some(name => !Object.hasOwn(SCREENS, name))) throw new Error("Unknown design screen.");
  const sizes = options.sizes.split(",").map((size) => size.split("x").map(Number));
  for (const name of names) {
    for (const [width, height] of sizes) {
      await client.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
      const stem = `${name}-${width}x${height}`;
      await go(client, `${base}/${name}.dc.html`, Number(options.settle));
      await client.screenshot(join(out, `${stem}-board.png`));
      try {
        await go(client, options.url, Number(options.settle));
        await client.evaluate(removeFixtureBanner());
        for (const step of SCREENS[name] ?? []) await press(client, step);
        await delay(600);
        await client.screenshot(join(out, `${stem}-app.png`));
      } catch (error) {
        failures.push(`${stem}: ${error.message}`);
        continue;
      }
      await client.send("Emulation.setDeviceMetricsOverride", { width: width * 2 + 40, height: height + 50, deviceScaleFactor: 1, mobile: false });
      await go(client, `${base}/pair?a=${stem}-board.png&b=${stem}-app.png`, 400);
      await client.screenshot(join(out, `${stem}.png`));
      console.log(`${stem}.png`);
    }
  }
} finally {
  if (edge) {
    await edge.client.close();
    await killBrowser(edge.child);
  }
  server.close();
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}
if (failures.length > 0) {
  console.error(failures.join("\n"));
  process.exitCode = 1;
}
