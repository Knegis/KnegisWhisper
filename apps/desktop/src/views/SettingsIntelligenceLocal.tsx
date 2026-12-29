/**
 * Settings > Intelligence > Local — the llama.cpp server.
 *
 * The screen has one job the cloud screens do not: **make the cost visible
 * before anyone commits to it.** The recommended model is 5.9 GB. A row that
 * says only "Install" is a row that starts a twenty-minute download from a
 * single click, and the current whisper install path — 148 MB, one button, no
 * size — got away with that only because of the scale.
 *
 * So every model shows its size before the button, progress shows bytes while
 * it runs, and the server's five-minute idle stop is stated rather than being a
 * surprise when a chat is slow after lunch.
 *
 * The same rule now covers the other thing that is easy to leave implied: **how
 * the bytes will be checked.** Every row says so before the button, and *checksum
 * verified* and *checksum verified against the publisher's own* are different
 * sentences because they are different guarantees. See `LOCAL_LLM_PINS` in
 * `tools/integration-audit/generate-provider-registry.mjs`. Since KNEG-343 a
 * row's Details says which, and its line says "verified" for both.
 *
 * And it covers the third thing, which is *when*. A row used to say "Installed"
 * and mean only that a path existed — so a model corrupted months after a clean
 * install looked exactly like one checked five minutes ago. `ggufIntegrityLabel`
 * now says which of those it is, with a fourth answer for the models installed
 * before any of this existed: nothing is recorded about them, and that is
 * rendered as nothing rather than as either good news or bad. The **Check the
 * file** button is the only thing on this screen that actually hashes a file,
 * and it says how long that will take before it starts. KNEG-107.
 *
 * # In plain words (KNEG-343)
 *
 * What a person needs is in view: the size, whether it is installed, a finding
 * that asks them to do something, and that nothing leaves this computer. Model
 * ids, the quantisation, the context length, checksums, the port and the
 * folder are under each row's Details or the page's Technical details. The
 * server is "the text engine".
 */

import { listenUntilDisposed } from "../lib/tauriEvents";
import { useCallback, useEffect, useRef, useState } from "react";

import { FailureLine } from "../components/FailureLine";
import { LearnMore } from "../components/LearnMore";
import { Row } from "../components/Row";
import { PROVIDER_REGISTRY } from "../generated/providers";
import { textModelSections } from "../lib/textModels";
import {
  downloadCheckPlain,
  freshnessLabel,
  ggufIntegrityLabel,
  llmProgressLabel,
  recheckOutcomeLabel,
  refreshOutcomeLabel,
  size,
  verificationLabel,
  type Plain,
} from "../lib/labels";
import { askConfirm } from "../components/ConfirmDialog";
import {
  getSemanticStatus,
  installSemanticModel,
  onSemanticChanged,
  removeSemanticModel,
  setSemanticSearchEnabled,
  type SemanticStatus,
} from "../lib/ipc";
import {
  getLocalLlmStatus,
  installLocalLlm,
  onLocalLlmProgress,
  recheckLocalLlmModel,
  refreshLocalLlmServer,
  startLocalLlm,
  stopLocalLlm,
  type LocalLlmModelStatus,
} from "../lib/ipc";
import { message, useRefresh } from "../lib/useRefresh";
import { useTauriEvent } from "../lib/useTauriEvent";

/** A family id to its name, from the registry: "openai-oss" is "OpenAI" to a reader. */
const FAMILY = new Map<string, string>(PROVIDER_REGISTRY.localLlm.map((family) => [family.id, family.name]));

