/**
 * The repository contracts: every check that needs neither a toolchain nor
 * installed packages. Pull requests, the frontend's pretest and the release all
 * run this one list. CI used to keep its own copy, and two checks were missing
 * from it (KNEG-704).
 */
import { spawnSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { isEntryPoint } from "../ci/entry.mjs";

const ROOT = fileURLToPath(new URL("../../", import.meta.url));

/** Every tool test, found rather than listed so that a new one cannot be left out. */
export function toolTests(root = ROOT) {
  return readdirSync(root + "/tools", { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".test.mjs"))
    .map((entry) => `${entry.parentPath}/${entry.name}`.replaceAll("\\", "/"))
    .map((file) => file.slice(file.lastIndexOf("/tools/") + 1))
    .sort();
}

/** The checks on the repository itself, as arguments to `node`. */
export const AUDITS = [
  ["tools/integration-audit/verify-parity.mjs"],
  // A setting the Rust side reads and nothing shipped can change.
  ["tools/settings-audit/scan.mjs"],
  // Two crates producing a same-named binary, which cargo lets silently overwrite.
  ["tools/integration-audit/verify-binaries.mjs"],
  // A command that takes a path must check its dialog grant (KNEG-80, KNEG-151).
  ["tools/command-audit/scan.mjs"],
  // The typed frontend wrappers match the Rust commands.
  ["tools/command-audit/generate.mjs", "--check"],
  // No HTTP client outside the network boundary (KNEG-609).
  ["tools/command-audit/network.mjs"],
  ["tools/domain-scanner/scan.mjs"],
  // Derived files. A stale one means Rust and TypeScript disagree about a provider.
  ["tools/integration-audit/generate-provider-registry.mjs", "--check"],
  ["tools/integration-audit/generate-ts-types.mjs", "--check"],
  // A Cargo feature nothing enables is a test nothing runs (KNEG-147).
  ["tools/feature-audit/scan.mjs"],
  // A window in no capability receives no event, and says nothing (KNEG-168).
  ["tools/capability-audit/scan.mjs"],
];

if (isEntryPoint(import.meta.url)) {
  for (const args of [...AUDITS, ["--test", ...toolTests()]]) {
    const result = spawnSync(process.execPath, args, { stdio: "inherit", cwd: ROOT });
    if (result.error) throw result.error;
    if (result.status !== 0) {
      console.error("Reproduce with node " + args.join(" "));
      process.exit(result.status ?? 1);
    }
  }
  // The baseline comes from an OpenWhispr checkout that CI does not have, so it
  // cannot be regenerated here. Assert that it is still the pinned one.
  const manifest = JSON.parse(readFileSync(ROOT + "config/integration-manifest.json", "utf8"));
  const baseline = JSON.parse(readFileSync(ROOT + "config/upstream-integration-baseline.json", "utf8"));
  if (manifest.baseline.commit !== baseline.provenance.commit) throw new Error("Baseline provenance mismatch");
}
