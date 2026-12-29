#!/usr/bin/env node
/**
 * Runs every fixture check in headless Edge. The checks run in sequence because
 * several measure timing and three choose their own Edge port. Unless given a
 * URL, the runner starts and stops its own Vite fixture server.
 *
 * The first load warms Vite's compilation and waits for the title bar and kw,
 * which only the development fixtures install, before any check presses buttons.
 * A pass here is measured in headless Edge against dev fixtures, not in the Tauri window.
 */
import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, open, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { release } from "node:os";
import { fileURLToPath } from "node:url";
import { isEntryPoint } from "../ci/entry.mjs";
import { launchEdge } from "./browser.mjs";
import { connectCdp } from "./cdp.mjs";
import { waitFor } from "./interactions.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const sharedArgs = ({ url, out, port }) => ["--url", url, "--out", out, "--port", String(port)];
const positionalArgs = ({ url, out }) => [url, out];

/** One entry per fixture check, in the order they run (alphabetical by name). */
export const CHECKS = [
  { name: "activity", args: sharedArgs },
  { name: "calendar-settings", args: sharedArgs },
  { name: "change-speaker", args: sharedArgs },
  { name: "chip-menus", args: sharedArgs },
  { name: "destructive-confirms", args: sharedArgs },
  { name: "dictation-cut-short", args: sharedArgs },
  { name: "editor-handles", args: sharedArgs },
  { name: "field-edges", args: sharedArgs },
  { name: "first-dictation", args: sharedArgs },
  { name: "floating-windows", args: positionalArgs },
  { name: "folder-sharing", args: sharedArgs },
  { name: "follow-ups", args: sharedArgs },
  { name: "home", args: sharedArgs },
  { name: "known-voices", args: positionalArgs },
  { name: "level-meters", args: sharedArgs },
  { name: "list-panel-focus", args: sharedArgs },
  { name: "live-language", args: sharedArgs },
  { name: "local-models", args: sharedArgs },
  { name: "meaning-search", args: sharedArgs },
  { name: "meaning-search-notes", args: sharedArgs },
  { name: "meeting-discard", args: sharedArgs },
  { name: "meeting-local-model", args: sharedArgs },
  { name: "meeting-microphone", args: sharedArgs },
  { name: "meeting-plan", args: sharedArgs },
  { name: "meeting-recap", args: sharedArgs },
  { name: "meeting-recordings", args: sharedArgs },
  { name: "meeting-speaker-labels", args: sharedArgs },
  { name: "meeting-take-notes", args: sharedArgs },
  { name: "meeting-window-save", args: sharedArgs },
  { name: "meetings-calendar", args: sharedArgs },
  { name: "note-changed-elsewhere", args: sharedArgs },
  { name: "note-draft-navigation", args: sharedArgs },
  { name: "note-meta", args: sharedArgs },
  { name: "note-playback", args: sharedArgs },
  { name: "notes-library-counts", args: sharedArgs },
  { name: "notes-loading", args: sharedArgs },
  { name: "people", args: sharedArgs },
  { name: "privacy-settings", args: sharedArgs },
  { name: "recognition", args: sharedArgs },
  { name: "reduced-motion", args: sharedArgs },
  { name: "screen-sweep", args: ({ url, out, port }) => [url, out, "1280", "800", "light",
    process.env.KW_VISUAL_REDUCED_MOTION === "1" ? "reduce" : "no-preference", String(port)],
    note: "judges nothing: a line per screen and a contact sheet to read; it fails only when a screen cannot be reached" },
  { name: "scrollbars", args: sharedArgs },
  { name: "search-controls", args: sharedArgs },
  { name: "settings-return", args: sharedArgs },
  { name: "shell-title-bar", args: sharedArgs },
  { name: "speaker-rename-form", args: sharedArgs },
  { name: "summary-setup", args: sharedArgs },
  { name: "summary-undo", args: sharedArgs },
  { name: "support-details", args: sharedArgs },
  { name: "task-loading", args: sharedArgs },
  { name: "three-issues", args: sharedArgs },
  { name: "transcript-column", args: sharedArgs },
  { name: "transcript-follow-rename", args: sharedArgs },
  { name: "transcript-search", args: sharedArgs },
  { name: "transcript-topics", args: sharedArgs },
  { name: "trash", args: sharedArgs },
  { name: "trash-partial", args: sharedArgs },
  { name: "unfinished-review", args: sharedArgs },
  { name: "ux-review-items", args: sharedArgs },
  { name: "word-highlight", args: sharedArgs },
  { name: "workflow-focus", args: sharedArgs },
  { name: "workflow-races", args: sharedArgs },
];

