// Runs one test per process. Tauri owns the Windows event loop and multiple
// GUI tests cannot create successive loops in the same process.
import { createHash } from "node:crypto";
import { execFileSync, spawn } from "node:child_process";
import { createReadStream } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { release } from "node:os";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { isEntryPoint } from "./entry.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const desktop = join(root, "apps", "desktop");
const requireDesktop = createRequire(join(desktop, "package.json"));
const tests = {
  shortcut: "shortcut_native_test::native_shortcut_recorder",
  windows: "window_ipc_native_test::window_ipc_native_commands_private_events_and_playback",
  recovery: "meeting::native_recovery_test::recovered_provider_and_lightweight_notes_cross_native_ipc",
  progress: "meeting_progress_native_test::native_meeting_progress_and_settings_ipc",
  deletion: "recording_state_native_test::recording_deletion_retry_crosses_native_ipc_after_reopening_the_database",
  summaries: "summary_native_test::summary_setup_generation_failure_and_cancel_cross_native_ipc",
};
const speech = {
  restart: "local_model::tests::native_concurrent_recovery_transcribes_after_process_loss",
  correction: "meeting::correction::tests::installed_swedish_correction",
  switching: "meeting::correction::tests::installed_live_language_round_trip",
};

export function desktopTestBinary(offline) {
  const output = execFileSync("cargo", ["test", "--no-run", "--profile", "ci", "--locked",
    ...(offline ? ["--offline"] : []), "-p", "knegiswhisper", "--lib", "--features", "tauri-test",
    "--message-format", "json-render-diagnostics"], {
    cwd: root, windowsHide: true, encoding: "utf8", maxBuffer: 32 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
  const targets = output.split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line))
    .filter(row => row.reason === "compiler-artifact" && row.target.name === "knegiswhisper_lib"
      && row.profile.test && row.executable);
  if (targets.length !== 1) throw Error("No unique desktop test executable");
  return targets[0].executable;
}

export async function digest(file) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  return hash.digest("hex");
}

// Serve one bundled fixture in an empty shell.
// Never depend on a pre-existing server or expose arbitrary project files.
export async function listenerServer(id) {
  const { build } = requireDesktop("esbuild");
  const bundle = await build({
    ...(id === "shortcut"
      ? { entryPoints: [join(root, "tools/ci/shortcut-fixture.tsx")],
          nodePaths: [join(desktop, "node_modules")], jsx: "automatic", define: { "process.env.NODE_ENV": '"production"' } }
      : { stdin: { contents: 'export { onMeetingProgress } from "./src/lib/ipc.ts";', resolveDir: desktop } }),
    format: "esm", platform: "browser", target: "es2022", bundle: true, write: false,
  });
  const server = createServer((req, res) => {
    res.setHeader("Cache-Control", "no-store");
    if (req.url === "/src/lib/ipc.ts") {
      res.setHeader("Content-Type","text/javascript");
      return res.end(bundle.outputFiles[0].contents);
    }
    if (req.url === "/") {
      res.setHeader("Content-Type","text/html");
      return res.end("<!doctype html><title>Fixture</title>");
    }
    res.writeHead(404).end();
  });
  await new Promise((ok, fail) => server.once("error", fail).listen(0, "127.0.0.1", ok));
  return { url: `http://127.0.0.1:${server.address().port}/`, close: () => server.close() };
}

export function childEnvironment() {
  return Object.fromEntries(Object.entries(process.env)
    .filter(([name]) => !/^(?:KW_|WEBVIEW2_)/i.test(name)));
}

const SOURCE = /(?:apps\/desktop\/src-tauri\/src|crates\/[a-z-]+\/src)\/[\w/-]{1,140}\.rs:\d+:\d+/i;

