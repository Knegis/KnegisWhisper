import type { FinalisationProgress } from "../lib/ipc";
import { FINALISATION_LABELS, processingClock } from "../lib/meetingProgress";
export function MeetingProgress({ progress }: { progress: FinalisationProgress | null }) {
  if (!progress) return <span>Processing your meeting…</span>;
  const stopping = progress.kind === "stop" && progress.stage === "preparing-recording";
  const waiting = progress.stage === "stop-unconfirmed";
  const label = stopping ? "Stopping microphone and system audio…" : FINALISATION_LABELS[progress.stage];
  return <span className="meeting-progress"><span role={waiting ? "alert" : "status"}>{progress.kind === "stop" && !stopping && !waiting && "Capture ended · "}{label}</span><span className="muted">{processingClock(progress.elapsedSeconds)}</span></span>;
}