/** Every other .mjs file in this folder, with why the runner does not run it. */
export const NOT_RUN = {
  "app-windows.mjs": "drives the real application; never run unattended",
  "args.mjs": "shared argument parser",
  "browser.mjs": "shared Edge launcher and cleanup",
  "cdp.mjs": "shared DevTools client",
  "design-compare.mjs": "needs approved design boards and runtime absent from this repository",
  "design-server.mjs": "shared design comparison server",
  "interactions.mjs": "shared browser interactions",
  "notes-smoke.mjs": "drives the real application; never run unattended",
  "report.mjs": "shared report helpers",
  "run-all.mjs": "this runner",
  "snippets.mjs": "shared page snippets",
  "start-app.mjs": "starts the real application",
  "summary-mock.mjs": "shared summary mock",
  "summary-smoke.mjs": "drives the real application; never run unattended",
  "targets.mjs": "shared target selection",
  "win32.mjs": "shared native window helpers",
};

export function runAllUsage() {
  return `Usage: node tools/visual-check/run-all.mjs [options]

  --url <url>           Use a fixture server that is already running; start none
  --out <directory>     Logs and each check's own output (default: target/visual-check/<timestamp>)
  --only <a,b,...>      Run only these checks, by name
  --port <number>       Edge debugging port for the checks that take one (default: a free loopback port)
  --timeout <seconds>   Longest one check may run (default: 600)
  --list                Print what would run, and what is never run and why; run nothing
  --help                Print this usage`;
}

export function parseRunArgs(argv) {
  const result = { url: null, out: null, only: null, port: null, timeout: 600, list: false, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (flag === "--help") result.help = true;
    else if (flag === "--list") result.list = true;
    else if (["--url", "--out", "--only", "--port", "--timeout"].includes(flag)) {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) throw new Error(`${flag} requires a value`);
      i += 1;
      const key = flag.slice(2);
      if (key === "port" || key === "timeout") {
        const number = Number(value);
        if (!Number.isFinite(number) || number <= 0) throw new Error(`${flag} requires a positive number`);
        result[key] = number;
      } else if (key === "only") {
        const names = value.split(",").map(name => name.trim());
        if (names.some(name => !name)) throw new Error("--only requires a non-empty list of checks");
        for (const name of names) {
          if (!CHECKS.some(check => check.name === name)) throw new Error(`Unknown check in --only: ${name}`);
        }
        result.only = names;
      } else result[key] = value;
    } else throw new Error(`Unknown option: ${flag}`);
  }
  return result;
}

export function summarize(rows) {
  const failed = rows.filter(row => row.exitCode !== 0 || row.timedOut);
  return {
    lines: [`${rows.length} checks: ${rows.length - failed.length} passed${failed.length
      ? `, ${failed.length} failed (${failed.map(row => row.name).join(", ")})` : ""}`],
    exitCode: failed.length ? 1 : 0,
  };
}

function selectedChecks(options) {
  return CHECKS.filter(check => options.only === null || options.only.includes(check.name));
}

async function freePort() {
  const server = createServer();
  return new Promise((done, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const port = server.address().port;
      server.close(error => error ? reject(error) : done(port));
    });
  });
}

async function logTail(path, count = 15) {
  const text = await readFile(path, "utf8");
  return text.trimEnd().split(/\r?\n/).slice(-count).map(line => line.slice(0, 240));
}

function startLogged(args, cwd, log) {
  // Inherited descriptors write both streams as they arrive, without buffering a check's output in memory.
  const child = spawn(process.execPath, args, { cwd, windowsHide: true, stdio: ["ignore", log.fd, log.fd] });
  const state = { child, ended: false, error: null, done: null };
  child.once("error", error => { state.error = error; });
  state.done = new Promise(done => child.once("close", exitCode => {
    state.ended = true;
    done(exitCode);
  }));
  return state;
}

async function killTree(child) {
  if (!child || child.exitCode !== null) return;
  // taskkill needs the root alive to find the check's browser descendants.
  if (process.platform === "win32" && child.pid) {
    await new Promise(done => execFile("taskkill", ["/PID", String(child.pid), "/T", "/F"],
      { windowsHide: true }, () => done()));
  }
  if (child.exitCode === null) child.kill();
}