export function SettingsIntelligenceLocal() {
  const load = useCallback(() => getLocalLlmStatus(), []);
  const { data, error, refusal, reload, guard } = useRefresh(load);
  const [progress, setProgress] = useState<string | null>(null);
  /**
   * What the last re-hash found, and the caveat that came with it.
   *
   * Kept beside the row rather than folded into `progress`, because a mismatch
   * is a finding somebody has to read and decide about — putting it in the line
   * that install progress overwrites would let the most important sentence on
   * this screen be replaced by "Downloading…".
   */
  const [checked, setChecked] = useState<{
    id: string;
    text: string;
    detail: string;
    caveat?: string | undefined;
    failed?: boolean;
  } | null>(null);
  /** Which model is being hashed, so its button can say so and not restart. */
  const [checking, setChecking] = useState<string | null>(null);
  /** What the last press of the text-engine button did. */
  const [refreshed, setRefreshed] = useState<(Plain & { problem: boolean }) | null>(null);

  // The progress event carries a model's id; the line names it, from the list
  // as it was last read. Subscribed once: the handler reads this render's list,
  // so a reload does not resubscribe the listener (KNEG-608).
  useTauriEvent(onLocalLlmProgress, (p) => {
    const nameOf = (id: string) => data?.models.find((m) => m.id === id)?.name ?? id;
    setProgress(llmProgressLabel(p, nameOf));
    if (p.stage === "done" || p.stage === "stopped-when-idle") void reload();
  });

  /** What is typed in the catalogue's search. */
  const [query, setQuery] = useState("");

  if (!data) {
    return (
      <div className="view">
        {error ? <FailureLine text="This page couldn't load." detail={error} /> : <p className="muted">Loading…</p>}
      </div>
    );
  }

  const running = data.port !== null;
  const runningName = data.models.find((m) => m.id === data.runningModel)?.name ?? data.runningModel;
  const freshness = freshnessLabel(data.serverFreshness);
  const parts = textModelSections(data.models, data.runningModel, query, (id) => FAMILY.get(id) ?? id);

  /**
   * Hash one model's files, on request.
   *
   * Not routed through `guard`, which is for mutations whose only interesting
   * outcome is "it worked or it threw". A re-check has a third outcome that is
   * neither — the file does not match — and that one has to reach the screen as
   * a finding rather than as a red error line.
   */
  const recheck = async (id: string) => {
    setChecking(id);
    setChecked(null);
    try {
      const outcome = await recheckLocalLlmModel(id);
      setChecked({ id, ...recheckOutcomeLabel(outcome), failed: outcome.outcome === "mismatched" });
      // The record beside the file has just been rewritten or removed, so the
      // row's own state is now stale.
      await reload();
    } catch (e) {
      setChecked({
        id,
        text: "Couldn't check the file.",
        detail: message(e),
        failed: true,
      });
    } finally {
      setChecking(null);
    }
  };

  const modelRow = (m: LocalLlmModelStatus) => {
    const installed = m.integrity.state !== "not-installed";
    const state = ggufIntegrityLabel(m.integrity);
    const draftState = m.draft ? ggufIntegrityLabel(m.draft.integrity) : null;
    // The two states that ask the reader to do something are warnings.
    const asks = m.integrity.state === "changed" || m.integrity.state === "failed-recheck";

    return (
      <li key={m.id} className="text-model">
        <span className="text-model-art" aria-hidden="true"><span /></span>
        <div className="text-model-body">
        <span className="text-model-name">{m.name}</span>
        <span className="engine-card-chips">
          <span className="model-chip">{size(m.sizeBytes)}</span>
          {m.recommended ? <span className="model-chip" data-tone="recommended">recommended</span> : null}
        </span>
        {/* Before the button, for the same reason the size is: a guarantee
            nobody was told about is a guarantee nobody can weigh. */}
        {installed ? null : <em className="row-detail">{downloadCheckPlain(m.verifiedBy)}</em>}
        {installed ? (
          <em className={asks ? "row-detail warn" : "row-detail"}>{state.text}</em>
        ) : null}
        <LearnMore summary="Details">
          <p>
            Model id <code>{m.id}</code>, from the {FAMILY.get(m.provider) ?? m.provider} family
            {m.quantization ? `, quantised as ${m.quantization}` : ""}
            {m.contextLength ? `, with a ${(m.contextLength / 1024).toFixed(0)}k context` : ""}
            {m.supportsThinking ? ", and it can reason step by step before it answers" : ""}.
          </p>
          <p>How the download is checked: {verificationLabel(m.verifiedBy)}.</p>
          {installed ? <p>{state.detail}.</p> : null}
          {installed && state.caveat ? <p>{state.caveat}</p> : null}
          {m.draft ? (
            <p>
              It comes with a smaller helper model that makes replies faster,{" "}
              {size(m.draft.sizeBytes)}
              {m.draft.integrity.state === "not-installed"
                ? ", downloaded with the model"
                : ` (${draftState?.text.toLowerCase() ?? ""})`}
              {m.draft.verifiedBy === m.verifiedBy
                ? "."
                : `; ${verificationLabel(m.draft.verifiedBy)}.`}
            </p>
          ) : null}
        </LearnMore>
        <div className="action-row text-model-actions">
        {installed ? (
          <>
            <button
              type="button"
              onClick={() => {
                void guard(() => startLocalLlm(m.id));
              }}
            >
              {data.runningModel === m.id ? "Restart" : "Use this model"}
            </button>
            <button
              type="button"
              disabled={checking !== null}
              onClick={() => {
                void recheck(m.id);
              }}
            >
              {/* The cost is in the label, exactly as the download size is: this
                  reads the whole file back, and a button that looks free but
                  takes a minute on a 20 GB model reads as a hang. */}
              {checking === m.id
                ? "Reading the whole file…"
                : `Check the file (reads ${size(m.sizeBytes)})`}
            </button>
            {running && data.runningModel === m.id ? (
              <button
                type="button"
                onClick={() => {
                  void guard(stopLocalLlm);
                }}
              >
                Stop the model
              </button>
            ) : null}
          </>
        ) : (
          <button
            type="button"
            onClick={() => {
              // Said before it starts, because the number is the decision.
              setProgress(`Starting a ${size(m.sizeBytes)} download…`);
              void guard(() => installLocalLlm(m.id));
            }}
          >
            Install ({size(m.sizeBytes)})
          </button>
        )}
        </div>
        {checked?.id === m.id ? (
          <>
            <em className={checked.failed ? "row-detail warn" : "row-detail"} role="status">
              {checked.text}
            </em>
            <LearnMore summary="What the check found">
              <p>{checked.detail}</p>
              {checked.caveat ? <p>{checked.caveat}</p> : null}
            </LearnMore>
          </>
        ) : null}
        </div>
      </li>
    );
  };

  return (
    <div className="view">
      {error ? <FailureLine text="That didn't work." detail={error} refusal={refusal} /> : null}

      <section data-surface="settings.intelligence.local">
        <h2>on this computer</h2>

        {data.availability.state === "not-published" ? (
          <div className="local-hero">
            <div className="local-hero-art" aria-hidden="true">
              <span className="local-hero-shadow" />
              <span className="local-hero-sphere" />
            </div>
            <span className="local-hero-label">Availability</span>
            <p className="local-hero-state">Not available on this computer yet</p>
            <LearnMore summary="Why">
              <p>{data.availability.reason}</p>
              <p>{data.availability.tracking}</p>
            </LearnMore>
          </div>
        ) : (
          <>
            <p className="muted">
              A model that runs on this computer. Nothing you type or dictate
              leaves this computer, and no key is needed. These models are large,
              several gigabytes each, and on a computer without a graphics card
              the largest are slower than a cloud service.
            </p>

            {progress ? <Row label="Progress" value={progress} /> : null}

            {/*
              Installed, then recommended, then the catalogue behind a fold
              and a search (KNEG-573). It was every model in registry order,
              under the engine's own controls, with the installed one wherever
              its family fell. "Recommended" is the registry's flag: nothing
              here is sized to this computer, and the label does not say so.
            */}
            {parts.installed.length > 0 ? (
              <>
                <p className="model-group-label">Installed</p>
                <ul className="text-models">{parts.installed.map(modelRow)}</ul>
              </>
            ) : null}
            {parts.recommended.length > 0 ? (
              <>
                <p className="model-group-label">{parts.installed.length > 0 ? "Recommended" : "Recommended to start with"}</p>
                <ul className="text-models">{parts.recommended.map(modelRow)}</ul>
              </>
            ) : null}
            {parts.rest > 0 ? (
              <LearnMore summary={`All models (${parts.rest} more)`}>
                <div className="model-filter">
                  <label htmlFor="text-model-search">Find a model</label>
                  <input
                    id="text-model-search"
                    type="search"
                    placeholder="Name or family"
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                  />
                </div>
                {parts.families.length === 0 ? (
                  <p className="muted">No model here matches “{query.trim()}”.</p>
                ) : (
                  parts.families.map((family) => (
                    <div key={family.id} className="text-model-family">
                      <p className="model-group-label">{family.name}</p>
                      <ul className="text-models">{family.models.map(modelRow)}</ul>
                    </div>
                  ))
                )}
              </LearnMore>
            ) : null}

            <h2>text engine</h2>

            <Row
              label="Text engine"
              value={
                <span className="model-chip" data-tone={running ? "installed" : "plain"}>
                  {running
                    ? "Running"
                    : data.serverInstalled
                      ? "Installed, not running"
                      : "Not installed"}
                </span>
              }
              detail={
                runningName
                  ? `using ${runningName}`
                  : running
                    ? undefined
                    : "installed with the first model"
              }
            />
            {/*
              Which build is installed, said out loud. "Installed" was the only
              thing this screen ever claimed about the server binary, and it
              stays true while the binary falls releases behind the manifest
              this application ships. `install` has written the record since
              KNEG-113 and nothing here read it. The three answers are kept
              apart — `unknown` is not a polite `stale` — and the button is
              offered for both, because pressing it is how either is settled.
            */}
            {freshness ? (
              <>
                <p className={data.serverFreshness.state === "stale" ? "caveat warn" : "muted"}>
                  {freshness.text}
                </p>
                {freshness.more ? (
                  <LearnMore summary="Which version">
                    <p>{freshness.more}</p>
                  </LearnMore>
                ) : null}
              </>
            ) : null}
            {data.serverFreshness.state !== "not-installed" ? (
              <>
                <button
                  type="button"
                  onClick={() => {
                    void guard(async () => {
                      // Said before it starts: this stops the server, and a
                      // loaded model is several gigabytes to reload.
                      setProgress("Replacing the text engine…");
                      const outcome = await refreshLocalLlmServer();
                      setRefreshed(refreshOutcomeLabel(outcome));
                      setProgress(null);
                    });
                  }}
                >
                  {data.serverFreshness.state === "current"
                    ? "Reinstall the text engine"
                    : "Update the text engine"}
                </button>
                {running ? (
                  <p className="caveat">
                    The model in use stops while the engine is replaced, then
                    loads again, which takes a while.
                  </p>
                ) : null}
              </>
            ) : null}
            {/*
              Always rendered, so a press fills a slot rather than growing the
              section under the pointer.
            */}
            <p
              className={refreshed?.problem ? "status-slot row-detail warn" : "status-slot row-detail"}
              role="status"
            >
              {refreshed?.text}
            </p>
            {refreshed?.more ? (
              <LearnMore summary="What was replaced">
                <p>{refreshed.more}</p>
              </LearnMore>
            ) : null}
            <Row
              label="When unused"
              value={`Unloaded after ${data.idleStopMinutes} minutes`}
              detail="to free the memory a model holds; the next request loads it again"
            />
            <LearnMore summary="Technical details">
              <p>
                The text engine is llama.cpp's server
                {running ? `, running on 127.0.0.1:${data.port}` : ""}.
                {data.installDir ? (
                  <>
                    {" "}
                    Models are kept in <code>{data.installDir}</code>.
                  </>
                ) : null}
              </p>
              <p>
                These are the builds that run on the processor. A build for a
                graphics card (CUDA, Vulkan or ROCm) is fifteen to twenty-five
                times the download, needs a matching driver, and fails at launch
                in a way that reads as a broken install rather than a missing
                runtime, so choosing one is left to whoever has the hardware to
                test it.
              </p>
            </LearnMore>

          </>
        )}
      </section>

      <SearchByMeaning />
    </div>
  );
}

