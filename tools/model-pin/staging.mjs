import { execFileSync, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { lstatSync, mkdtempSync, realpathSync, rmdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

function trustedUnixParent(parent) {
  const chain = [];
  for (let dir = parent; ; dir = dirname(dir)) {
    chain.push(dir);
    if (dirname(dir) === dir) break;
  }
  for (const dir of chain.reverse()) {
    const stat = lstatSync(dir);
    const trustedOwner = stat.uid === 0 || stat.uid === process.getuid();
    const othersCanReplaceChildren = (stat.mode & 0o022) !== 0 && (stat.mode & 0o1000) === 0;
    // Darwin ACLs can grant deletion independently of the POSIX mode. A
    // search/list/read grant is safe, as are deny entries.
    let macAclCanWrite = false;
    if (process.platform === "darwin") {
      const listing = execFileSync("/bin/ls", ["-lden", dir], { encoding: "utf8", env: { ...process.env, LC_ALL: "C" } });
      for (const line of listing.split("\n").filter(item => /^\s*\d+:/.test(item))) {
        if (line.includes(" deny ")) continue;
        const rights = line.match(/\ballow\s+([a-z_,]+)\s*$/)?.[1]?.split(",");
        if (!rights || rights.some(right => !["list", "search", "read", "readattr", "readextattr", "readsecurity"].includes(right))) {
          macAclCanWrite = true;
          break;
        }
      }
    }
    if (!stat.isDirectory() || !trustedOwner || othersCanReplaceChildren || macAclCanWrite) {
      throw new Error("Cannot stage a pin under a directory another account can replace: " + dir);
    }
  }
}

// The helper owns native directory handles until stdin closes. Node opens new
// files by path, so the entire canonical path must stay bound during the download.
async function guardWindowsStage(directory) {
  const powershell = join(process.env.SystemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  const source = fileURLToPath(new URL("../WindowsPrivateStage.cs", import.meta.url));
  const script = "$ErrorActionPreference = 'Stop'\nAdd-Type -Path $env:KW_PIN_GUARD_SOURCE\n[PrivateStage]::Run($env:KW_PIN_STAGE_PATH)";
  const child = spawn(powershell, ["-NoProfile", "-NonInteractive", "-Command", script], {
    env: { ...process.env, KW_PIN_STAGE_PATH: directory, KW_PIN_GUARD_SOURCE: source },
    stdio: ["pipe", "pipe", "pipe"], windowsHide: true,
  });
  let errorText = "";
  child.stderr.setEncoding("utf8").on("data", part => { errorText = (errorText + part).slice(-2048); });
  child.stdin.on("error", () => {}); // An early helper exit is reported by the completion promise.
  const done = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", code => {
      if (code === 0) resolve();
      else reject(new Error("Could not guard the pin staging directory. " + errorText.trim()));
    });
  });
  const ready = new Promise((resolve, reject) => {
    let line = "";
    child.stdout.setEncoding("utf8").on("data", part => {
      line += part;
      if (line.trim() === "ready") resolve();
    });
    done.then(() => reject(new Error("Pin staging guard stopped before opening the directory.")), reject);
  });
  try {
    await ready;
  } catch (error) {
    child.stdin.end();
    throw error;
  }
  return {
    assertActive() {
      if (child.exitCode !== null || child.signalCode !== null || !child.stdin.writable) {
        throw new Error("The pin staging guard stopped unexpectedly.");
      }
    },
    async cleanup() {
      child.stdin.end();
      await done;
    },
  };
}

export async function createStage(parent) {
  const canonical = realpathSync.native(parent);
  if (process.platform === "win32") {
    const directory = join(canonical, ".kw-pin-" + randomUUID());
    const guard = await guardWindowsStage(directory);
    return { parent: canonical, path: join(directory, "artifact"), ...guard };
  }
  trustedUnixParent(canonical);
  const directory = mkdtempSync(join(canonical, ".kw-pin-"));
  let cleaned = false;
  return {
    parent: canonical, path: join(directory, "artifact"),
    assertActive() {},
    cleanup() {
      if (!cleaned) rmdirSync(directory);
      cleaned = true;
    },
  };
}
