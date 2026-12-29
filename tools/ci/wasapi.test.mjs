import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { rustCode } from "../command-audit/rust-code.mjs";

// Cargo excludes vendored CPAL from the workspace's undocumented_unsafe_blocks
// lint. Check the endpoint ID method we added, leaving upstream code alone.
test("the WASAPI Device::id patch documents each unsafe block", () => {
  const path = new URL("../../vendor/cpal/src/host/wasapi/device.rs", import.meta.url);
  const source = readFileSync(path, "utf8");
  const method = /^( +)pub fn id\(&self\)[^{]*\{[\s\S]*?^\1\}/m.exec(rustCode(source));
  assert.ok(method, "expected the KNEG-733 Device::id patch");
  for (const block of method[0].matchAll(/\bunsafe\s*\{/g)) {
    const before = source.slice(method.index, method.index + block.index);
    assert.match(before, /\/\/ SAFETY: [^\n]+(?:\r?\n[ \t]*\/\/[^\n]+)*\s*$/,
      "explain the COM allocation lifetime immediately above unsafe");
  }
});