/**
 * Search by meaning (KNEG-73): the model that reads transcript lines into
 * vectors, the switch, and how far the index has got. On this screen because
 * it is a model on this computer, installed and removed like the others. The
 * `search.semantic` writer is called from this file only (settings audit,
 * rule F).
 */
function SearchByMeaning() {
  const [status, setStatus] = useState<SemanticStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  // One status read at a time: an event that arrives during one asks for one
  // more after it, however many arrive.
  const reading = useRef<"idle" | "busy" | "again">("idle");
  const load = useCallback(async () => {
    if (reading.current !== "idle") { reading.current = "again"; return; }
    do {
      reading.current = "busy";
      try { setStatus(await getSemanticStatus()); } catch (cause) { setProblem(message(cause)); }
    } while ((reading.current as string) === "again");
    reading.current = "idle";
  }, []);
  useEffect(() => {
    void load();
    return listenUntilDisposed<void>(onSemanticChanged, () => { void load(); }, cause => setProblem(message(cause)));
  }, [load]);
  const act = async (work: () => Promise<void>) => {
    setBusy(true); setProblem(null);
    try { await work(); } catch (cause) { setProblem(message(cause)); }
    finally { setBusy(false); await load(); }
  };
  if (status === null) return problem ? <section><h2>search by meaning</h2><FailureLine text="Couldn't read search by meaning." detail={problem} /></section> : null;
  const { counts } = status;
  const installing = status.installing;
  return (
    <section data-meaning-search>
      <h2>search by meaning</h2>
      <p className="muted">
        Find what was said when you don't remember the words. With this on, the title bar's search also
        lists the transcript lines closest in meaning to what you type, in Swedish, English and other
        languages. A model on this computer reads each line once; nothing is sent anywhere.
      </p>
      {status.installed ? (
        <>
          <label className="switch-row">
            <span>Search by meaning</span>
            <input type="checkbox" role="switch" checked={status.enabled} disabled={busy}
              onChange={(event) => { const enabled = event.currentTarget.checked; void act(() => setSemanticSearchEnabled(enabled)); }} />
          </label>
          {status.enabled ? (
            <Row label="Lines read" value={counts.total === 0 ? "No transcripts yet" : counts.indexed >= counts.total ? `All ${counts.total.toLocaleString()} lines` : `${counts.indexed.toLocaleString()} of ${counts.total.toLocaleString()} lines`} />
          ) : null}
          <button type="button" disabled={busy} onClick={() => {
            void (async () => {
              if (!(await askConfirm(`Remove search by meaning? The model (${size(status.sizeBytes)}) and what it read are deleted from this computer. Your notes aren't changed.`, { confirm: "Remove", destructive: true }))) return;
              await act(removeSemanticModel);
            })();
          }}>Remove</button>
        </>
      ) : installing ? (
        <Row label="Progress" value={`Downloading ${size(installing[0])} of ${size(installing[1] ?? status.sizeBytes)}`} />
      ) : (
        <button type="button" disabled={busy} onClick={() => { void act(installSemanticModel); }}>
          Install ({size(status.sizeBytes)})
        </button>
      )}
      {status.error ? <FailureLine text="Search by meaning stopped." detail={status.error} /> : null}
      {problem ? <FailureLine text="That didn't work." detail={problem} /> : null}
      <LearnMore summary="About the model">
        <p>
          {status.modelName} (BAAI, MIT licence), {size(status.sizeBytes)}, pinned to one version and checked
          against its digest when it downloads. It runs in the same local server as the text models, only
          while it is reading or answering, and stops after a few idle minutes. What it keeps is a list of
          numbers per line, not the words.
        </p>
        <p>
          Results are ranked by closeness, and a line with none of your words can come first. Measured on a
          handful of English and Swedish questions, the line meant was first in five of eight and in the top
          two every time; treat the list as a place to look, not an answer.
        </p>
      </LearnMore>
    </section>
  );
}
