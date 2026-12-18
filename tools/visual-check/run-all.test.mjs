/** Covers the fixture manifest and command contract without starting a browser or server. */
import test from "node:test";
import assert from "node:assert/strict";
import { readFile, readdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CHECKS, NOT_RUN, claimOutput, parseRunArgs, runAllUsage, summarize } from "./run-all.mjs";

test("A retry preserves failed and interrupted attempts even at an explicit output path", async t => {
  const parent = await mkdtemp(join(tmpdir(), "kw-browser-"));
  t.after(() => rm(parent, {recursive:true,force:true}));
  const first = await claimOutput(parent, "same");
  await writeFile(join(first,"summary.json"), "failure");
  const second = await claimOutput(parent,"same");
  const third = await claimOutput(parent,"same");
  assert.equal(new Set([first,second,third]).size,3);
  assert.equal(await readFile(join(first,"summary.json"),"utf8"),"failure");
  assert.deepEqual(JSON.parse(await readFile(join(second,"started.json"),"utf8")), {stamp:"same"});
});

test("every script is classified once", async () => {
  const files = (await readdir(new URL("./", import.meta.url)))
    .filter(file => file.endsWith(".mjs") && !file.endsWith(".test.mjs"));
  const checks = CHECKS.map(check => `${check.name}.mjs`);
  const excluded = Object.keys(NOT_RUN);
  for (const file of checks) {
    assert.equal(checks.filter(name => name === file).length, 1,
      `${file} is repeated: add it to CHECKS or NOT_RUN in run-all.mjs exactly once`);
    assert.ok(!excluded.includes(file),
      `${file} is in both lists: add it to CHECKS or NOT_RUN in run-all.mjs exactly once`);
  }
  const classified = [...checks, ...excluded];
  for (const file of new Set([...files, ...classified])) {
    assert.equal(files.includes(file), classified.includes(file),
      `${file}: add it to CHECKS or NOT_RUN in run-all.mjs (or remove its stale entry)`);
  }
});

test("shared flags and positional arguments keep each check's contract", () => {
  const ctx = { url: "http://127.0.0.1:5183/", out: "target/check", port: 9240 };
  const positional = ["known-voices", "floating-windows", "screen-sweep"];
  for (const check of CHECKS.filter(check => !positional.includes(check.name))) {
    assert.deepEqual(check.args(ctx), ["--url", ctx.url, "--out", ctx.out, "--port", "9240"], check.name);
  }
  for (const name of ["known-voices", "floating-windows"]) {
    assert.deepEqual(CHECKS.find(check => check.name === name).args(ctx), [ctx.url, ctx.out]);
  }
  const sweep = CHECKS.find(check => check.name === "screen-sweep");
  assert.deepEqual(sweep.args(ctx), [ctx.url, ctx.out, "1280", "800", "light",
    process.env.KW_VISUAL_REDUCED_MOTION === "1" ? "reduce" : "no-preference", "9240"]);
  assert.equal(sweep.note, "judges nothing: a line per screen and a contact sheet to read; it fails only when a screen cannot be reached");
});

test("runner defaults and options parse without I/O", () => {
  assert.deepEqual(parseRunArgs([]), {
    url: null, out: null, only: null, port: null, timeout: 600, list: false, help: false,
  });
  assert.deepEqual(parseRunArgs([
    "--url", "http://127.0.0.1:5183/", "--out", "target/run", "--only", "trash,chip-menus",
    "--port", "9240", "--timeout", "1.5", "--list", "--help",
  ]), {
    url: "http://127.0.0.1:5183/", out: "target/run", only: ["trash", "chip-menus"],
    port: 9240, timeout: 1.5, list: true, help: true,
  });
  assert.match(runAllUsage(), /Usage: node tools\/visual-check\/run-all.mjs/);
});

test("invalid runner options fail with plain messages", () => {
  assert.throws(() => parseRunArgs(["--bogus"]), /Unknown option: --bogus/);
  for (const flag of ["--url", "--out", "--only", "--port", "--timeout"]) {
    assert.throws(() => parseRunArgs([flag]), { message: `${flag} requires a value` });
    assert.throws(() => parseRunArgs([flag, "--list"]), { message: `${flag} requires a value` });
  }
  for (const flag of ["--port", "--timeout"]) {
    for (const value of ["0", "-1", "NaN", "Infinity", "text", "", " "]) {
      assert.throws(() => parseRunArgs([flag, value]), { message: `${flag} requires a positive number` });
    }
  }
  for (const value of ["", " ", ",", "trash,"]) {
    assert.throws(() => parseRunArgs(["--only", value]), /--only requires a non-empty list/);
  }
  assert.throws(() => parseRunArgs(["--only", "trash,missing-check"]), /Unknown check in --only: missing-check/);
});

test("summary counts passes and names failures including timeouts", () => {
  const passed = { name: "trash", exitCode: 0, seconds: 1, timedOut: false };
  assert.deepEqual(summarize([passed]), { lines: ["1 checks: 1 passed"], exitCode: 0 });
  assert.deepEqual(summarize([passed, { name: "chip-menus", exitCode: 1, seconds: 2, timedOut: false }]), {
    lines: ["2 checks: 1 passed, 1 failed (chip-menus)"], exitCode: 1,
  });
  assert.deepEqual(summarize([{ ...passed, exitCode: null, timedOut: true }]), {
    lines: ["1 checks: 0 passed, 1 failed (trash)"], exitCode: 1,
  });
  assert.equal(summarize([{ ...passed, timedOut: true }]).exitCode, 1);
  assert.equal(summarize([{ ...passed, exitCode: null }]).exitCode, 1);
});

test("checks run in alphabetical order", () => {
  const names = CHECKS.map(check => check.name);
  assert.deepEqual(names, [...names].sort());
});
