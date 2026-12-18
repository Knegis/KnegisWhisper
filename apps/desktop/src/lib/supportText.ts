import type { Diagnostics } from "../generated/ipc-types.js";

/** Only generated identities belong in a support request. Local diagnostic
 * details can contain account names, device labels or platform error text. */
export function supportText(info: Pick<Diagnostics, "appVersion" | "os" | "arch" | "recent">): string {
  const version = /^\d{1,4}\.\d{1,4}\.\d{1,4}(?:-dev)?$/.test(info.appVersion) ? info.appVersion : "unknown";
  const os = ["windows", "linux", "macos"].includes(info.os) ? info.os : "unknown";
  const arch = ["x86", "x86_64", "arm", "aarch64"].includes(info.arch) ? info.arch : "unknown";
  const reports = info.recent.slice(0, 8).flatMap(({ code, reference }) =>
    /^KW-[A-Z]{3}-\d{2}$/.test(code) && /^[a-f0-9]{32}$/.test(reference) ? [`${code} ${reference}`] : []);
  return [`KnegisWhisper ${version} (${os} ${arch})`, ...reports].join("\n");
}
