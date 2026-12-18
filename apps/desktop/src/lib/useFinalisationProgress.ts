import { useEffect, useRef, useState } from "react";
import { onMeetingProgress, type FinalisationUpdate } from "./ipc";
import { useTauriEvent } from "./useTauriEvent";
import { newerProgress } from "./meetingProgress";

/** The runtime clock survives navigation; only the display ticks in the renderer. */
export function useFinalisationProgress(initial: FinalisationUpdate | null) {
  const [snapshot, setSnapshot] = useState<{ update: FinalisationUpdate; received: number } | null>(null);
  const latest = useRef<FinalisationUpdate | null>(null);
  const [now, setNow] = useState(() => performance.now());
  const accept = (update: FinalisationUpdate | null) => {
    if (!update || !newerProgress(latest.current, update)) return;
    latest.current = update;
    const received = performance.now();
    setNow(received);
    setSnapshot({ update, received });
  };
  useTauriEvent(onMeetingProgress, accept);
  useEffect(() => { accept(initial); }, [initial]);
  const progress = snapshot?.update.progress ?? null;
  const operationId = progress?.operationId;
  useEffect(() => {
    if (operationId === undefined) return;
    const timer = window.setInterval(() => setNow(performance.now()), 1000);
    return () => window.clearInterval(timer);
  }, [operationId]);
  return progress && snapshot ? { ...progress, elapsedSeconds: progress.elapsedSeconds + Math.max(0, now - snapshot.received) / 1000 } : null;
}
