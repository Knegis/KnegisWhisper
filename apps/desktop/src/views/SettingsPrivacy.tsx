import { useState } from "react";
import { HomePrivacy } from "../components/HomePrivacy";
import { ProcessingDisclosure } from "../components/ProcessingDisclosure";
import { useSettingsDraft } from "../components/SettingsDrafts";
import { getLocalStatus, getProcessingStatus, getSherpaStatus, setLocalOnly } from "../lib/ipc";
import { type ViewId } from "../lib/navigation";
import { processingFor } from "../lib/processing";
import { useRefresh } from "../lib/useRefresh";

async function loadPrivacy() {
  const [status, local, sherpa] = await Promise.all([
    getProcessingStatus(), getLocalStatus().catch(() => null), getSherpaStatus().catch(() => null),
  ]);
  const whisper = !!local?.serverInstalled && local.models.some(model => model.installed);
  const offline = !!sherpa?.cliInstalled && sherpa.models.some(model => model.installed && model.id === sherpa.selected);
  return { status, whisper, offline, checked: !!local && !!sherpa };
}

export function SettingsPrivacy({ onGoTo }: { onGoTo: (id: ViewId) => void }) {
  const { data, error, reload, guard } = useRefresh(loadPrivacy);
  const [pending, setPending] = useState(false);
  const draft = useSettingsDraft({ label: "Local only", dirty: false, save: async () => {}, discard: () => {} });
  const switchMode = async (enable: boolean) => {
    if (pending) return;
    setPending(true);
    try {
      await guard(() => draft.run(() => setLocalOnly(enable), "processing"));
    } finally { setPending(false); }
  };
  if (!data) return <p role="status">{error ?? "Checking processing settings…"}{error && <button onClick={() => void reload()}>Retry</button>}</p>;
  const { status, whisper, offline, checked } = data;
  return <div className="view">
    <section data-surface="settings.privacy">
      <h2>processing</h2>
      <label className="switch-row">
        <span>Local only</span>
        <input type="checkbox" role="switch" aria-describedby="local-only-detail" checked={status.localOnly}
          disabled={pending} onChange={event => void switchMode(event.currentTarget.checked)} />
      </label>
      <p className="muted" id="local-only-detail">
        Keep speech, dictation cleanup and summaries on this computer. This switches remote speech to local models,
        disables remote cleanup and summaries, and cancels queued work that would send text elsewhere.
        Turning it off leaves those choices in place. Finish recording and any running imports or summaries before switching.
      </p>
      <p className="muted">Model downloads, calendar sync, updates and files you choose to share can still use the network.</p>
      {draft.feedback}
      {error && <p role="alert" className="error">{error}</p>}
      {!checked ? <p className="warn">Couldn’t check local models. Check Transcription before recording.</p>
        : !whisper && <p className="warn">{offline ? "A local dictation model is available. " : ""}
          Install a local speech model for {offline ? "windowed meetings" : "dictation and meetings"}.
          Local only never switches to a cloud provider.</p>}
      <div className="action-row">
        <button type="button" onClick={() => onGoTo("transcription")}>Speech models</button>
        <button type="button" onClick={() => onGoTo("local-llm")}>Local text models</button>
      </div>
    </section>
    <HomePrivacy />
    <section className="privacy-workflows">
      <h2>where your content goes</h2>
      <p className="muted">Hybrid combines on-device and external processing. Cloud includes servers on your network.</p>
      {([["dictation", "Dictation"], ["meeting", "Meetings"], ["import", "Imports"], ["summary", "Manual summaries"]] as const)
        .map(([workflow, name]) => <div className="row" key={workflow}>
          <span className="row-label">{name}</span>
          <div className="row-value"><ProcessingDisclosure value={processingFor(workflow, status)} /></div>
        </div>)}
      <p className="muted">These are the saved destinations. If a meeting has no saved provider, review the selection in Meetings before you start.</p>
    </section>
  </div>;
}
