/** First dictation, KNEG-329 and KNEG-653. Opening the guide never starts
 * an installation or contacts a transcription service. */

import { useState } from "react";
import { RecommendedSpeech, type SetupContext } from "./RecommendedSpeech";

import type { RouteChoice } from "../lib/dictationRoute";
import { checkMicrophone, type MicrophoneCheck, type ProviderSummary, type RouteReport } from "../lib/ipc";
import { MICROPHONE_CHECK_LISTENING, microphoneCheckLine } from "../lib/meetingView";
import { closeLabel, routeStep, serviceOffer, stepsDone } from "../lib/setupGuide";
import { message } from "../lib/useRefresh";
import { FailureLine } from "./FailureLine";
import { Keycaps } from "./Keycaps";
import { LevelMeter } from "./LevelMeter";
import { ProviderKeyForm } from "./ProviderKeyForm";

export function SetupGuide({
  route,
  providers,
  choices,
  pressable,
  tried,
  canInsert,
  onOpenTranscription,
  onUseService,
  onKeySaved,
  onClose,
  localReady,
  holdShortcut,
  localOnly,
  settingUp,
  ...setup
}: SetupContext & {
  localReady: boolean;
  localOnly: boolean;
  holdShortcut: boolean;
  settingUp: boolean;
  route: RouteReport;
  providers: readonly ProviderSummary[];
  choices: ReadonlyMap<string, RouteChoice>;
  /** The dictation shortcut as it can be pressed, for the keycaps. Empty when none works. */
  pressable: readonly string[];
  /** The text of a dictation made since the page opened, or `null`. */
  tried: string | null;
  /** Whether this platform can type into other applications at all. */
  canInsert: boolean;
  /** Go to Settings > Transcription to install a local model or finish a service's setup. */
  onOpenTranscription: () => void;
  /** Point dictation at a service that has a key. */
  onUseService: (providerId: string) => void;
  /** A key was saved or removed: re-read what the page shows. */
  onKeySaved: () => void | Promise<void>;
  /** Finished or skipped. */
  onClose: () => void;
}) {
  const where = routeStep(route, providers, localReady);
  const [change, setChange] = useState(false);
  // Services a key could make usable; one whose client is not built is left out.
  const services = providers.filter((p) => p.dispatch.state !== "needs-client");
  const inUse = route.isLocal ? null : (providers.find((p) => p.id === route.destination)?.id ?? null);
  const [picked, setPicked] = useState<string | null>(null);
  const service = services.find((p) => p.id === (picked ?? inUse ?? "")) ?? null;
  const offer = service ? serviceOffer(service, inUse, choices) : null;

  const [listening, setListening] = useState(false);
  const [check, setCheck] = useState<MicrophoneCheck | null>(null);
  const [checkProblem, setCheckProblem] = useState<string | null>(null);
  const testMicrophone = () => {
    setListening(true);
    setCheck(null);
    setCheckProblem(null);
    checkMicrophone()
      .then(setCheck)
      .catch((cause: unknown) => setCheckProblem(message(cause)))
      .finally(() => setListening(false));
  };

  const heard = check?.heard === true;
  const done = stepsDone(where, heard, tried !== null);

  return (
    <section className="setup-guide" aria-labelledby="setup-guide-title">
      <div className="setup-head">
        <div className="setup-heading">
          <h2 id="setup-guide-title" className="section-label">set up</h2>
          <p className="setup-intro">
            Three steps to your first dictation. Choose a destination before you start.
          </p>
        </div>
        <span className="setup-count" aria-label={`${done} of 3 steps done`}>{done} / 3</span>
      </div>

      <ol className="setup-steps">
        <li className="setup-step" data-done={where.done}>
          <span className="setup-number" aria-hidden="true">1</span>
          <div className="setup-body">
            <h3 className="setup-title">Where your speech becomes text</h3>
            <p className="setup-state">{where.line}</p>
            {where.done && !change ? (
              <button type="button" className="pill" onClick={() => setChange(true)}>Change setup</button>
            ) : (
              <div className="setup-choices">
                <RecommendedSpeech {...setup} manual={onOpenTranscription} refresh={onKeySaved} />
                {localOnly ? <p className="muted">Local only is on. Cloud services are disabled in Privacy.</p> : services.length > 0 ? (
                  <details>
                  <summary>Set up a cloud service</summary>
                  <fieldset aria-label="Cloud setup" className="setup-choice" disabled={settingUp || setup.held}>
                    <p className="muted">Nothing to install. Your audio is sent to the service you pick, with a key from your account there.</p>
                    <select
                      aria-label="Cloud service"
                      value={service?.id ?? ""}
                      onChange={(e) => setPicked(e.target.value === "" ? null : e.target.value)}
                    >
                      <option value="">Choose a service</option>
                      {services.map((p) => (
                        <option key={p.id} value={p.id}>{p.name}</option>
                      ))}
                    </select>
                    {service ? (
                      <ProviderKeyForm slot={service.credentialSlot} name={service.name} stored={service.configured} onSaved={onKeySaved} />
                    ) : null}
                    {service && offer?.kind === "use" ? (
                      <button type="button" className="pill" onClick={() => onUseService(service.id)}>
                        {`Use ${service.name} for dictation`}
                      </button>
                    ) : offer?.kind === "settings" ? (
                      <>
                        <p className="muted">{offer.line}</p>
                        <button type="button" className="pill" onClick={onOpenTranscription}>
                          Open Transcription settings
                        </button>
                      </>
                    ) : null}
                  </fieldset>
                  </details>
                ) : null}
              </div>
            )}
          </div>
        </li>

        <li className="setup-step" data-done={heard}>
          <span className="setup-number" aria-hidden="true">2</span>
          <div className="setup-body">
            <h3 className="setup-title">Your microphone</h3>
            {listening ? (
              <>
                <p className="setup-state" role="status">{MICROPHONE_CHECK_LISTENING}</p>
                <LevelMeter session="microphone-check" source="microphone" segments={9} className="level-wave" />
              </>
            ) : check ? (
              <p className="setup-state" role="status">{microphoneCheckLine(check)}</p>
            ) : (
              <p className="setup-state">A five-second check that it hears you. Nothing is recorded and nothing is sent.</p>
            )}
            {checkProblem ? <FailureLine text="The microphone couldn't be checked." detail={checkProblem} /> : null}
            <button type="button" className="pill" disabled={listening || setup.held} onClick={testMicrophone}>
              {listening ? "Listening…" : check ? "Test again" : "Test the microphone"}
            </button>
          </div>
        </li>

        <li className="setup-step" data-done={tried !== null}>
          <span className="setup-number" aria-hidden="true">3</span>
          <div className="setup-body">
            <h3 className="setup-title">Try it</h3>
            {where.done ? (
              <p className="setup-state">
                {pressable.length > 0 ? (
                  <>
                    {canInsert && "Click in a blank document in another app, such as Notepad. "}
                    {holdShortcut ? "Hold" : "Press"} <Keycaps accelerators={[...pressable]} />, say a sentence,
                    {holdShortcut ? " then release the shortcut." : " then press it again."}
                    {canInsert ? " Check that the words appear there." : " Your words appear here."}
                  </>
                ) : (
                  <>Press Start dictation below, say a sentence, and press Stop. Set up a shortcut in Settings to practice in another app.</>
                )}
              </p>
            ) : (
              <p className="setup-state">Once step 1 is done, a first dictation can be made here.</p>
            )}
            <p className={tried === null ? "setup-sample setup-sample-empty" : "setup-sample"} role="status">
              {tried ?? "Your words appear here."}
            </p>
          </div>
        </li>
      </ol>

      <div className="setup-foot">
        <button type="button" className={done === 3 ? "action-iris" : "pill"} onClick={onClose}>
          {closeLabel(done)}
        </button>
        {done === 3 ? null : <span className="muted">Everything here is also under Settings.</span>}
      </div>
    </section>
  );
}