// Do not upload process output. Extract only controlled words, numbers and
// source locations. In particular a panic can contain dictation, notes, account
// paths or provider replies.
//
// Every panic is listed, in the order printed. A test that relaunches itself
// prints its child's output inside its own "child failed" panic, so the first
// one is the parent's assertion and a later one is the cause (KNEG-701).
export function failureEvidence(result) {
  const output = ((result.stderr ?? "")+"\n"+(result.stdout ?? "")).replaceAll("\\","/");
  const panics = [];
  for (const text of output.split(/panicked at /).slice(1)) {
    const [header, ...message] = text.split("\n");
    const location = header.match(SOURCE)?.[0];
    const said = message.join("\n");
    // An operating system error as Rust prints one. Its message is left out.
    const os = said.match(/\bOs \{ code: (\d{1,10}), kind: ([A-Za-z]{1,40}),/);
    const panic = { reason: /^\s*assertion .*failed/.test(said) ? "assertion" : "panic",
      ...(location && { location }), ...(os && { osError:Number(os[1]), kind:os[2] }) };
    if (panics.length < 8 && !panics.some(seen => JSON.stringify(seen) === JSON.stringify(panic))) panics.push(panic);
  }
  const location = panics.find(panic => panic.location)?.location ?? output.match(SOURCE)?.[0];
  const reason = result.timedOut ? "timeout" : result.launchError ? "launch"
    : result.code === 0 && !result.ok ? "missing-test"
    : panics.some(panic => panic.reason === "assertion") ? "assertion" : panics.length ? "panic"
    : result.signal ? "signal" : "exit";
  return { reason, ...(location && { location }), ...(panics.length > 1 || panics[0]?.kind ? { panics } : {}),
    ...(result.signal && { signal:result.signal }) };
}

export function attempt() {
  const {GITHUB_RUN_ID: id, GITHUB_RUN_ATTEMPT: number} = process.env;
  return /^\d+$/.test(id) && /^\d+$/.test(number) ? {id,number} : undefined;
}

export async function runCase(executable, test, env, timeout = 90000) {
  const args = ["--ignored", "--exact", "--nocapture", "--test-threads=1", test];
  const started = Date.now();
  const child = spawn(executable, args, { cwd: join(desktop, "src-tauri"), windowsHide: true,
    stdio: ["ignore", "pipe", "pipe"], env, timeout });
  let stdout = "", stderr = "";
  child.stdout.on("data", data => { stdout += data; });
  child.stderr.on("data", data => { stderr += data; });
  const { code, signal, launchError } = await new Promise(resolve => {
    child.once("error", () => resolve({ code:null, launchError:true }));
    child.once("close", (code,signal) => resolve({ code,signal }));
  });
  const ok = code === 0 && stdout.includes("test result: ok. 1 passed; 0 failed; 0 ignored");
  return { ok, code, signal, launchError, timedOut:child.killed, stdout, stderr, ms: Date.now() - started };
}

const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();

async function run(options) {
  if (process.platform !== "win32") throw Error("Requires Windows and WebView2");
  const selected = options.speech ? { ...tests, ...speech } : tests;
  if (options.only && !Object.hasOwn(selected, options.only)) throw Error("Unknown or disabled check");
  const start = new Date().toISOString();
  const out = join(root, "target", "ci-evidence", "native", start.replaceAll(":", "-"));
  await mkdir(out, { recursive: true });
  const revision = git("rev-parse","HEAD");
  const dirty = Boolean(git("status","--porcelain"));
  const exe = desktopTestBinary(options.offline);
  const report = { revision, dirty, start, attempt:attempt(), os: release(), arch: process.arch, executable: basename(exe),
    sha256: await digest(exe), profile: "ci", installedApp: false,
    excluded: ["physical capture", "global shortcut", "real user destination", "public network", "installer"],
    tests: [] };
  const save = () => writeFile(join(out, "results.json"), JSON.stringify(report, null, 2)+"\n");
  console.log("Evidence:",relative(root, out));
  await save();
  for (const [id, name] of Object.entries(selected)) {
    if (options.only && options.only !== id) continue;
    const check = {name, ok:false, phase:"setup"};
    report.tests.push(check);
    await save();
    let site, profileRoot;
    try {
      profileRoot = await mkdtemp(join(out, "isolated-"));
      const env = childEnvironment();
      if (Object.hasOwn(tests,id)) {
        env.KW_AUTOMATION_PROFILE = join(profileRoot, "native-progress-profile");
        env.WEBVIEW2_USER_DATA_FOLDER = join(profileRoot, "webview");
      }
      if (id === "progress" || id === "shortcut") {
        site = await listenerServer(id);
        env.KW_PROGRESS_NATIVE_URL = site.url;
      }
      check.phase = "run";
      await save();
      const result = await runCase(exe, name, env, Object.hasOwn(speech,id) ? 300000 : 90000);
      console.log(result.ok ? "PASS" : "FAIL",id,result.ms,"ms");
      Object.assign(check, {ok:result.ok, exit:result.code, ms:result.ms});
      if (!result.ok) {
        process.exitCode = 1;
        check.failure = failureEvidence(result);
        console.error(check.failure);
      }
    } catch (error) {
      check.failure = {reason:check.phase};
      throw error;
    } finally {
      site?.close();
      await save();
      if (profileRoot) {
        if (dirname(resolve(profileRoot)) !== resolve(out) || !basename(profileRoot).startsWith("isolated-")) {
          throw Error("Unexpected profile location");
        }
        try {
          await rm(profileRoot, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
        } catch (error) {
          check.ok = false;
          check.cleanupFailed = true;
          await save();
          throw error;
        }
      }
    }
  }
  report.end = new Date().toISOString();
  report.sourceChanged = git("rev-parse","HEAD") !== revision || report.sha256 !== await digest(exe);
  report.dirty ||= Boolean(git("status","--porcelain"));
  await save();
  if (report.sourceChanged) throw Error("The revision or test executable changed during the run");
}

if (isEntryPoint(import.meta.url)) {
  const { values } = parseArgs({ options: {
    speech: { type: "boolean" }, offline: { type: "boolean" }, only: { type: "string" },
  } });
  await run(values);
}
