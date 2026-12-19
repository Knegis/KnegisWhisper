import { type NoteRecordingState } from "../../lib/ipc";

function recordingMessage(state: NoteRecordingState): string | null {
  switch (state.status) {
    case "deleted": return "The recording was deleted after transcribing, as chosen for this meeting.";
    case "deleted-update-failed": return "The recording file is gone, but its attachment still needs cleanup.";
    case "kept-incomplete": return "This meeting was set to delete its recording after transcribing. It was kept because the saved transcript may be incomplete.";
    case "kept-untranscribed": return "This meeting was set to delete its recording after transcribing. It was kept because nothing was transcribed from it.";
    default: return state.canRetry ? "The recording is still attached. Its requested deletion has not completed." : null;
  }
}

export function RecordingDisposition({ state, readOnly, busy, onRetry, error }: {
  state: NoteRecordingState | null;
  readOnly: boolean;
  busy: boolean;
  onRetry: () => void;
  error: string | null;
}) {
  if (!state) return null;
  const line = recordingMessage(state);
  if (!line) return null;
  return <div className="recording-disposition" role="status">
    <p>{line}</p>
    {state.error && <p>{state.error}</p>}
    {state.canRetry && <button type="button" disabled={readOnly || busy} onClick={onRetry}>
      {busy ? "Retrying deletion…" : "Retry deletion"}
    </button>}
    {state.canRetry && error && <p className="error" role="alert">{error}</p>}
  </div>;
}