// An explicit --out may be reused while investigating a failure. Claim
// each attempt separately, including starts interrupted before the first case.
export async function claimOutput(base, stamp) {
  await mkdir(base, { recursive: true });
  for (let attempt = 0; ; ++attempt) {
    const dir = attempt ? join(base, `attempt-${stamp}-${attempt}`) : base;
    await mkdir(dir, { recursive: true });
    if (existsSync(join(dir, "summary.json"))) continue;
    try {
      await writeFile(join(dir, "started.json"), JSON.stringify({ stamp }) + "\n", {flag:"wx"});
      return dir;
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
    }
  }
}

function revision() {
  try {
    return execFileSync("git", ["rev-parse","HEAD"], {cwd:root,encoding:"utf8",stdio:["ignore","pipe","ignore"]}).trim();
  } catch { return null; }
}

export async function runAll(options) {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const out = await claimOutput(resolve(root, options.out ?? `target/visual-check/${stamp}`), stamp);
  const startedAt = new Date().toISOString();
  const startedServer = options.url === null;
  let url = options.url;
  let server;
  let running;
  let browser;
  let cdp;
  let interrupted = false;
  const abort = new AbortController();
  const stopping = new Map();
  const rows = [];
  const evidence = {
    revision:revision(), run:process.env.GITHUB_RUN_ID ?? null, attempt:process.env.GITHUB_RUN_ATTEMPT ?? null,
    os:release(), arch:process.arch, node:process.version, selected:selectedChecks(options).map(c=>c.name),
    excluded:CHECKS.filter(c=>options.only && !options.only.includes(c.name)).map(c=>c.name),
    startedServer, startedAt, checks:rows, completed:false,
  };
  const save = () => writeFile(join(out, "summary.json"), JSON.stringify({...evidence,url},null,2)+"\n");
  console.log("Logs:",out);
  await save();
  const checkInterrupted = () => {
    if (interrupted) throw new Error("Interrupted");
  };
  const onInterrupt = () => {
    interrupted = true;
    abort.abort(new Error("Interrupted"));
    // The finally block awaits the same cleanup if a signal interrupts a tree kill.
    void stopProcesses().catch(() => {});
  };
  function stopChild(child) {
    if (!child) return Promise.resolve();
    if (!stopping.has(child)) stopping.set(child, killTree(child));
    return stopping.get(child);
  }
  async function stopProcesses() {
    await Promise.all([stopChild(running?.child), stopChild(server?.child), stopChild(browser?.child)]);
    await Promise.all(stopping.values());
  }
  const withInterrupt = promise => {
    if (abort.signal.aborted) return Promise.reject(abort.signal.reason);
    return new Promise((done, reject) => {
      const stop = () => reject(abort.signal.reason);
      abort.signal.addEventListener("abort", stop, { once: true });
      promise.then(done, reject).finally(() => abort.signal.removeEventListener("abort", stop));
    });
  };
  process.on("SIGINT", onInterrupt);
  try {
    if (startedServer) {
      const vite = join(root, "apps/desktop/node_modules/vite/bin/vite.js");
      if (!existsSync(vite)) throw new Error("apps/desktop has no node_modules; run `npm ci` there first");
      const port = await freePort();
      checkInterrupted();
      url = `http://127.0.0.1:${port}/`;
      const logPath = join(out, "vite.log");
      const log = await open(logPath, "w");
      try {
        checkInterrupted();
        server = startLogged([vite, "--port", String(port), "--strictPort", "--host", "127.0.0.1"], join(root, "apps/desktop"), log);
      } finally { await log.close(); }
      const deadline = Date.now() + 60_000;
      let ready = false;
      while (Date.now() < deadline) {
        checkInterrupted();
        if (server.ended || server.child.exitCode !== null) break;
        try {
          ready = await withInterrupt(Promise.race([
            fetch(url, { signal: AbortSignal.any([abort.signal, AbortSignal.timeout(Math.min(1000, deadline - Date.now()))]) })
              .then(async response => { await response.body?.cancel(); return response.ok; }),
            server.done.then(() => false),
          ]));
        } catch { checkInterrupted(); }
        if (ready) break;
        await withInterrupt(Promise.race([new Promise(done => setTimeout(done, 100)), server.done]));
      }
      if (!ready || server.ended || server.child.exitCode !== null) {
        const reason = server.error?.message ?? (server.ended || server.child.exitCode !== null ? "Vite exited before answering" : "Vite did not answer within 60 seconds");
        throw new Error(`${reason}\n${(await logTail(logPath)).join("\n")}`);
      }
    }
    checkInterrupted();
    // Concurrent suites must never attach to a different suite's DevTools page.
    const debugPort = options.port ?? await freePort();
    evidence.debugPort = debugPort;
    try {
      // Wait for launchEdge to return its child even after Ctrl+C, so cleanup owns it.
      browser = await launchEdge({ port: debugPort, out: join(out, "warm-up"), url });
      checkInterrupted();
      cdp = await withInterrupt(connectCdp(browser.target.webSocketDebuggerUrl));
      await withInterrupt(waitFor(cdp,
        "Boolean(document.querySelector('.app-titlebar')) && typeof window.kw !== 'undefined'",
        "the fixture title bar and window.kw", 120_000));
      evidence.browser = browser.version?.Browser;
      evidence.warmup = browser.attempts;
      evidence.display = await cdp.evaluate(`({
        motion: matchMedia("(prefers-reduced-motion: reduce)").matches ? "reduce" : "no-preference",
        focus: document.hasFocus(), visible:document.visibilityState, deviceScale:devicePixelRatio,
        language: navigator.language, viewport:[innerWidth,innerHeight],
      })`);
      await save();
    } catch (error) {
      throw new Error(`Fixture warm-up failed; no checks were run: ${error.message}`);
    } finally {
      try { await cdp?.close(); }
      finally { await stopChild(browser?.child); browser = null; }
    }
    for (const check of selectedChecks(options)) {
      checkInterrupted();
      evidence.running = check.name;
      await save();
      const checkOut = join(out, check.name);
      await mkdir(checkOut, { recursive: true });
      const log = await open(join(out, `${check.name}.log`), "w");
      const start = Date.now();
      let timer;
      let timeoutKill;
      let timedOut = false;
      let exitCode;
      try {
        checkInterrupted();
        running = startLogged([join(root, "tools/visual-check", `${check.name}.mjs`),
          ...check.args({ url, out: checkOut, port: debugPort })], root, log);
        timer = setTimeout(() => {
          timedOut = true;
          timeoutKill = stopChild(running.child);
        }, options.timeout * 1000);
        exitCode = await withInterrupt(running.done);
        // taskkill can still be closing Edge descendants after the Node child exits.
        await timeoutKill;
        if (running.error) await log.write(`${running.error.message}\n`);
      } finally {
        clearTimeout(timer);
        await log.close();
      }
      const row = { name: check.name, exitCode, seconds: Number(((Date.now() - start) / 1000).toFixed(1)), timedOut };
      rows.push(row);
      evidence.running = null;
      await save();
      running = null;
      if (timedOut || exitCode !== 0) console.log("Reproduce: node tools/visual-check/run-all.mjs --only " + check.name);
      if (timedOut) console.log(`FAIL  ${check.name}  timed out after ${options.timeout}s`);
      else if (exitCode === 0) console.log(`PASS  ${check.name}  ${row.seconds}s`);
      else console.log(`FAIL  ${check.name}  exit ${exitCode}  ${row.seconds}s`);
      if (check.note) console.log(`  ${check.note}`);
    }
    await stopChild(server?.child);
    evidence.completed = true;
    evidence.finishedAt = new Date().toISOString();
    await save();
    for (const row of rows.filter(row => row.exitCode !== 0 || row.timedOut)) {
      console.log(`\n${row.name}: last 15 log lines`);
      for (const line of await logTail(join(out, `${row.name}.log`))) console.log(line);
    }
    for (const line of summarize(rows).lines) console.log(line);
    console.log(`Logs: ${out}`);
    return { rows, out, url };
  } catch (error) {
    evidence.interrupted = interrupted;
    evidence.failure = error.message.slice(0,1000);
    await save();
    throw error;
  } finally {
    try { await stopProcesses(); }
    finally {
      process.removeListener("SIGINT", onInterrupt);
      if (interrupted) process.exit(130);
    }
  }
}

if (isEntryPoint(import.meta.url)) {
  try {
    const options = parseRunArgs(process.argv.slice(2));
    if (options.help) console.log(runAllUsage());
    else if (options.list) {
      for (const check of selectedChecks(options)) {
        console.log(`${check.name}: node tools/visual-check/${check.name}.mjs ${check.args({
          url: "<url>", out: `<out>/${check.name}`, port: options.port ?? "<port>",
        }).join(" ")}`);
        if (check.note) console.log(`  ${check.note}`);
      }
      for (const [file, reason] of Object.entries(NOT_RUN)) console.log(`Not run: ${file}: ${reason}`);
    } else process.exitCode = summarize((await runAll(options)).rows).exitCode;
  } catch (error) {
    console.error(`run-all failed: ${error.message}`);
    process.exitCode = 2;
  }
}
