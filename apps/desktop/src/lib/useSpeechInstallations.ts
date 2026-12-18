import { useEffect, useState } from "react";
import { getSpeechInstallations, onSpeechInstallations, type SpeechInstall } from "./ipc";

/** Subscribe first, then reconcile the snapshot without rewinding events. */
export function useSpeechInstallations() {
  const [jobs, setJobs] = useState<SpeechInstall[]>([]);
  useEffect(() => {
    let disposed = false;
    let revision = -1;
    let stop: (() => void) | undefined;
    const accept = (next: Awaited<ReturnType<typeof getSpeechInstallations>>) => {
      if (!disposed && next.revision >= revision) { revision = next.revision; setJobs(next.jobs); }
    };
    void onSpeechInstallations(accept).then(async unlisten => {
      if (disposed) { unlisten(); return; }
      stop = unlisten;
      accept(await getSpeechInstallations());
    }).catch(() => {});
    return () => { disposed = true; stop?.(); };
  }, []);
  return jobs;
}
