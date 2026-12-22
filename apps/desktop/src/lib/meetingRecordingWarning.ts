/** A saved transcript must not imply that its recording can be played. */
export function meetingRecordingWarning(recordingAttached: boolean, recoveryCompletesNote: boolean): string | null {
  if (recordingAttached) return null;
  return recoveryCompletesNote
    ? "The recording couldn't be added to this note, so it has no playback, summary or speaker labels yet. " +
        "Your note and recording were kept. Press Recover on this recording to add it to the same note."
    : "Recording attachment failed, so playback is unavailable for this note. " +
        "Your note and recording were kept. Open the note, choose “Attach recording…”, " +
        "and select the recording at the path shown here to restore playback.";
}
