/** Online, on-demand check. Keep changing advisory databases out of offline contracts. */
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));

export function check(run = spawnSync, report = console.error) {
  const checks = [
    { tool: "cargo", args: ["audit"], cwd: root },
    { tool: "npm", args: ["audit", "--omit=dev", "--audit-level=high"], cwd: resolve(root, "apps/desktop") },
  ];
  let passed = true;
  for (const { tool, args, cwd } of checks) {
    // npm.cmd on Windows needs cmd.exe. All arguments here are fixed literals.
    const windowsNpm = tool === "npm" && process.platform === "win32";
    const result = run(windowsNpm ? "cmd.exe" : tool,
      windowsNpm ? ["/d", "/s", "/c", "npm.cmd", ...args] : args,
      { cwd, stdio: "inherit", windowsHide: true });
    if (result.status !== 0 || result.error) {
      passed = false;
      const reason = result.error?.message ?? result.signal ?? ("exit " + result.status);
      report([tool, ...args].join(" ") + " failed (" + reason + "). See docs/RELEASE_CHECKLIST.md.");
    }
  }
  return passed;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (!check()) process.exitCode = 1;
}
