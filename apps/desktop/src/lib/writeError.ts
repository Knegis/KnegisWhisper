import type { NoteReadError, WriteCode, WriteError } from "../generated/ipc-types.js";

const recognised = new Set<WriteCode>(["conflict", "missing", "trashed", "rejected", "unknown-commit"]);

/** Legacy or interrupted replies require a read-back. Display text is not a protocol. */
export function writeCode(cause: unknown): WriteCode {
  if (cause !== null && typeof cause === "object" && "code" in cause) {
    const code = cause.code as WriteCode;
    return recognised.has(code) ? code : "unknown-commit";
  }
  return "unknown-commit";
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

/** A failed read cannot imply anything about a preceding save. */
export function readFailure(cause: unknown): never {
  if (cause === null || typeof cause !== "object" || !("code" in cause)
      || (cause.code !== "missing" && cause.code !== "unavailable")
      || !("message" in cause) || typeof cause.message !== "string") throw cause;
  const code: NoteReadError["code"] = cause.code;
  const reference = "reference" in cause && typeof cause.reference === "string" ? cause.reference : "";
  const display = reference ? cause.message + " (Reference " + reference.slice(0, 10) + ")" : cause.message;
  throw Object.assign(new Error(display), { code, reference });
}
