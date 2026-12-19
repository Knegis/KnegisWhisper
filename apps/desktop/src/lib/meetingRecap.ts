import type { MeetingOutcome, SummaryState } from "../generated/ipc-types.js";
import { summaryProgressText } from "./summaryProgress.js";

export type SavedMeeting = Extract<MeetingOutcome, { outcome: "saved" }>;
type Source = { row: number; label: string };
export type RecapItem = { text: string; sources: Source[]; owner?: string; due?: string };
type Recap = { decisions: RecapItem[]; actions: RecapItem[]; incomplete: boolean };
type Saved = Pick<SummaryState, "content" | "outdated" | "legacy" | "references">;

/**
 * Read the two source-linked lists emitted by Summary::markdown_with_evidence.
 * There is one saved document, so corrected or removed text can't reappear from
 * a second generated copy. Never render Markdown or follow arbitrary links here.
 */
export function meetingRecap(state: Saved): Recap {
  const result: Recap = { decisions: [], actions: [], incomplete: false };
  if (!state.content || state.outdated || state.legacy) return result;
  const references = new Map(state.references.map(ref => [ref.id, ref.rowIndex]));
  let list: RecapItem[] | null = null;
  for (const raw of state.content.split("\n")) {
    const line = raw.trim();
    if (line.startsWith("#")) {
      list = /^##\s+(Decisions|Beslut)$/i.test(line) ? result.decisions
        : /^##\s+(Action items|Åtgärder)$/i.test(line) ? result.actions : null;
      continue;
    }
    if (!list || !line) continue;
    if (line.length > 4096 || !/^[-*+]\s/.test(line)) { result.incomplete = true; continue; }
    let body = line.slice(1).trim();
    const sources: Source[] = [];
    let link: RegExpExecArray | null;
    while ((link = /\[([^\][\n]{1,48})\]\(#summary-source-(s[0-9]{1,12})\)$/.exec(body))) {
      const row = references.get(link[2]!);
      if (row === undefined || !Number.isSafeInteger(row) || row < 0 || sources.length >= 12) break;
      if (!sources.some(s => s.row === row)) sources.unshift({ row, label: link[1]! });
      body = body.slice(0, link.index).trimEnd();
    }
    if (!body || !sources.length || body.includes("](#summary-source-")) { result.incomplete = true; continue; }
    let due: string | undefined, owner: string | undefined;
    if (list === result.actions) {
      body = body.replace(/ · \*\*(?:Due|Senast)\*\* ([^·*]{1,96})$/, (_, value: string) => { due = value.trim(); return ""; });
      body = body.replace(/ · \*\*(?:Owner|Ansvarig)\*\* ([^·*]{1,96})$/, (_, value: string) => { owner = value.trim(); return ""; });
    }
    const text = body.replace(/\\([\\*[\]])/g, "$1").replaceAll("&lt;", "<").replaceAll("&gt;", ">");
    if (!text.trim()) { result.incomplete = true; continue; }
    list.push({ text, sources, ...(owner ? { owner } : {}), ...(due ? { due } : {}) });
  }
  return result;
}

export function recapStatus(summary: SummaryState | null, enabled: boolean | null): string {
  if (!summary) return "Checking summary…";
  const progress = summaryProgressText(summary);
  if (summary.status === "queued" || summary.status === "processing") return progress ?? "Preparing summary";
  if (summary.outdated) return "The transcript or speakers changed. Review the saved summary in Notes before using it.";
  if (summary.status === "failed" || summary.status === "interrupted" || summary.status === "cancelled") {
    return progress + (summary.content ? ". Your previous summary is still saved." : ". Your note is safe.");
  }
  if (summary.edited) return "Edited summary · check changes against the transcript";
  if (summary.content) return "AI summary · verify details before sharing";
  if (enabled === false) return "Automatic summaries are off. You can generate one from the saved transcript in Notes.";
  return "No summary yet. Open the saved note to check the transcript and summary options.";
}

export function recordingReceipt(outcome: SavedMeeting): string {
  if (!outcome.recordingAttached) return "Recording unavailable in Notes";
  switch (outcome.recordingRemoval) {
    case "deleted": case "deleted-update-failed": return "Recording deleted after transcription";
    case "kept-incomplete": case "kept-untranscribed": return "Recording kept for recovery";
    case "delete-failed": return "Recording still on disk · check deletion in Notes";
    default: return outcome.speakerLabelsPending ? "Recording attached while speaker labels finish" : "Recording attached";
  }
}

export function canFollowSource(before: SummaryState, now: SummaryState, row: number): boolean {
  return before.noteId === now.noteId && !before.outdated && !now.outdated && !now.legacy &&
    before.revision === now.revision && before.content === now.content &&
    now.references.some(ref => ref.rowIndex === row && before.references.some(old => old.rowIndex === row && old.id === ref.id));
}
