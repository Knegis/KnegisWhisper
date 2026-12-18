import { useEffect, useRef, useState } from "react";
import { LANGUAGES } from "../lib/controlBar";
import { activateSpeechSetup, installLocalModel, type LocalStatus, type SpeechSetupOptions } from "../lib/ipc";
import { progressLabel } from "../lib/labels";
import { downloadSize, recommendSpeech } from "../lib/speechSetup";
import { message } from "../lib/useRefresh";
import { useSpeechInstallations } from "../lib/useSpeechInstallations";
import { FailureLine } from "./FailureLine";

export type SetupContext = {
  local: LocalStatus;
  options: SpeechSetupOptions | null;
  languages: string[];
  cleanupLine: string;
  held: boolean;
  onWorking: (busy: boolean) => void;
};

export function RecommendedSpeech({
  local, options, languages, cleanupLine, held, onWorking, refresh, manual,
}: SetupContext & { refresh: () => void | Promise<void>; manual: () => void }) {
  const [picked, setPicked] = useState(languages.join(","));
  const [failure, setFailure] = useState<string | null>(null);
  const [stage, setStage] = useState<"install" | "activate" | null>(null);
  const active = useRef(false);
  const mounted = useRef(false);
  const jobs = useSpeechInstallations();
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; if (active.current) onWorking(false); };
  }, [onWorking]);
  const codes = picked ? picked.split(",") : [];
  const suggestion = recommendSpeech(options, local, codes);
  const job = jobs.find(j => j.id === suggestion?.id);
  const busy = stage !== null || job !== undefined;
  const apply = async () => {
    if (!suggestion || active.current || busy || held) return;
    active.current = true;
    onWorking(true);
    setFailure(null);
    try {
      if (suggestion.total > 0) {
        setStage("install");
        await installLocalModel(suggestion.id, suggestion.total);
      }
      // Leaving the guide while the download runs should never change the
      // destination of a subsequent dictation.
      if (!mounted.current) return;
      setStage("activate");
      await activateSpeechSetup(suggestion.id, codes);
    } catch (error) {
      if (mounted.current) setFailure(message(error));
    } finally {
      if (mounted.current) {
        await refresh();
        active.current = false;
        onWorking(false);
        setStage(null);
      }
    }
  };
  return (
    <div className="setup-choice setup-local">
      <p className="setup-choice-name">On this computer</p>
      <p className="muted">Audio stays here. {cleanupLine}.</p>
      <label className="setup-language">Speech language
        <select disabled={busy || held} value={picked} onChange={event => {
          setPicked(event.target.value);
          setFailure(null);
        }}>
          <option value="">Detect automatically</option>
          {languages.length > 1 && <option value={languages.join(",")}>Keep both languages</option>}
          {LANGUAGES.map(([code, name]) => <option key={code} value={code}>{name}</option>)}
        </select>
      </label>
      {suggestion ? (
        <>
          <div className="setup-recommendation">
            <strong>{suggestion.name}</strong>
            <p className="muted">{suggestion.reason}</p>
            <p className="muted setup-size">
              Model {downloadSize(suggestion.modelBytes)} · Speech engine {downloadSize(suggestion.runtimeBytes)}
            </p>
            {suggestion.total > 0 && (
              <p className="muted">{downloadSize(suggestion.total)} total download ({suggestion.total.toLocaleString("en-US")} bytes)</p>
            )}
          </div>
          {failure && <FailureLine text="Couldn’t finish setup." detail={failure} />}
          {busy && <p className="muted" role="status">{stage === "activate" ? "Starting the speech engine…"
            : job?.progress ? progressLabel(job.progress, () => suggestion.name) : "Preparing the download…"}</p>}
        </>
      ) : (
        <p className="muted">A recommended download isn’t available on this computer. Check the manual options.</p>
      )}
      <div className="setup-buttons">
        {suggestion && <button type="button" className="action-iris" disabled={busy || held} onClick={() => void apply()}>
            {busy ? "Setting up…" : failure ? "Retry setup" : suggestion.total ? "Download and use" : "Use this model"}
        </button>}
        <button type="button" className="pill" disabled={busy} onClick={manual}>Choose a different model</button>
      </div>
    </div>
  );
}
