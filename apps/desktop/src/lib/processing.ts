import type { CleanupRoute, MeetingProviderSummary, ProcessingStatus, ProcessingStep } from "../generated/ipc-types.js";
import { destinationName } from "./controlBar.js";

export type ProcessingMode = "Fully local" | "Hybrid" | "Cloud" | "Unknown" | "Not set up" | "Blocked";
export type Workflow = "dictation" | "meeting" | "summary" | "import";
export type Disclosure = { mode: ProcessingMode; lines: readonly string[] };
type Stage = "Audio" | "Cleanup" | "Summary";
const unknown: ProcessingStep = { state: "unknown" };

export function processingMode(steps: readonly ProcessingStep[]): ProcessingMode {
  if (steps.some(step => step.state === "blocked")) return "Blocked";
  if (steps.some(step => step.state === "not-chosen")) return "Not set up";
  if (steps.some(step => step.state === "unknown")) return "Unknown";
  const active = steps.filter(step => step.state === "configured");
  if (active.length === 0) return "Unknown";
  if (active.every(step => step.onDevice)) return "Fully local";
  if (active.every(step => !step.onDevice)) return "Cloud";
  return "Hybrid";
}

function describe(stage: Stage, step: ProcessingStep): string {
  switch (step.state) {
    case "unknown": return stage + " destination unknown";
    case "not-chosen": return `${stage} goes nowhere until you choose a service`;
    case "off": return stage + " is off";
    case "blocked": return stage + " blocked by Local only";
    case "configured": {
      const provider = destinationName(step.provider);
      if (stage === "Audio") {
        if (!step.onDevice) return `Audio is sent to ${provider}`;
        return step.provider === "local speech model" ? "Audio stays on this computer" : `Audio stays on this computer with ${provider}`;
      }
      const task = stage === "Cleanup" ? "Text" : "The transcript";
      const purpose = stage === "Cleanup" ? "for cleanup" : "for a summary";
      return step.onDevice ? `${stage} runs here with ${provider}` : `${task} is sent to ${provider} ${purpose}`;
    }
  }
}

/** The resolver may name a cleanup destination even if its model, key or
 * origin grant is missing. Show the setup issue instead of claiming a send. */
export function dictationProcessing(status: ProcessingStatus | null, cleanup: CleanupRoute): Disclosure {
  const planned = processingFor("dictation", status);
  if (status?.cleanup.state === "blocked") return planned;
  if (cleanup.state === "problem" || (cleanup.state === "ready" && cleanup.caveat !== null)) {
    const next = cleanup.state === "ready" ? " with " + destinationName(cleanup.destination) : "";
    return { mode: "Unknown", lines: [...planned.lines.slice(0, 1), "Cleanup needs setup" + next] };
  }
  return planned;
}

/** An explicit meeting choice (including a live provider) takes precedence
 * over the saved default. `null` means the active provider is unknown. */
export function processingFor(
  workflow: Workflow,
  status: ProcessingStatus | null,
  active?: Pick<MeetingProviderSummary, "name" | "audioLeavesDevice"> | null,
): Disclosure {
  const steps: [Stage, ProcessingStep][] = [];
  if (workflow === "meeting") {
    const audio: ProcessingStep = active === undefined ? status?.meeting ?? unknown
      : !active ? unknown : status?.localOnly && active.audioLeavesDevice ? { state: "blocked" }
      : { state: "configured", provider: active.name, onDevice: !active.audioLeavesDevice };
    steps.push(["Audio", audio]);
    if (!status || status.automaticSummaries) steps.push(["Summary", status?.summary ?? unknown]);
  } else if (workflow === "summary") {
    steps.push(["Summary", status?.summary ?? unknown]);
  } else {
    steps.push(["Audio", status?.speech ?? unknown]);
    if (workflow === "dictation") steps.push(["Cleanup", status?.cleanup ?? unknown]);
  }
  return { mode: processingMode(steps.map(([, step]) => step)), lines: steps.map(([name, step]) => describe(name, step)) };
}
