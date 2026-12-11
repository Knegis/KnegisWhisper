/**
 * What a dictation cut short at the most a dictation keeps says (KNEG-602), on Dictation's line,
 * on Settings > Shortcuts and on the floating microphone. Its own module so the floating
 * microphone's bundle needn't take all of `labels.ts`.
 */
export function cutShortNote(keptMinutes: number): string {
  return `Only the first ${keptMinutes} minutes were kept: a dictation holds no more, and what you said after that wasn't recorded.`;
}
