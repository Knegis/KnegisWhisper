/**
 * Tests for the sidecar pin measurer's download (KNEG-413).
 *
 * This tool had no tests: importing it ran the CLI, so nothing could reach a
 * function without starting a measurement. The retry that the 2026-10-05
 * failure called for is tested here against a local server that drops its
 * connections, the same way `tools/model-pin/pin.test.mjs` tests its own.
 *
 * Run: node --test tools/sidecar-pin/pin.test.mjs
 */

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { spawnSync } from "node:child_process";
import { deflateRawSync, gzipSync } from "node:zlib";
import { download, TarIndex, tarGzEntries, tarCommandEntries, zipEntries } from "./pin.mjs";
import {
  body,
  bytesOf,
  dropBeforeHeaders,
  dropMidBody,
  scriptedServer,
  status,
} from "../model-pin/test-server.mjs";

const BYTES = bytesOf(256 * 1024);
const DIGEST = createHash("sha256").update(BYTES).digest("hex");
const quick = { sleep: async () => {} };
const tempFor = (label) => join(tmpdir(), `sidecar-pin-${process.pid}-${label}`);

async function withServer(routes, run) {
  const server = await scriptedServer(routes);
  try {
    await run(server);
  } finally {
    await server.close();
  }
}

test("importing the tool runs nothing: the CLI waits for it to be the entry point", () => {
  // Reaching this line is the assertion. Before KNEG-413 the import above ran
  // the measuring CLI with no arguments, which exits the process.
  assert.equal(typeof download, "function");
});

test("download retries a connection closed before the headers, the 2026-10-05 failure", async () => {
  await withServer({ "/a.zip": [dropBeforeHeaders(), body(BYTES)] }, async (server) => {
    const measured = await download(server.url("/a.zip"), "pre-headers", quick);
    try {
      assert.equal(measured.sha256, DIGEST);
      assert.equal(measured.sizeBytes, BYTES.length);
      assert.equal(server.requests("/a.zip"), 2);
    } finally {
      await measured.cleanup();
    }
  });
});

test("download retries a body cut off halfway, and hashes only the whole one", async () => {
  await withServer({ "/a.zip": [dropMidBody(BYTES), body(BYTES)] }, async (server) => {
    const measured = await download(server.url("/a.zip"), "mid-body", quick);
    try {
      assert.equal(measured.sha256, DIGEST);
      assert.equal(measured.sizeBytes, BYTES.length);
    } finally {
      await measured.cleanup();
    }
  });
});

test("download does not retry a 404, throws rather than exiting, and leaves no file", async () => {
  await withServer({ "/a.zip": [status(404)] }, async (server) => {
    const error = await download(server.url("/a.zip"), "missing", quick).then(
      () => assert.fail("a 404 is not a download"),
      (e) => e
    );
    assert.equal(server.requests("/a.zip"), 1);
    assert.equal(error.status, 404);
    assert.equal(existsSync(tempFor("missing")), false);
  });
});

test("download gives up after three attempts and leaves no partial file", async () => {
  await withServer({ "/a.zip": [dropMidBody(BYTES)] }, async (server) => {
    await download(server.url("/a.zip"), "always-drops", quick).then(
      () => assert.fail("every attempt was cut off"),
      () => {}
    );
    assert.equal(server.requests("/a.zip"), 3);
    assert.equal(existsSync(tempFor("always-drops")), false);
  });
});

test("tar entries require a complete header, strict octal size and padded body", () => {
  const scan = (tar) => {
    const index = new TarIndex();
    index.write(tar);
    return index.finish();
  };
  const header = Buffer.alloc(512);
  header.write("tool");
  header.write("00000000002", 124);
  const block = Buffer.alloc(512);
  block.write("ok");
  assert.deepEqual(scan(Buffer.concat([header, block, Buffer.alloc(512)])),
    [{ name: "tool", size: 2 }]);
  assert.throws(() => scan(header), /truncated tar entry/);
  assert.throws(() => scan(header.subarray(0, 40)), /truncated tar header/);
  header.write("12q", 124);
  assert.throws(() => scan(header), /invalid tar entry size/);
});

test("ZIP and gzip measurement stream ordinary entries within the output budget", async () => {
  const dir = mkdtempSync(join(tmpdir(), "kw-pin-index-test-"));
  try {
    const data = Buffer.from("abc");
    const compressed = deflateRawSync(data);
    const name = Buffer.from("tool");
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50);
    local.writeUInt16LE(8, 8);
    local.writeUInt32LE(0x352441c2, 14);
    local.writeUInt32LE(compressed.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(name.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50);
    central.writeUInt16LE(8, 10);
    central.writeUInt32LE(0x352441c2, 16);
    central.writeUInt32LE(compressed.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(name.length, 28);
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50);
    end.writeUInt16LE(1, 8);
    end.writeUInt16LE(1, 10);
    end.writeUInt32LE(central.length + name.length, 12);
    end.writeUInt32LE(local.length + name.length + compressed.length, 16);
    const zip = join(dir, "fixture.zip");
    writeFileSync(zip, Buffer.concat([local, name, compressed, central, name, end]));
    const [entry] = await zipEntries(zip, 3);
    assert.equal(entry.size, 3);
    await assert.rejects(zipEntries(zip, 2), /ZIP output exceeds/);
    writeFileSync(zip, end);
    await assert.rejects(zipEntries(zip), /invalid or oversized ZIP central directory/);

    const tar = Buffer.alloc(1536);
    tar.write("tool");
    tar.write("00000000003", 124);
    data.copy(tar, 512);
    const gzip = join(dir, "fixture.tar.gz");
    writeFileSync(gzip, gzipSync(tar));
    assert.deepEqual(await tarGzEntries(gzip, tar.length), [{ name: "tool", size: 3 }]);
    await assert.rejects(tarGzEntries(gzip, tar.length - 1), /tar output exceeds/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

for (const command of ["xz", "bzip2"]) {
  test(command + " tar measurement streams through the same output limit", async (t) => {
    const tar = Buffer.alloc(1536);
    tar.write("tool");
    tar.write("00000000003", 124);
    tar.write("abc", 512);
    const encoded = spawnSync(command, ["--compress", "--stdout"], { input: tar });
    if (encoded.error?.code === "ENOENT") return t.skip(command + " is unavailable");
    assert.equal(encoded.status, 0);
    const root = mkdtempSync(join(tmpdir(), "kw-pin-codec-test-"));
    try {
      const path = join(root, "fixture.tar." + (command === "xz" ? "xz" : "bz2"));
      writeFileSync(path, encoded.stdout);
      assert.deepEqual(await tarCommandEntries(path, command, tar.length), [{ name: "tool", size: 3 }]);
      await assert.rejects(tarCommandEntries(path, command, tar.length - 1), /tar output exceeds/);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}
