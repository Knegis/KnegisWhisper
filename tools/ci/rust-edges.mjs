// Compare declared edges, including optional and target-specific entries. A
// resolved graph for the host would miss both. Never import or execute a crate.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { isEntryPoint } from "./entry.mjs";

const allowed = JSON.parse(readFileSync(new URL("./rust-edges.json", import.meta.url), "utf8"));

export function violations(metadata, rules = allowed) {
  const members = new Set(metadata.workspace_members);
  const crates = metadata.packages.filter(pkg => members.has(pkg.id));
  if (!members.size || members.size !== crates.length) {
    throw new Error("Missing Cargo workspace metadata");
  }
  const names = new Set(crates.map(pkg => pkg.name));
  const failures = [];
  for (const { name, dependencies } of crates) {
    if (!Object.hasOwn(rules, name)) failures.push(`${name} has no declared layer in rust-edges.json`);
    for (const dep of dependencies) {
      // Cargo uses the package name in name even for renamed imports.
      const kind = dep.kind ?? "normal";
      const desktop = /^tauri(?:-|$)/.test(dep.name);
      const database = /^sqlx(?:-|$)/.test(dep.name);
      if (!dep.path && !names.has(dep.name) && !desktop && !database) continue;
      const edge = `${name} -> ${dep.name} (${kind}${dep.target ? ", " + dep.target : ""})`;
      if (desktop && name !== "knegiswhisper") {
        failures.push(`${edge} violates the desktop-only Tauri boundary`);
      } else if (!rules[name]?.[kind]?.includes(dep.name)) {
        const rule = database ? "direct SQL access" : "direct dependency";
        failures.push(`${edge} violates the ${rule} allowlist for ${kind} dependencies`);
      }
    }
  }
  for (const name of Object.keys(rules)) {
    if (!names.has(name)) failures.push(`${name} is no longer a workspace member. Remove its layer rule.`);
  }
  return failures.sort();
}

if (isEntryPoint(import.meta.url)) {
  const metadata = JSON.parse(execFileSync("cargo", [
    "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1",
  ], { cwd: new URL("../../", import.meta.url), encoding: "utf8", maxBuffer: 8 * 1024 * 1024 }));
  const failures = violations(metadata);
  if (failures.length) {
    console.error(failures.join("\n"));
    console.error("Reproduce with node tools/ci/rust-edges.mjs");
    console.error("See docs/ARCHITECTURE.md for the responsibilities of each layer.");
    process.exitCode = 1;
  } else {
    console.log(`Dependency boundaries passed for ${metadata.workspace_members.length} Rust crates`);
  }
}
