// Every screen at one size and theme: sideways overflow, one h1, what still moves, and a
// contact sheet to look at.
//
//   node tools/visual-check/screen-sweep.mjs <url> <out> <width> <height> [light|dark] [no-preference|reduce] [port]
import { launchEdge, killBrowser } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { removeFixtureBanner } from "./snippets.mjs";
import { reload, waitFor } from "./interactions.mjs";
import { join, resolve } from "node:path";
import { mkdirSync, writeFileSync } from "node:fs";

const [url, outArg, widthArg, heightArg, scheme = "light", motion = "no-preference", portArg = "9378"] = process.argv.slice(2);
const out = resolve(outArg);
mkdirSync(out, { recursive: true });
const width = Number(widthArg);
const height = Number(heightArg);
const delay = (ms) => new Promise((d) => setTimeout(d, ms));
const edge = await launchEdge({ port: Number(portArg), out, url, width, height });
const c = await connectCdp(edge.target.webSocketDebuggerUrl);
const lines = [];
const shots = [];

const NAV = (label) => `[...document.querySelectorAll('button.nav-pill')].find(b => b.textContent.trim() === ${JSON.stringify(label)})`;
const TILE = (label) => `[...document.querySelectorAll('button.sheet-tile')].find(b => b.querySelector('.sheet-tile-label')?.firstChild?.textContent.trim() === ${JSON.stringify(label)})`;
const SCREENS = [
  ["Home", [NAV("Home")]],
  ["Dictation", [NAV("Dictation")]],
  ["Meetings", [NAV("Meetings")]],
  ["Notes", [NAV("Notes")]],
  ["Activity", [NAV("Home"), "document.querySelector('.home-activity')"]],
  ["Import", [NAV("Notes"), `[...document.querySelectorAll('.list-panel button')].find(b => b.textContent.trim() === 'Import')`, `[...document.querySelectorAll('.notes-context-menu button')].find(b => b.textContent.trim() === 'Audio or video')`]],
  ["Settings", [NAV("Settings")]],
  ...["Microphone", "Languages", "Cleanup & summaries", "Privacy", "Shortcuts", "Meetings", "Vocabulary", "Calendar", "Transcription", "Local text models", "Providers", "Local API", "CLI", "MCP", "Diagnostics"].map((t) => [`S-${t}`, [NAV("Settings"), TILE(t)]]),
];

try {
  await c.send("Page.enable");
  await c.send("Runtime.enable");
  await c.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: motion }] });
  for (const [name, steps] of SCREENS) {
    await c.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    // Loading the document doesn't guarantee that the app or the next
    // menu has mounted. Wait for each target without repeating the click.
    await reload(c, 30_000);
    await waitFor(c, "Boolean(window.kw && document.querySelector('button.nav-pill'))", `${name} shell`, 30_000);
    await c.evaluate(removeFixtureBanner());
    if (name === "Activity") await c.evaluate('kw.interrupted("20260901-101500-3f2a9c1e.wav", true, "Example meeting")');
    for (const step of steps) {
      await waitFor(c, `Boolean(${step})`, `${name} control ${step}`);
      await c.evaluate(`(${step}).click(); true`);
      await delay(450);
    }
    await delay(500);
    const m = await c.evaluate(`(() => {
      const root = document.documentElement;
      const scroller = document.querySelector('dialog[open]') ?? document.querySelector('.split-main') ?? document.querySelector('.content');
      const box = scroller.getBoundingClientRect();
      const wide = [];
      for (const el of (document.querySelector('dialog[open]') ?? document.querySelector('.content, .split-main, main') ?? document.body).querySelectorAll('*')) {
        if (el.closest('pre, .terminal, svg, [hidden], .tile-weather, .tile-streak-art, .art-weather, .art-streak, .sr-only')) continue;
        const r = el.getBoundingClientRect();
        if (r.width > 0 && r.right > box.right + 1 && wide.length < 4) wide.push((el.className && typeof el.className === 'string' ? el.className.split(' ')[0] : el.tagName) + ':' + Math.round(r.right - box.right));
      }
      const endless = document.getAnimations().filter(a => a.playState === 'running' && a.effect?.getTiming?.().iterations === Infinity).map(a => a.animationName ?? 'x');
      const clipped = [...document.querySelectorAll('button, a, input, select, textarea')].filter(el => { const r = el.getBoundingClientRect(); return r.width > 0 && (el.scrollWidth > el.clientWidth + 2) && !['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName); }).slice(0, 3).map(el => el.textContent.trim().slice(0, 24));
      return { sw: root.scrollWidth - innerWidth, inner: scroller.scrollWidth - scroller.clientWidth, h1: document.querySelectorAll('h1').length, scrollH: scroller.scrollHeight, wide, endless: [...new Set(endless)], clipped };
    })()`);
    lines.push(`${name.padEnd(24)} pageX=${m.sw} scrollX=${m.inner} h1=${m.h1} wide=[${m.wide.join(" ")}] clipped=[${m.clipped.join(" | ")}] moving=${m.endless.length ? m.endless.join(",") : "-"}`);
    const tall = Math.min(Math.max(height, m.scrollH + 110), 1500);
    await c.send("Emulation.setDeviceMetricsOverride", { width, height: tall, deviceScaleFactor: 1, mobile: false });
    await delay(350);
    const file = name.replace(/[^\w-]+/g, "_") + ".png";
    await c.screenshot(join(out, file));
    shots.push({ name, file, tall });
  }
  const cells = shots.map((s) => `<figure><img src="${s.file}" width="${Math.round(width * 0.5)}"><figcaption>${s.name}</figcaption></figure>`).join("");
  const sheet = join(out, "sheet.html");
  writeFileSync(sheet, `<!doctype html><meta charset="utf-8"><style>body{margin:0;padding:12px;background:#555;display:flex;flex-wrap:wrap;gap:10px;align-items:flex-start;font:11px sans-serif;color:#eee}figure{margin:0}figcaption{margin-top:3px}</style>${cells}`);
  await c.send("Emulation.setDeviceMetricsOverride", { width: Math.round((width * 0.5 + 10) * 6 + 24), height: 1700, deviceScaleFactor: 1, mobile: false });
  await c.send("Page.navigate", { url: "file:///" + sheet.replace(/\\/g, "/") });
  await waitFor(c, `document.images.length === ${shots.length} && [...document.images].every(img => img.complete && img.naturalWidth > 0)`, "all contact sheet images");
  await c.screenshot(join(out, "sheet.png"));
} finally {
  console.log(lines.join("\n"));
  await c.close();
  await killBrowser(edge.child);
}
