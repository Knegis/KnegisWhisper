import type { LocalStatus, RecognitionJob } from "../generated/ipc-types.js";
import { LANGUAGES } from "./controlBar.js";

export function supportedLanguage(model: string, code: string): boolean {
  return LANGUAGES.some(([key]) => key === code) && (!model.startsWith("kb-whisper-") || code === "sv");
}

export function modelOptions(local: LocalStatus | null, language: string) {
  if (!local?.serverInstalled) return [];
  return local.models.filter(m => m.installed && (!language || supportedLanguage(m.id, language)))
    .sort((a, b) => Number(b.id === local.runningModel) - Number(a.id === local.runningModel)
      || Number(b.recommended) - Number(a.recommended));
}

const failures: Record<string, string> = {
  empty: "No speech was recognized. Check Replay and the spoken language.",
  recording: "The original recording could not be read. Check Replay.",
  model: "The local speech model could not start. Check Transcription settings or wait for other work to finish.",
  "too-large": "This result is too large to open safely.",
  invalid: "The speech model returned unusable timings.",
  changed: "The transcript, speakers or recording changed. Start again from the current version.",
  processing: "Recognition could not finish. Check local model setup and try again.",
};

export function jobMessage(job: RecognitionJob | null) {
  if (!job) return "";
  const language = LANGUAGES.find(([id]) => id === job.language)?.[1] ?? job.language;
  switch (job.stage) {
    case "ready": return language + " transcript ready for review.";
    case "processing": return "Recognizing " + language + " speech on this computer…";
    case "failed": return failures[job.reason ?? ""] ?? "Recognition failed. Try again.";
    case "interrupted": return "Recognition was interrupted. You can start again.";
    case "succeeded": return "Transcript replaced using " + language + ". Check the summary against the new transcript.";
    case "cancelled": return "The proposed change was cancelled.";
    default: return "Refresh to check recognition status.";
  }
}

export function reviewTime(seconds: number) {
  const whole = Math.max(0, Math.floor(seconds));
  return Math.floor(whole / 60) + ":" + String(whole % 60).padStart(2, "0");
}
