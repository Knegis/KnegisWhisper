/**
 * These actions deleted stored data on one press, with no undo, so they ask first.
 * `history_clear` deletes every row in transcriptions, though Dictation lists at
 * most twenty. `calendar_disconnect` removes the stored sign-in, events, calendars
 * and sync record, leaving notes and allowing reconnection. `known_voice_delete`
 * removes the speaker_profiles row; names already saved in notes remain.
 */
export function clearHistoryQuestion(): string {
  return "Clear dictation history? Every saved dictation is deleted from this computer, not only the ones listed here. This can't be undone.";
}

export function disconnectCalendarQuestion(label: string, email: string): string {
  return `Disconnect ${label}? The sign-in for ${email} and the events copied from it are removed from this computer. Your notes aren't changed, and you can connect again.`;
}

export function forgetVoiceQuestion(name: string): string {
  return `Forget the voice “${name}”? Its voice data is deleted from this computer, so this person is no longer named automatically in new meetings. Names already saved in notes stay.`;
}
