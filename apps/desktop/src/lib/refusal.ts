import type { ActionError } from "../generated/ipc-types.js";

/** Only a structured refusal belongs in view. Legacy messages are details. */
export function refusalText(cause: unknown): string | null {
  return typeof cause === "object" && cause !== null && "code" in cause && cause.code === "busy"
    && "message" in cause && typeof cause.message === "string" ? cause.message : null;
}

/** Preserve a stable classification when callers display or rethrow an Error. */
export function actionFailure(cause: unknown): never {
  if (typeof cause !== "object" || cause === null || !("code" in cause)
      || (cause.code !== "busy" && cause.code !== "failed")
      || !("message" in cause) || typeof cause.message !== "string") throw cause;
  const code: ActionError["code"] = cause.code;
  throw Object.assign(new Error(cause.message), { code });
}
