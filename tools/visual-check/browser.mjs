/** Launches the isolated Edge instance used for fixture-based visual checks. */
import { existsSync } from "node:fs";
import { mkdir } from "node:fs/promises";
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

export async function jsonAt(port, path) {
  const response = await fetch(`http://127.0.0.1:${port}${path}`);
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
 * Start headless Edge on the fixture page and return its page target.
 *
 * A start that shows no page target in time is tried once more, with a longer
 * deadline (KNEG-595): the first start after the runner's warm-up Edge closed was
 * seen to take over 10 s twice on 2026-12-08, failing a check that then passed
 * alone. A second miss is a real failure.
 */
export async function launchEdge(options) {
  await mkdir(options.out, { recursive: true });
  const executable = findEdge(options.edge);
  for (const deadlineMs of [10_000, 30_000]) {
    const child = spawn(executable, edgeArgs(options), { stdio: "ignore", windowsHide: true });
    const deadline = Date.now() + deadlineMs;
    while (Date.now() < deadline) {
      try {
        const targets = await jsonAt(options.port, "/json/list");
        const target = targets.find(
          (item) => item.type === "page" && item.url.startsWith(options.url),
        );
        if (target) {
          return {
            child,
            target,
            version: await jsonAt(options.port, "/json/version"),
          };
        }
      } catch {
        // The endpoint appears after Edge has started its debugging server.
      }
      await delay(100);
    }
    await killBrowser(child);
    // Let the killed Edge let go of its profile before the second start.
    await delay(500);
  }
  throw new Error("Headless Edge did not expose a page target within 10 seconds, nor within 30 on a second start.");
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
