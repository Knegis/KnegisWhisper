import type { ActivityRecord, ActivitySnapshot, MeetingState } from "../generated/ipc-types.js";
import type { ShareStatus } from "../generated/sharing-types.js";
import { sharingActive, sharingBytes } from "./folderSharing.js";
import type { Destination } from "./navigationHistory.js";
import type { ViewId } from "./navigation.js";

export type Group = "attention" | "running" | "recent";
export const labels = {
  import: "File import", meeting: "Meeting", speakers: "Speaker labels", summary: "Summary",
  recognition: "Re-transcription", download: "Download", "recording-cleanup": "Recording deletion",
} satisfies Record<ActivityRecord["kind"], string>;

const downloads = {
  media: "notes-upload", text: "local-llm", search: "intelligence", speech: "transcription",
  voices: "meeting-settings", speakers: "meeting-settings",
} satisfies Record<string, ViewId>;

export const meetingLabels: Record<MeetingState, string> = {
  starting: "Starting a meeting", recording: "Recording a meeting",
  "recording-without-transcript": "Recording without a live transcript",
  stalled: "Check recording", finishing: "Finishing the meeting", idle: "Idle",
};

const stages: Record<string, string> = {
  queued: "Queued", processing: "Processing", converting: "Converting media",
  preparing: "Preparing", saving: "Saving", transcribing: "Transcribing",
  ready: "Ready to review", failed: "Failed", interrupted: "Interrupted", running: "Working", downloading: "Downloading",
  extracting: "Unpacking", verifying: "Verifying", finishing: "Finishing", succeeded: "Finished",
};

export function describeActivity(row: ActivityRecord): string {
  const { kind, stage, completed, total } = row;
  if (kind === "recording-cleanup") return "Deletion failed. The recording may still be on this computer.";
  if (stage === "succeeded") return kind === "download" ? "Download complete" : "Saved";
  const label = stages[stage] ?? "Check status";
  if (completed === null) return label;
  if (kind === "download" && stage === "downloading") {
    const bytes = sharingBytes(completed);
    return total && total >= completed
      ? `${label} · ${bytes} of ${sharingBytes(total)} for this file`
      : `${label} · ${bytes} for this file`;
  }
  if (kind === "summary" && total && total >= completed) return `${label} · ${completed} of ${total} sections`;
  return label;
}

export function groupOfActivity(stage: string): Group {
  if (stage === "succeeded") return "recent";
  if (stage === "failed" || stage === "interrupted" || stage === "awaiting-confirmation" || stage === "ready") return "attention";
  return "running";
}

export function groupActivity(snapshot: ActivitySnapshot, recoveryCount: number, share: ShareStatus | null) {
  const groups: Record<Group, ActivityRecord[]> = { attention: [], running: [], recent: [] };
  for (const row of snapshot.records) groups[groupOfActivity(row.stage)].push(row);
  const sharing = share && share.stage !== "cancelled" ? groupOfActivity(share.stage) : null;
  const meeting = snapshot.meeting === "stalled" ? "attention"
    : snapshot.meeting !== "idle" || snapshot.finalisation.progress !== null ? "running" : null;
  const count = (id: Group) => groups[id].length + Number(meeting === id)
    + Number(sharing === id) + (id === "attention" ? recoveryCount : 0);
  return { groups, sharing, meeting, count };
}

function recordings(n: number) {
  return n === 1 ? "recording" : "recordings";
}

function runningHeadline(rows: ActivityRecord[], active: number) {
  const generic = active === 1 ? "1 task in progress" : `${active} tasks in progress`;
  const kind = rows[0]?.kind;
  if (rows.length !== active || !rows.every(row => row.kind === kind)) return generic;
  switch (kind) {
    case "import": {
      const verb = rows.every(row => row.stage === "transcribing") ? "Transcribing" : "Importing";
      return `${verb} ${active} ${recordings(active)}`;
    }
    case "recognition": return `Re-transcribing ${active} ${recordings(active)}`;
    case "summary": return active === 1 ? "Preparing a summary" : `Preparing ${active} summaries`;
    case "speakers": return active === 1 ? "Labeling speakers" : `Labeling speakers in ${active} recordings`;
    case "download": return active === 1 ? "1 download in progress" : `${active} downloads in progress`;
    default: return generic;
  }
}

