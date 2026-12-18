// Repeatable workflow evidence, separate from the complete workspace test run.
// Never infer a pass from Cargo's zero exit status when a filter matched nothing.
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { release } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { isEntryPoint } from "./entry.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
export const inventory = JSON.parse(readFileSync(new URL("./workflows.json", import.meta.url), "utf8"));

const notes = ["-p", "kw-notes-core"];
const suites = {
  desktop: ["-p", "knegiswhisper", "--lib", "--features", "tauri-test"],
  app: ["-p", "kw-app-core", "--lib"],
  notes: [...notes, "--lib"],
  restart: [...notes, "--test", "restart"],
  activity: [...notes, "--test", "activity"],
  correction: [...notes, "--test", "correction"],
  upgrades: [...notes, "--test", "upgrades"],
  windows: [...notes, "--lib"],
  station: ["-p", "kw-platform", "--test", "screenshot_clipboard"],
};
const windowsOnly = new Set(["station", "windows"]);

export function plan(layer, selected, platform = process.platform) {
  if (!["rust", "browser", "all"].includes(layer)) throw new Error("Choose --layer rust, browser or all");
  const rows = inventory.filter(row => !selected || row.id === selected);
  if (!rows.length) throw new Error("No matching workflow");
  const tests = [];
  for (const { id, checks } of rows) {
    for (const [suite, names] of Object.entries(checks)) {
      if (suite !== "browser" && !Object.hasOwn(suites, suite)) throw new Error("Unknown suite " + suite);
      for (const name of names) {
        if (layer !== "all" && ((suite === "browser") !== (layer === "browser"))) continue;
        const excluded = windowsOnly.has(suite) && platform !== "win32";
        tests.push({ id, suite, name, status: excluded ? "requires Windows" : "pending" });
      }
    }
  }
  if (!tests.some(t => t.status === "pending")) throw new Error("No checks for this workflow and layer");
  return tests;
}

export function cargoResult(output, name) {
  for (const line of output.split(/\r?\n/)) {
    if (line === `test ${name} ... ok`) return "passed";
    if (line.startsWith(`test ${name} ... ignored`)) return "ignored";
    if (line === `test ${name} ... FAILED`) return "failed";
  }
  return "missing";
}

const git = (...args) => execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();

async function run(values) {
  const tests = plan(values.layer, values.only);
  const started = new Date().toISOString();
  const dir = join(root, "target", "ci-evidence", "workflows", started.replaceAll(":", "-"));
  const report = {
    started, revision: git("rev-parse", "HEAD"), dirty: Boolean(git("status", "--porcelain")),
    platform: process.platform, arch: process.arch, os: release(), layer: values.layer,
    invocations: [], tests,
  };
  mkdirSync(dir, { recursive: true });
  const save = () => writeFileSync(join(dir, "results.json"), JSON.stringify(report, null, 2)+"\n");
  console.log("Evidence:", dir);
  save();
  let failed = false;
  for (const [suite, target] of Object.entries(suites)) {
    const group = tests.filter(t => t.suite === suite && t.status === "pending");
    if (!group.length) continue;
    const args = ["test", "--profile", "ci", "--locked", "--color", "never",
      ...(values.offline ? ["--offline"] : []), ...target, "--", "--exact",
      ...(suite === "station" ? ["--ignored"] : []), ...group.map(t => t.name)];
    const { error, status, stdout, stderr } = spawnSync("cargo", args,
      { cwd: root, encoding: "utf8", windowsHide: true, maxBuffer: 8 * 1024 * 1024 });
    report.invocations.push({ suite, command: ["cargo", ...args], status });
    for (const test of group) test.status = cargoResult(stdout || "", test.name);
    if (error || status !== 0 || group.some(test => test.status !== "passed")) {
      console.error("Reproduce:", "cargo", args.join(" "));
      console.error(error?.message ?? "", stderr ?? "", stdout ?? "");
      failed = true;
    }
    console.log(`${suite} ${group.filter(t => t.status === "passed").length}/${group.length}`);
    save();
  }
  const browser = tests.filter(t => t.suite === "browser");
  if (browser.length) {
    const { parseRunArgs, runAll } = await import("../visual-check/run-all.mjs");
    const args = ["--only", browser.map(t => t.name).join(","), "--out", join(dir, "browser")];
    const { rows } = await runAll(parseRunArgs(args));
    report.invocations.push({ suite: "browser", checks: rows });
    for (const test of browser) {
      const row = rows.find(row => row.name === test.name);
      test.status = !row ? "missing" : row.exitCode === 0 && !row.timedOut ? "passed" : "failed";
    }
  }
  for (const {id, label} of inventory) {
    const checks = tests.filter(t => t.id === id);
    if (checks.length === 0) continue;
    const passed = checks.filter(t => t.status === "passed").length;
    console.log(`${passed}/${checks.length} ${label}`);
    for (const t of checks.filter(t => t.status !== "passed")) {
      console.log(" ",t.status,t.suite,t.name);
      if (t.status !== "requires Windows") failed = true;
    }
  }
  report.finished = new Date().toISOString();
  report.sourceChanged = git("rev-parse","HEAD") !== report.revision;
  report.dirty ||= Boolean(git("status", "--porcelain"));
  if (report.sourceChanged) {
    console.error("Revision changed during the workflow checks. Rerun on a single revision.");
    failed = true;
  }
  report.result = failed ? "failed" : tests.some(t => t.status !== "passed") ? "partial" : "passed";
  save();
  if (failed) process.exitCode = 1;
}

if (isEntryPoint(import.meta.url)) {
  const { values } = parseArgs({ options: {
    layer: { type: "string", default: "rust" }, only: { type: "string" },
    offline: { type: "boolean" }, list: { type: "boolean" },
  } });
  if (values.list) {
    for (const row of inventory) console.log(row.id, row.label, row.boundaries);
  } else {
    await run(values);
  }
}
