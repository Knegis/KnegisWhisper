import type { CutShort } from "../generated/ipc-types.js";

/**
 * What a dictation that holds less than was said says (KNEG-602, KNEG-708), on Dictation's line,
 * on Settings > Shortcuts and on the floating microphone. Its own module so the floating
 * microphone's bundle needn't take all of `labels.ts`.
 */
export function cutShortNote(why: CutShort): string {
  return why.reason === "limit"
    ? `Only the first ${why.minutes} minutes were kept: a dictation holds no more, and what you said after that wasn't recorded.`
    : "The microphone stopped partway: check that it's connected. What you said after that wasn't recorded.";
}