/** Home can be shared on screen. Only describe the work, never its title,
 * filename, model identifier or a provider's error. */
export function homeActivity(snapshot: ActivitySnapshot, recoveryCount: number, share: ShareStatus | null):
  { headline: string; detail: string } | "recent" | null {
  const { groups, meeting, sharing, count } = groupActivity(snapshot, recoveryCount, share);
  const needs = count("attention");
  const active = count("running");
  if (!needs && !active) return count("recent") ? "recent" : null;

  if (needs) {
    let headline = needs === 1 ? "1 item needs attention" : `${needs} items need attention`;
    let remaining = 0;
    if (recoveryCount) {
      headline = `${recoveryCount} interrupted ${recordings(recoveryCount)} to recover`;
      remaining = needs - recoveryCount;
    } else if (meeting === "attention") {
      headline = "Check your meeting recording";
      remaining = needs - 1;
    } else if (needs === 1 && sharing === "attention") {
      headline = share?.direction === "import" ? "Review folder import" : "Review folder export";
    } else if (groups.attention.length === needs) {
      if (groups.attention.every(row => row.kind === "recognition" && row.stage === "ready")) {
        headline = needs === 1 ? "1 transcript to review" : `${needs} transcripts to review`;
      } else if (groups.attention.every(row => row.kind === "import")) {
        headline = needs === 1 ? "1 import to retry" : `${needs} imports to retry`;
      }
    }
    const detail = [
      remaining && (remaining === 1 ? "1 other item needs attention" : `${remaining} other items need attention`),
      active && `${active} in progress`,
    ].filter(Boolean).join(" · ");
    return { headline, detail };
  }

  let headline: string;
  if (active === 1 && meeting === "running") {
    headline = snapshot.finalisation.progress?.kind === "recovery" ? "Recovering a meeting"
      : snapshot.finalisation.progress ? "Finishing the meeting" : meetingLabels[snapshot.meeting];
  } else if (active === 1 && sharing === "running") {
    headline = share?.direction === "import" ? "Importing a folder" : "Exporting a folder";
  } else {
    headline = runningHeadline(groups.running, active);
  }
  return { headline, detail: "" };
}

export function refreshInterval(snapshot: ActivitySnapshot | null, share: ShareStatus | null) {
  if (!snapshot) return 6000;
  const active = snapshot.meeting !== "idle" || snapshot.finalisation.progress ||
    (share && sharingActive(share.stage) && share.stage !== "awaiting-confirmation") ||
    snapshot.records.some(row => groupOfActivity(row.stage) === "running");
  return active ? 1250 : 12000;
}

/** All actions are navigation only. A path grant, a download decision or an
 * existing edited summary must be reviewed on the corresponding screen. */
export function actionFor(row: ActivityRecord): { label: string; target: Destination } | null {
  const retry = groupOfActivity(row.stage) === "attention";
  if (row.noteId !== null) {
    if (row.kind === "recognition" && row.stage !== "succeeded") return {
      label: row.stage === "ready" ? "Review transcript" : retry ? "Review and retry" : "View progress",
      target: { view: "notes", noteId: row.noteId, recognitionFocus: true },
    };
    if (row.kind === "summary") return {
      label: retry ? "Review and retry" : "Open summary",
      target: { view: "notes", noteId: row.noteId, summaryFocus: true },
    };
    return {
      label: row.kind === "recording-cleanup" ? "Review recording" : "Open note",
      target: { view: "notes", noteId: row.noteId },
    };
  }
  if (row.kind === "download" && row.destination && Object.hasOwn(downloads, row.destination)) {
    return { label: retry ? "Review download" : "Open setup", target: { view: downloads[row.destination as keyof typeof downloads] } };
  }
  if (row.kind === "import" && row.stage !== "succeeded") {
    return {
      label: retry ? "Retry import" : "View import",
      target: { view: "notes-upload", ...(retry ? { retryOf: row.operation } : {}) },
    };
  }
  return null;
}
