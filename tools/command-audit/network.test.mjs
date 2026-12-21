import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { defaultClients, scan } from "./network.mjs";

test("rejects qualified, imported, aliased and explicit trait defaults", () => {
  for (const source of [
    "reqwest::Client::default()", "ClientBuilder :: default  ( )",
    "use reqwest::{Client as Http}; Http::default()",
    "type Builder = reqwest::ClientBuilder; Builder::default()",
    "<reqwest::Client as std::default::Default>::default()",
    "let http: reqwest::Client = Default::default()",
    "fallback.unwrap_or_else(reqwest::Client::default)",
    "let construct = <ClientBuilder as Default>::default;",
    "Client /* x */ ::\n default()",
  ]) assert.deepEqual(defaultClients("\n" + source), [2], source);
});

test("comments, strings and unrelated types do not count, lifetimes do not hide code", () => {
  assert.deepEqual(defaultClients([
    "// Client::default()",
    "/* /* */ Client::default() */",
    'let s = r###" " // Client::default() "###;',
    'let s = "Client::default()";',
    "DatabaseClient::default();",
    "fn f<'a>(s: &'a str) { reqwest::Client::default(); }",
  ].join("\n")), [6]);
});

test("scans manifest members including build scripts and permits the network boundary", t => {
  const root = mkdtempSync(join(tmpdir(), "kw-network-contract-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, "Cargo.toml"), '[workspace]\nmembers = ["crates/network-policy", "new",]\n');
  for (const dir of ["crates/network-policy", "new/src", "new/target", "outside"]) {
    mkdirSync(join(root, dir), { recursive: true });
  }
  for (const name of ["crates/network-policy/lib.rs", "new/target/generated.rs", "outside/lib.rs"]) {
    writeFileSync(join(root, name), "reqwest::Client::default()");
  }
  assert.deepEqual(scan(root), []);
  writeFileSync(join(root, "new/build.rs"), "\nreqwest::Client::default()");
  writeFileSync(join(root, "new/src/lib.rs"), "use reqwest::ClientBuilder as Builder;\nBuilder::default()");
  assert.deepEqual(scan(root).map(item => item.split(" ")[0]).sort(), ["new/build.rs:2", "new/src/lib.rs:2"]);
});
