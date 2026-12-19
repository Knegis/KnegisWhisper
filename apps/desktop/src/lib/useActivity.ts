import { useCallback, useEffect, useRef, useState } from "react";
import { refreshInterval } from "./activity";
import {
  folderShareStatus, getActivity, getProcessingStatus, getRecoverableRecordings,
  type ProcessingStatus, type RecoverableRecording, type ShareStatus,
} from "./ipc";
import type { ActivitySnapshot } from "../generated/ipc-types";

export type ActivityData = {
  snapshot: ActivitySnapshot;
  recordings: RecoverableRecording[];
  processing: ProcessingStatus | null;
  share: ShareStatus | null;
  warnings: string[];
};

/** A single read at a time. Focus, manual refresh and returning to idle
 * rescan recovery candidates. Progress ticks never enumerate recordings. */
export function useActivity() {
  const [data, setData] = useState<ActivityData | null>(null);
  const [failed, setFailed] = useState(false);
  const run = useRef<() => Promise<void>>(async () => {});
  const refresh = useCallback(() => run.current(), []);
  useEffect(() => {
    let closed = false;
    let timer: ReturnType<typeof setTimeout>;
    let reading: Promise<void> | null = null;
    let previous: ActivityData | null = null;
    let rescan = true;
    const visible = () => document.visibilityState === "visible" && document.hasFocus();
    const read = async () => {
      try {
        const [snapshot, sharing] = await Promise.all([
          getActivity(),
          folderShareStatus().then(share => ({ share, ok: true }), () => ({ share: null, ok: false })),
        ]);
        if (closed) return;
        const idle = snapshot.meeting === "idle" && !snapshot.finalisation.progress;
        let recordings: RecoverableRecording[] = [];
        let processing: ProcessingStatus | null = null;
        const warnings: string[] = [];
        if (idle) {
          if (rescan || previous?.snapshot.meeting !== "idle" || previous.snapshot.finalisation.revision !== snapshot.finalisation.revision) {
            rescan = false;
            try {
              recordings = await getRecoverableRecordings();
              if (recordings.length) processing = await getProcessingStatus().catch(() => null);
            } catch {
              warnings.push("Couldn’t check for interrupted recordings. Refresh to try again.");
              rescan = true;
            }
          } else {
            recordings = previous.recordings;
            processing = previous.processing;
          }
          if (recordings[0]?.cleanupWarning) warnings.push(recordings[0].cleanupWarning);
        }
        if (!sharing.ok) warnings.push("Couldn’t check folder sharing. Refresh to try again.");
        if (closed) return;
        previous = { snapshot, recordings, processing, warnings, share: sharing.share };
        setData(previous);
        setFailed(false);
      } catch {
        if (!closed) setFailed(true);
        rescan = true;
      }
    };
    const start = () => {
      clearTimeout(timer);
      if (closed || reading) return reading ?? Promise.resolve();
      reading = read().finally(() => {
        reading = null;
        if (closed || !visible()) return;
        timer = setTimeout(() => {
          if (visible()) void start();
        }, refreshInterval(previous?.snapshot ?? null, previous?.share ?? null));
      });
      return reading;
    };
    run.current = async () => {
      if (reading) await reading;
      rescan = true;
      await start();
    };
    const focus = () => { if (visible()) void refresh(); };
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", focus);
    void start();
    return () => {
      closed = true;
      clearTimeout(timer);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", focus);
    };
  }, [refresh]);
  return { data, failed, refresh };
}
