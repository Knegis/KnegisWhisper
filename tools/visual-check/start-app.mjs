/** Launch a fresh native visual-check profile without changing the caller's environment. */
import { spawn } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const port = Number(process.argv[2] ?? 9222);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Expected a debugger port between 1 and 65535.");
const desktop = fileURLToPath(new URL("../../apps/desktop/", import.meta.url));
const root = await mkdtemp(join(tmpdir(), "kw-native-visual-"));
try {
  await writeFile(join(root, "visual-session.json"), JSON.stringify({ port, launcher: process.pid }), { mode: 0o600, flag: "wx" });
  const child = spawn(process.execPath, [join(desktop, "node_modules", "@tauri-apps", "cli", "tauri.js"), "dev"], {
    cwd: desktop,
    stdio: "inherit",
    env: {
      ...process.env,
      KW_AUTOMATION_PROFILE: join(root, "data"),
      WEBVIEW2_USER_DATA_FOLDER: join(root, "webview"),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
    },
  });
  process.exitCode = await new Promise((done, reject) => {
    child.once("error", reject);
    child.once("exit", code => done(code ?? 1));
  });
} finally {
  await rm(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}
