import type { WriteCode, WriteError } from "../generated/ipc-types.js";

const recognised = new Set<WriteCode>(["conflict", "missing", "trashed", "rejected", "unknown-commit"]);

/** Only legacy, unstructured replies are allowed to depend on old English messages. */
function legacyCode(message: string): WriteCode {
  if (message.includes("Summary changed. Reload before saving.") ||
      message.includes("This note was changed outside this window since you opened it.")) return "conflict";
  if (message.includes("This note is in Trash. Restore it to edit it.")) return "trashed";
  if (message.includes("This note no longer exists.")) return "missing";
  return "unknown-commit";
}

export function writeCode(cause: unknown): WriteCode {
  if (cause !== null && typeof cause === "object" && "code" in cause) {
    const code = cause.code as WriteCode;
    return recognised.has(code) ? code : "unknown-commit";
  }
  return legacyCode(cause instanceof Error ? cause.message : String(cause));
}

/** Tauri rejects with JSON. Preserve its code when adding Error semantics for React. */
export function writeFailure(cause: unknown): never {
  if (cause === null || typeof cause !== "object" || !("code" in cause)) throw cause;
  const detail = cause as Partial<WriteError>;
  const message = typeof detail.message === "string" ? detail.message : "The save could not be confirmed.";
  const reference = typeof detail.reference === "string" ? detail.reference : "";
  const display = reference ? `${message} (Reference ${reference.slice(0, 10)})` : message;
  throw Object.assign(new Error(display), { code: writeCode(cause), recovery: detail.recovery, reference, unchanged: detail.unchanged });
}
