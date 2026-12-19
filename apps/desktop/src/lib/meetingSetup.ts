import {
  getDiarizationStatus, getLocalStatus, getMeetingDeleteRecordings, getMeetingKeyterms, getMeetingLanguage,
  getMeetingLocalModel, getMeetingProvider, getMeetingProviders, getSherpaStatus,
  setMeetingLocalModel, setMeetingProvider,
} from "./ipc";
import { selectProvider, type ProviderChoice } from "./meetingProvider";
import { useMeetingReviewFor } from "./useMeetingReview";

/** Shared prerequisites only. Optional panels load independently of Start. */
export async function meetingPreferences() {
  const [providers, language, keyterms, provider, deleteRecordings] = await Promise.all([
    getMeetingProviders(), getMeetingLanguage(), getMeetingKeyterms(), getMeetingProvider(), getMeetingDeleteRecordings(),
  ]);
  return { providers, language, keyterms, provider, deleteRecordings };
}

export async function meetingSettings() {
  const [preferences, diarization] = await Promise.all([meetingPreferences(), getDiarizationStatus()]);
  return { ...preferences, diarization };
}

export async function meetingEngines() {
  const [local, sherpa, chosen] = await Promise.all([getLocalStatus(), getSherpaStatus(), getMeetingLocalModel()]);
  return { local, sherpa, chosen };
}

export function useProviderReview(
  data: Awaited<ReturnType<typeof meetingPreferences>> | null,
  chosen: string | null = null,
  language: string | null = null,
) {
  const providers = data?.providers ?? [];
  const usable = providers.filter(p => p.availability.state === "available");
  const { selected, savedUnusable } = selectProvider(chosen, data?.provider ?? null, usable.map(p => p.id));
  const result = useMeetingReviewFor(selected, language ?? data?.language ?? "", data?.keyterms.join("\n") ?? "");
  return {
    usable, selected, savedUnusable,
    selectedProvider: providers.find(p => p.id === selected) ?? null,
    savedProvider: savedUnusable ? providers.find(p => p.id === savedUnusable) ?? null : null,
    review: result.current ? result.review : null,
    reviewCurrent: result.current,
  };
}

/** A local menu row writes the model before switching routes. The model
 * change is durable even if choosing the route then fails. */
export async function applyMeetingChoice(plan: ProviderChoice, reloadModels: () => Promise<void>) {
  if (plan.model !== undefined) {
    await setMeetingLocalModel(plan.model);
    await reloadModels();
  }
  if (plan.provider !== undefined) await setMeetingProvider(plan.provider);
}
