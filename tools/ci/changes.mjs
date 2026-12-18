import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { isEntryPoint } from "./entry.mjs";

export function classifyChanges(paths) {
  const shared = paths.filter(p => !/^\.github\/pull_request_template\.md$/i.test(p)).some(p => /^(?:config|tools|scripts|vendor|\.github|\.cargo)\//.test(p)
    || /^(?:Cargo\.(?:toml|lock)|rust-toolchain(?:\.toml)?|rustfmt\.toml|clippy\.toml|package(?:-lock)?\.json)$/.test(p));
  const frontend = shared || paths.some(p => p.startsWith("apps/desktop/") && !p.startsWith("apps/desktop/src-tauri/"));
  const windows = shared || frontend || paths.some(p => p.startsWith("crates/") || p.startsWith("apps/desktop/src-tauri/") || p.endsWith(".rs"));
  const notices = windows || paths.some(p => /^(?:NOTICE|LICENSE(?:\..*)?|COPYING(?:\..*)?|\.gitattributes)$/.test(p));
  return { frontend, windows, notices };
}

// The PR summary doubles as a local reproduction guide. Keep every command
// runnable from the repository root, even for steps in apps/desktop.
export function selectedChecks({ frontend, windows, notices }) {
  const checks = [
    ["Repository contracts", "node tools/release/contracts.mjs"],
    ["IPC parity", "node tools/integration-audit/verify-parity.mjs"],
  ];
  if (frontend || windows || notices) checks.push(["Frontend install", "npm --prefix apps/desktop ci"]);
  if (frontend) checks.push(
    ["React hooks", "npm --prefix apps/desktop run lint:hooks"],
    ["TypeScript", "npm --prefix apps/desktop run typecheck"],
    ["Frontend tests", "npm --prefix apps/desktop test"],
  );
  if (windows || notices) checks.push(["Built assets", "npm --prefix apps/desktop run build"]);
  if (windows) checks.push(
    ["Crate boundaries", "node tools/ci/rust-edges.mjs"],
    ["Format", "cargo fmt --all --check"],
    ["Clippy", "cargo clippy --profile ci --workspace --all-targets -- -D warnings"],
    ["Workspace tests", "cargo test --profile ci --locked --workspace --no-fail-fast"],
    ["Desktop IPC lint", "cargo clippy -p knegiswhisper --lib --tests --features tauri-test --profile ci --locked -- -D warnings"],
    ["Desktop IPC", "cargo test --profile ci -p knegiswhisper --lib --features tauri-test"],
    ["Screenshot paste", "cargo test --profile ci -p kw-platform --test screenshot_clipboard -- --ignored"],
    ["Native WebViews", "node tools/ci/native-windows.mjs"],
    ["Local performance", "node tools/ci/performance.mjs --samples 11 --runner local --baselines tools/ci/performance-baselines"],
  );
  if (notices) checks.push(["Bundled notices", "python tools/licenses/generate.py --check"]);
  return checks;
}

export function checkSummary(selection) {
  return ["### Selected checks", "Run from the repository root using the Windows toolchain for desktop checks.", "",
    ...selectedChecks(selection).map(([rule, command]) => "- " + rule + " · `" + command + "`"), ""].join("\n");
}

if (isEntryPoint(import.meta.url)) {
  const { KW_BASE_SHA: base, KW_HEAD_SHA: head, GITHUB_OUTPUT: output } = process.env;
  if (!base || !head || !output) throw new Error("Base, head and output are required");
  if (![base, head].every(sha => /^[a-f0-9]{40}$/.test(sha))) throw new Error("Expected commit SHAs");
  const paths = execFileSync("git", ["diff", "--no-renames", "--name-only", "-z", `${base}...${head}`], { encoding: "utf8" }).split("\0").filter(Boolean);
  const result = classifyChanges(paths);
  for (const [key, value] of Object.entries(result)) appendFileSync(output, `${key}=${value}\n`);
  const summary = checkSummary(result);
  console.log(summary);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
}
