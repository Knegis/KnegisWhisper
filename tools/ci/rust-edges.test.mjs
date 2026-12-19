import test from "node:test";
import { existsSync, readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { violations } from "./rust-edges.mjs";

const shell = "knegiswhisper";
const meeting = "kw-meeting-core";
const storage = "kw-storage";
const rules = {
  [shell]: { normal: [meeting, storage, "tauri"], build: ["tauri-build"], dev: ["sqlx"] },
  [meeting]: {},
  [storage]: { normal: ["sqlx"] },
};
const fixture = (...extra) => ({
  workspace_members: ["desktop", "meetings", "data"],
  packages: [
    { id: "desktop", name: shell, dependencies: [
      { name: meeting, path: "../meeting", kind: null }, { name: storage },
      { name: "tauri" }, { name: "tauri-build", kind: "build" }, { name: "sqlx", kind: "dev" },
    ] },
    { id: "meetings", name: meeting, dependencies: [{ name: "serde" }, ...extra] },
    { id: "data", name: storage, dependencies: [{ name: "sqlx" }] },
  ],
});

test("desktop composition and test-only database access are permitted", () => {
  assert.deepEqual(violations(fixture(), rules), []);
});
test("target-specific, optional, renamed and out-of-workspace path dependencies count", () => {
  const errors = violations(fixture(
    { name: storage, rename: "cache", optional: true, target: "cfg(windows)" },
    { name: "helper", path: "../helper" },
  ), rules);
  assert.equal(errors.length, 2);
  assert.match(errors[1], /kw-meeting-core -> kw-storage .*cfg\(windows\).*direct dependency/);
  assert.match(errors[0], /kw-meeting-core -> helper .*allowlist/);
});
test("domain crates cannot use Tauri even through build scripts or a new allowlist entry", () => {
  const edges = { ...rules, [meeting]: { build: ["tauri-build"] } };
  const errors = violations(fixture({ name: "tauri-build", kind: "build" }, { name: "tauri-plugin-x" }), edges);
  assert.equal(errors.length, 2);
  for (const error of errors) assert.match(error, /kw-meeting-core -> tauri-.*desktop-only/);
});
test("neither dev nor build exceptions grant production access", () => {
  const graph = fixture();
  graph.packages[0].dependencies.push({ name: "sqlx" }, { name: "tauri-build" });
  const errors = violations(graph, rules);
  assert.equal(errors.length, 2);
  assert.match(errors[0], /knegiswhisper -> sqlx .*direct SQL access.*normal/);
  assert.match(errors[1], /knegiswhisper -> tauri-build .*normal/);
});
test("missing metadata, a new layer or stale entries cannot silently pass", () => {
  assert.throws(() => violations({ workspace_members: [], packages: [] }, rules), /Missing/);
  const graph = fixture();
  graph.packages[1].name = "new-crate";
  const errors = violations(graph, rules).join("\n");
  assert.match(errors, /new-crate has no declared layer/);
  assert.match(errors, /kw-meeting-core is no longer a workspace member/);
});

test("ownership map and workflow traces still link to their source files", () => {
  const overview = new URL("../../docs/ARCHITECTURE.md", import.meta.url);
  const links = [...readFileSync(overview, "utf8").matchAll(/\]\(([^)#\s]+)(?:#[^)]*)?\)/g)]
    .map(match => match[1]).filter(href => !href.includes("://"));
  for (const href of links) {
    assert.ok(existsSync(new URL(href, overview)), "Missing architecture target " + href +
      ". Check docs/ARCHITECTURE.md and run node --test tools/ci/rust-edges.test.mjs");
  }
  assert.ok(links.some(link => link.endsWith("/dictation.rs")));
  assert.ok(links.some(link => link.endsWith("/meeting/finish.rs")));
});
