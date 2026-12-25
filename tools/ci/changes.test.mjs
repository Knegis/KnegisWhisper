import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { classifyChanges, selectedChecks, checkSummary } from "./changes.mjs";
import { AUDITS, toolTests } from "../release/contracts.mjs";

test("documentation only runs contracts", () => {
  assert.deepEqual(classifyChanges(["README.md", "docs/SECURITY.md"]), { frontend: false, windows: false, notices: false });
});
test("frontend inputs also compile the Windows desktop", () => {
  for (const path of ["apps/desktop/src/views/Notes.tsx", "apps/desktop/package-lock.json", "apps/desktop/vite.config.ts"]) {
    assert.deepEqual(classifyChanges([path]), { frontend: true, windows: true, notices: true });
  }
});
test("native security, platform and sidecar changes run Windows", () => {
  for (const path of ["crates/security/src/file_acl.rs", "crates/platform/src/keyhook.rs", "crates/sidecar/src/process.rs", "apps/desktop/src-tauri/tauri.conf.json"]) {
    assert.deepEqual(classifyChanges([path]), { frontend: false, windows: true, notices: true });
  }
});
test("shared build inputs and workflows run both", () => {
  for (const path of ["Cargo.lock", "Cargo.toml", "config/settings-keys.json", ".cargo/config.toml", ".github/workflows/ci.yml", "tools/ci/changes.mjs", "rust-toolchain.toml"]) {
    assert.deepEqual(classifyChanges([path]), { frontend: true, windows: true, notices: true });
  }
});

test("vendored dependency changes cannot bypass the Windows build", () => {
  for (const path of ["vendor/cpal/Cargo.toml", "vendor/cpal/build.rs", "vendor/cpal/src/host/wasapi/device.rs"]) {
    assert.deepEqual(classifyChanges([path]), { frontend: true, windows: true, notices: true });
  }
});

test("standalone license and notice inputs run notices without a desktop build", () => {
  for (const path of ["NOTICE", "LICENSE", "LICENSE.txt", "COPYING", ".gitattributes"]) {
    assert.deepEqual(classifyChanges([path]), { frontend: false, windows: false, notices: true });
  }
});

test("bundled notices, fonts and generator inputs cannot bypass freshness", () => {
  for (const path of ["apps/desktop/src-tauri/resources/THIRD_PARTY_NOTICES.txt",
    "apps/desktop/src/fonts/OFL-Geist.txt", "tools/licenses/frontend.mjs", "tools/licenses/assets/sources.json"]) {
    assert.equal(classifyChanges([path]).notices, true);
  }
});

test("CI wires notices selection into the Windows job and preserves manual runs", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  assert.match(workflow, /notices: \$\{\{ steps\.paths\.outputs\.notices \}\}/);
  const job = workflow.replaceAll("\r", "").split("\n  notices:\n")[1];
  assert.ok(job, "notices job exists");
  assert.match(job, /needs: \[changes, contracts\]/);
  assert.match(job, /if: github\.event_name == 'workflow_dispatch' \|\| needs\.changes\.outputs\.notices == 'true'/);
});

test("selected rules explain how to reproduce a coverage failure from the root", () => {
  const cases = [
    [[".github/pull_request_template.md", "docs/ARCHITECTURE.md"], ["Repository contracts", "IPC parity"]],
    [["crates/meeting-core/src/lib.rs"], ["Crate boundaries", "Format", "Clippy", "Workspace tests", "Desktop IPC", "Native WebViews"]],
    [["apps/desktop/src-tauri/src/lib.rs"], ["Desktop IPC", "Screenshot paste", "Local performance"]],
    [["apps/desktop/eslint.config.mjs"], ["React hooks", "TypeScript", "Frontend tests", "Bundled notices"]],
    [["apps/desktop/src/lib/ipc.ts", "config/integration-manifest.json"], ["IPC parity", "Desktop IPC", "React hooks"]],
  ];
  for (const [paths, expected] of cases) {
    const selection = classifyChanges(paths);
    const checks = new Map(selectedChecks(selection));
    const summary = checkSummary(selection);
    for (const name of expected) {
      assert.ok(checks.has(name), paths + " must run " + name);
      assert.ok(summary.includes("`" + checks.get(name) + "`"), "Missing reproduction for " + name);
    }
    if (!selection.frontend) assert.equal(checks.has("React hooks"), false);
    if (!selection.windows) assert.equal(checks.has("Clippy"), false);
  }
  assert.deepEqual(classifyChanges(cases[0][0]), {frontend:false,windows:false,notices:false});
});

