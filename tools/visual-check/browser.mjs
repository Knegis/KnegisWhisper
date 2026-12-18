/** Launches the isolated Edge instance used for fixture-based visual checks. */
import { existsSync } from "node:fs";
import { appendFile, mkdir } from "node:fs/promises";
import { spawn, execFile } from "node:child_process";
import { promisify } from "node:util";
import { join } from "node:path";
import { openPipePage } from "./cdp.mjs";

const execFileAsync = promisify(execFile);
const delay = (ms) => new Promise((resolveDelay) => setTimeout(resolveDelay, ms));

export function findEdge(explicit) {
  if (explicit) {
    if (!existsSync(explicit)) throw new Error(`Edge was not found at ${explicit}`);
    return explicit;
  }
  const candidates = [
    process.env["ProgramFiles(x86)"]
      && join(
        process.env["ProgramFiles(x86)"],
        "Microsoft",
        "Edge",
        "Application",
        "msedge.exe",
      ),
    process.env.ProgramFiles
      && join(
        process.env.ProgramFiles,
        "Microsoft",
        "Edge",
        "Application",
        "msedge.exe",
      ),
  ].filter(Boolean);
  const found = candidates.find(existsSync);
  if (!found) throw new Error("Could not find msedge.exe; pass --edge <path>.");
  return found;
}

export async function jsonAt(port, path, signal) {
  const response = await fetch(`http://127.0.0.1:${port}${path}`, { signal });
  if (!response.ok) throw new Error(`Debug endpoint returned ${response.status}`);
  return response.json();
}

/**
 * Edge's command line for a check (KNEG-594). Always `--mute-audio`: the fixture
 * recordings are an audible tone, and no check needs sound, because they measure
 * `play()` calls and the media element's state. `extraArgs` go before the URL,
 * for a check that needs the browser itself set up differently.
 */
export function edgeArgs({ port, out, url, width = 1000, height = 720, extraArgs = [], hideScrollbars = true }) {
  return [
    "--headless=new",
    ...(process.env.KW_VISUAL_REDUCED_MOTION === "1" ? ["--force-prefers-reduced-motion"] : []),
    ...(process.platform === "win32" ? ["--edge-skip-compat-layer-relaunch"] : []),
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${join(out, "edge-profile")}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-extensions",
    "--mute-audio",
    ...(hideScrollbars ? ["--hide-scrollbars"] : []),
    `--window-size=${width},${height}`,
    ...extraArgs.filter((arg) => arg !== "--mute-audio"),
    url,
  ];
}

/**
 * Start something, poll until it shows what is wanted, and start it once more
 * if it doesn't in time (KNEG-595). Each attempt has its own deadline, and each
 * poll is given a signal that aborts at that deadline and is raced against it,
 * so a request that stalls can't hold an attempt past its deadline: the
 * attempt is stopped and the next begins (the review of e806cb7). Browser-free,
 * so `browser.test.mjs` tests it with fakes.
 *
 * `start()` returns a child; `poll(signal)` resolves to what is wanted, or to
 * something falsy, or rejects, while it isn't up yet; `stop(child)` ends one.
 */
export async function startUntilPage({
  start,
  poll,
  stop,
  deadlines = [10_000, 30_000],
  interval = 100,
  pause = 500,
  onAttempt = () => {},
}) {
  const attempts = [];
  for (const deadlineMs of deadlines) {
    const started = Date.now();
    const child = start();
    let failures = 0;
    let lastFailure = null;
    const record = async status => {
      const row = { attempt: attempts.length + 1, status, deadlineMs,
        elapsedMs: Date.now() - started, failures, lastFailure };
      attempts.push(row);
      await onAttempt(row);
    };
    const deadline = Date.now() + deadlineMs;
    while (Date.now() < deadline) {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), Math.max(1, deadline - Date.now()));
      const timedOut = new Promise((resolveTimeout) =>
        controller.signal.addEventListener("abort", () => resolveTimeout(null), { once: true }));
      let found;
      try {
        const polling = Promise.resolve().then(() => poll(controller.signal));
        // A poll that loses the race may still reject later; that is expected.
        polling.catch(() => {});
        found = await Promise.race([polling, timedOut]);
        if (!found) lastFailure = controller.signal.aborted ? "endpoint timeout" : "page not ready";
      } catch (error) {
        failures++;
        lastFailure = error?.cause?.code ?? error?.name ?? "endpoint unavailable";
      } finally {
        clearTimeout(timer);
        controller.abort();
      }
      if (found) {
        try { await record("ready"); } catch (error) { await stop(child); throw error; }
        return { child, ...found, attempts };
      }
      await delay(Math.min(interval, Math.max(0, deadline - Date.now())));
    }
    await stop(child);
    await record("timeout");
    // Let the stopped Edge let go of its profile before the next start.
    await delay(pause);
  }
  const [first, ...rest] = deadlines.map((ms) => ms / 1000);
  throw new Error(
    `Headless Edge did not expose a page target within ${first} seconds` +
      rest.map((seconds) => `, nor within ${seconds} on a second start`).join("") + ".",
  );
}

/**
 * Start headless Edge on the fixture page and return its page target.
 *
 * A start that shows no page target in time is tried once more, with a longer
 * deadline (KNEG-595): the first start after the runner's warm-up Edge closed was
 * seen to take over 10 s twice on 2026-12-08, failing a check that then passed
 * alone. A second miss is a real failure. See `startUntilPage`.
 */
export async function launchEdge(options) {
  await mkdir(options.out, { recursive: true });
  const executable = findEdge(options.edge);
  return startUntilPage({
    start: () => spawn(executable, edgeArgs(options), { stdio: "ignore", windowsHide: true }),
    poll: async (signal) => {
      const targets = await jsonAt(options.port, "/json/list", signal);
      const target = targets.find(
        (item) => item.type === "page" && item.url.startsWith(options.url),
      );
      return target ? { target, version: await jsonAt(options.port, "/json/version", signal) } : null;
    },
    stop: killBrowser,
    onAttempt: row => appendFile(join(options.out, "edge-starts.jsonl"), JSON.stringify(row) + "\n"),
  });
}

export async function killBrowser(child) {
  if (!child || child.exitCode !== null) return;
  child.kill();
  if (process.platform === "win32" && child.pid) {
    try {
      await execFileAsync(
        "taskkill",
        ["/PID", String(child.pid), "/T", "/F"],
        { windowsHide: true },
      );
    } catch {
      // The child may already have exited after the normal close.
    }
  }
}

/** Boards use inherited pipes, with no TCP debugger exposing page URLs. */
export async function launchPrivateEdge(profile) {
  const child = spawn(findEdge(), [
    "--headless=new", "--remote-debugging-pipe",
    // The Windows compatibility relaunch drops the inherited pipe descriptors.
    ...(process.platform === "win32" ? ["--edge-skip-compat-layer-relaunch"] : []),
    `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check", "--disable-extensions",
    "--mute-audio", "--hide-scrollbars", "about:blank",
  ], { stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"], windowsHide: true });
  let timeout;
  try {
    const client = await Promise.race([openPipePage(child),
      new Promise((_, reject) => { timeout = setTimeout(() => reject(new Error("Private Edge startup timed out")), 15000); })]);
    return { child, client };
  } catch (error) {
    await killBrowser(child);
    throw error;
  } finally { clearTimeout(timeout); }
}
