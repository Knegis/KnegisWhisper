import type { LocalStatus, SherpaStatus, SpeechSetupOptions } from "../generated/ipc-types.js";
import { PROVIDER_REGISTRY, type ProviderRegistry } from "../generated/providers.js";

const registry: ProviderRegistry = PROVIDER_REGISTRY;

export type LocalChoice = Pick<LocalStatus, "serverInstalled" | "runningModel"> & {
  models: ReadonlyArray<Pick<LocalStatus["models"][number], "id" | "installed">>;
};
type OfflineChoice = Pick<SherpaStatus, "cliInstalled" | "selected"> & {
  models: ReadonlyArray<Pick<SherpaStatus["models"][number], "id" | "installed" | "usedFor">>;
};

/** A saved destination alone says nothing about a usable model. A selected
 * Parakeet overrides even a running Whisper server, just as on the hotkey. */
export function localChoiceReady(local: LocalChoice, offline: OfflineChoice, remembered: string | null): boolean {
  if (offline.selected !== null) {
    return offline.cliInstalled && offline.models.some(m => m.id === offline.selected && m.installed && m.usedFor === "dictation");
  }
  return local.serverInstalled && local.models.some(m => m.id === (local.runningModel ?? remembered) && m.installed);
}

export type Recommendation = {
  id: string;
  name: string;
  reason: string;
  runtimeBytes: number;
  modelBytes: number;
  total: number;
};

/** Keep the first installation small. Auto-detect and multilingual choices
 * need a general model. The KB models are offered only for Swedish alone. */
export function recommendSpeech(
  options: SpeechSetupOptions | null, local: LocalChoice, languages: readonly string[],
): Recommendation | null {
  if (!options || options.runtimeBytes === null) return null;
  const swedish = languages.length === 1 && languages[0] === "sv";
  const small = options.cpuThreads < 4;
  const sizes = small ? ["tiny", "base"] : ["base", "tiny"];
  const choices = swedish ? [...sizes.map(size => "kb-whisper-" + size), ...sizes] : sizes;
  const installed = choices.find(id => local.models.some(model => model.id === id && model.installed));
  const entry = registry.localAsr.whisper.find(model => model.id === (installed ?? choices[0]));
  if (!entry?.expectedSizeBytes || !entry.sha256) return null;
  const runtimeBytes = local.serverInstalled ? 0 : options.runtimeBytes;
  const modelBytes = installed ? 0 : entry.expectedSizeBytes;
  const name = entry.id.startsWith("kb-") ? entry.name : "Whisper " + entry.name;
  const reason = installed ? "This model is already installed."
    : (swedish ? "Tuned for Swedish." : "Supports multiple languages.") +
      (small ? " Uses less CPU on this computer." : " Balances speed and accuracy on this computer.");
  return { id: entry.id, name, reason, runtimeBytes, modelBytes, total: runtimeBytes + modelBytes };
}

export function downloadSize(bytes: number): string {
  return bytes === 0 ? "installed" : (bytes / 1_000_000).toFixed(1) + " MB";
}