// Exercise the actual workflow so a green classifier cannot hide a removed step.
function missingRules(yaml) {
  const commands = [
    ["contracts", "node tools/release/contracts.mjs", "Repository contracts"],
    ["frontend", "npm run lint:hooks", "React hooks"],
    ["frontend", "npm run typecheck", "TypeScript"],
    ["frontend", "npm test", "Frontend tests"],
    ["rust", "cargo fmt --all --check", "Format"],
    ["rust", "cargo clippy --profile ci --workspace --all-targets -- -D warnings", "Clippy"],
    ["rust", "node tools/ci/rust-edges.mjs", "Crate boundaries"],
    ["rust", "cargo test --profile ci --locked --workspace --no-fail-fast", "Workspace tests"],
    ["rust", "cargo clippy -p knegiswhisper --lib --tests --features tauri-test --profile ci --locked -- -D warnings", "Desktop IPC lint"],
    ["rust", "cargo test --profile ci -p knegiswhisper --lib --features tauri-test", "Desktop IPC"],
    ["rust", "node tools/ci/native-windows.mjs", "Native WebViews"],
    ["rust", "node tools/ci/performance.mjs --samples 11 --runner windows-ci --baselines tools/ci/performance-baselines", "Local performance"],
  ];
  const repro = new Map(selectedChecks(classifyChanges(["Cargo.toml"])));
  const jobs = yaml.replaceAll("\r", "").split(/^  ([\w-]+):\n/gm);
  return commands.flatMap(([job, command, name]) => {
    const section = jobs[jobs.indexOf(job) + 1] ?? "";
    return section.split("\n").some(line => line.trim() === "run: " + command)
      ? [] : [name + " missing from " + job + ". Run " + repro.get(name)];
  });
}

test("actual jobs enforce the selected rules and explain a deliberately deleted gate", () => {
  const yaml = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  assert.deepEqual(missingRules(yaml), []);
  const broken = yaml.replace("run: npm run lint:hooks", "run: echo skipped")
    .replace("run: node tools/ci/rust-edges.mjs", "run: echo skipped");
  assert.deepEqual(missingRules(broken), [
    "React hooks missing from frontend. Run npm --prefix apps/desktop run lint:hooks",
    "Crate boundaries missing from rust. Run node tools/ci/rust-edges.mjs",
  ]);
  assert.match(yaml, /needs\.changes\.outputs\.frontend == 'true'/);
  assert.match(yaml, /needs\.changes\.outputs\.windows == 'true'/);
  assert.match(yaml, /workflow_dispatch' && '\["windows-latest","macos-latest","ubuntu-latest"\]' \|\| '\["windows-latest"\]'/);
});

// KNEG-704: two audits were in the release's list and missing from CI's.
test("the shared contract list holds every audit and every tool test", () => {
  const audits = AUDITS.map(args => args.join(" "));
  for (const audit of ["tools/command-audit/generate.mjs --check", "tools/command-audit/network.mjs",
    "tools/integration-audit/verify-parity.mjs", "tools/settings-audit/scan.mjs"]) {
    assert.ok(audits.includes(audit), audit);
  }
  const tests = toolTests();
  for (const file of ["tools/ci/changes.test.mjs", "tools/visual-check/cdp.test.mjs", "tools/licenses/frontend.test.mjs"]) {
    assert.ok(tests.includes(file), file);
  }
});
