import { useEffect, useState } from "react";
import { getSpeechInstallations, onSpeechInstallations, type SpeechInstall } from "./ipc";
import { listenUntilDisposed } from "./tauriEvents";

/** Subscribe first, then reconcile the snapshot without rewinding events. */
export function useSpeechInstallations() {
  const [jobs, setJobs] = useState<SpeechInstall[]>([]);
  useEffect(() => {
    let revision = -1;
    const accept = (next: Awaited<ReturnType<typeof getSpeechInstallations>>) => {
      if (next.revision >= revision) { revision = next.revision; setJobs(next.jobs); }
    };
    return listenUntilDisposed(onSpeechInstallations, accept, undefined, live => {
      void getSpeechInstallations().then(next => { if (live()) accept(next); }).catch(() => {});
    });
  }, []);
  return jobs;
}
