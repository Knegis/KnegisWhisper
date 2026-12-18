import type { ShareNotePreview, ShareOptions } from "../generated/sharing-types.js";

export const presets = {
  "Summary only": { summaries: true, transcripts: false, personalNotes: false, recordings: false },
  Standard: { summaries: true, transcripts: true, personalNotes: false, recordings: false },
  Everything: { summaries: true, transcripts: true, personalNotes: true, recordings: true },
} as const satisfies Record<string, ShareOptions>;
export const contentChoices: [keyof ShareOptions, string][] = [
  ["summaries", "Summaries"], ["transcripts", "Transcripts"], ["personalNotes", "Personal notes"], ["recordings", "Recordings"],
];

export function presetOf(options: ShareOptions) {
  return Object.entries(presets).find(([, value]) => contentChoices.every(([key]) => value[key] === options[key]))?.[0] ?? null;
}

export function includedBytes(note: ShareNotePreview, options: ShareOptions) {
  return (options.summaries ? note.summaryBytes : 0)
    + (options.summaries && options.transcripts && note.summaryBytes > 0 ? note.sourceBytes : 0)
    + (options.transcripts ? note.transcriptBytes : 0)
    + (options.personalNotes ? note.personalBytes : 0)
    + (options.recordings ? note.recordingBytes : 0);
}

/** Work from the current folder's eligible IDs on every change. A note
 * excluded by the user stays excluded when they change presets. */
export function sharingSelection(notes: readonly ShareNotePreview[], options: ShareOptions, selected: ReadonlySet<number>) {
  const available = notes.filter(note => includedBytes(note, options) > 0 || (options.recordings && note.recordingMissing));
  const included = available.filter(note => selected.has(note.id));
  const effective = {
    summaries: options.summaries && included.some(n => n.summaryBytes > 0),
    transcripts: options.transcripts && included.some(n => n.transcriptBytes > 0 || (n.sourceBytes > 0 && n.summaryBytes > 0 && options.summaries)),
    personalNotes: options.personalNotes && included.some(n => n.personalBytes > 0),
    recordings: options.recordings && included.some(n => n.recordingBytes > 0 || n.recordingMissing),
  };
  return {
    ids: included.map(note => note.id),
    eligible: new Set(available.map(note => note.id)),
    bytes: included.reduce((sum, note) => sum + includedBytes(note, options), 0),
    missing: options.recordings && included.some(note => note.recordingMissing),
    skipped: notes.length - available.length,
    effective,
    contents: contentChoices.filter(([key]) => effective[key]).map(([, label]) => label),
  };
}

export function sharingActive(stage: string): boolean {
  return !["succeeded", "failed", "cancelled", "interrupted"].includes(stage);
}
export function sharingStage(stage: string): string {
  const labels: Record<string, string> = { preparing: "Preparing sharing…", checking: "Checking shared folder…", copying: "Copying notes and recordings…", extracting: "Extracting confirmed recordings\u2026", saving: "Finishing…", "awaiting-confirmation": "Ready to import", cancelling: "Cancelling…", succeeded: "Finished", failed: "Sharing failed", cancelled: "Sharing cancelled", interrupted: "Sharing was interrupted. Please try again." };
  return labels[stage] ?? "Working…";
}
export function sharingBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const power = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), 3);
  return `${(bytes / 1024 ** power).toFixed(1)} ${["B", "KiB", "MiB", "GiB"][power]}`;
}
