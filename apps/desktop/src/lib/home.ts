import { recordingFileLine } from "./meetingView.js";
import type { MeetingState, RecordingFile, UpcomingMeetings } from "../generated/ipc-types.js";

export function homeMeeting(state: MeetingState | null, file?: RecordingFile) {
  const unsaved = (file?.failing ?? null) !== null ? recordingFileLine(file) : null;
  switch (state) {
    case "idle": return { label: "Record a meeting", detail: "Check audio and language" };
    case "recording": return { label: "Return to meeting", detail: unsaved ?? "Recording in progress" };
    case "recording-without-transcript": return { label: "Return to meeting", detail: unsaved ?? "Recording without captions" };
    case "starting": return { label: "View meeting", detail: "Starting recording…" };
    case "finishing": return { label: "View meeting", detail: "Finishing the recording" };
    case "stalled": return { label: "Check meeting", detail: "The recording needs attention" };
    case null: return { label: "Open Meetings", detail: "Check recording status" };
  }
}

/** Ignore stale cached events from a disconnected provider, even if a
 * different account is still connected. This projection performs no sync. */
export function homeAgenda(upcoming: UpcomingMeetings | null, now: Date) {
  const providers = upcoming?.providers.filter(p => p.connected) ?? [];
  if (!providers.length || !upcoming) return null;
  const events = upcoming.events.filter(event => {
    const start = Date.parse(event.start);
    const end = Date.parse(event.end);
    return start < end && end > now.getTime() &&
      providers.some(p => p.provider === event.provider && p.selectedCalendars > 0);
  }).sort((a, b) => Date.parse(a.start) - Date.parse(b.start)).slice(0, 3);
  return { providers, events, hasCalendars: providers.some(p => p.selectedCalendars > 0) };
}
