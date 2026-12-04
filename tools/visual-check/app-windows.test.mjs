import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { requireVisualSession } from "./app-windows.mjs";

test("native checks require the live launcher's data directory and port", async () => {
  const root = await mkdtemp(join(tmpdir(), "kw-native-visual-"));
  try {
    const logs = join(root, "data", "logs");
    await mkdir(logs, { recursive: true });
    const log = join(logs, "knegiswhisper.log");
    await writeFile(log, "");
    await assert.rejects(requireVisualSession(log, 9222));
    await writeFile(join(root, "visual-session.json"), JSON.stringify({ port: 9222, launcher: process.pid }));
    await requireVisualSession(log, 9222);
    await assert.rejects(requireVisualSession(log, 9223));
    const ordinary = join(root, "ordinary", "logs");
    await mkdir(ordinary, { recursive: true });
    await writeFile(join(ordinary, "knegiswhisper.log"), "");
    await assert.rejects(requireVisualSession(join(ordinary, "knegiswhisper.log"), 9222));
  } finally { await rm(root, { recursive: true, force: true }); }
});
