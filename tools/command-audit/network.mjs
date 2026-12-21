/** Complement Clippy's disallowed-methods for the Default trait. */
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { rustCode } from "./rust-code.mjs";

export function defaultClients(source) {
  const code = rustCode(source);
  const clients = new Set(["Client", "ClientBuilder"]);
  for (const [, alias] of code.matchAll(/\b(?:Client|ClientBuilder)\s+as\s+(\w+)/g)) clients.add(alias);
  for (const [, alias] of code.matchAll(/\btype\s+(\w+)\s*=\s*(?:\w+\s*::\s*)*(?:Client|ClientBuilder)\s*;/g)) clients.add(alias);
  const client = "(?:\\w+\\s*::\\s*)*(?:" + [...clients].join("|") + ")\\b";
  const trait = "(?:\\w+\\s*::\\s*)*Default";
  const qualified = "<\\s*" + client + "(?:\\s+as\\s+" + trait + ")?\\s*>";
  const typed = "\\b" + client + "\\s*=\\s*" + trait;
  const call = new RegExp("(?:" + qualified + "|" + typed + "|\\b" + client + ")\\s*::\\s*default\\b", "g");
  return [...code.matchAll(call)].map(match => code.slice(0, match.index).split("\n").length);
}

// Read the explicit workspace list, including new tools and build scripts.
// Do not scan vendor trees, local worktrees or generated output.
export function scan(root) {
  const manifest = readFileSync(join(root, "Cargo.toml"), "utf8");
  const list = manifest.match(/^members\s*=\s*(\[[^\]]+\])/m)?.[1];
  if (!list) throw Error("Expected an explicit workspace member list");
  const members = JSON.parse(list.replace(/,\s*\]/, "]"));
  const errors = [];
  function visit(path) {
    for (const entry of readdirSync(join(root, path), { withFileTypes: true })) {
      const file = path + "/" + entry.name;
      if (entry.isDirectory() && !["target", "node_modules", ".git"].includes(entry.name)) visit(file);
      if (!entry.isFile() || !file.endsWith(".rs")) continue;
      for (const line of defaultClients(readFileSync(join(root, file), "utf8"))) {
        errors.push(file + ":" + line + " build HTTP clients in crates/network-policy instead of using Default");
      }
    }
  }
  for (const member of members) if (member !== "crates/network-policy") visit(member);
  return errors;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const errors = scan(fileURLToPath(new URL("../../", import.meta.url)));
  if (errors.length) {
    console.error(errors.join("\n"));
    process.exitCode = 1;
  }
}
