import { enrollKnownVoice } from "../../lib/ipc";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  attachNoteRecording,
  getNoteRecording,
  getNoteRecordingState,
  retryNoteRecordingDeletion,
  type NoteRecordingState,
  getNoteSpeakerLabels,
  onNoteSpeakerLabelsChanged,
  type SpeakerLabelState,
  getNoteSpeakerSuggestions,
  getNoteTranscriptRows,
  renameNoteSpeaker,
  setNoteLinesSpeaker,
  type MoveTarget,
  type TranscriptRow,
} from "../../lib/ipc";
import { asShown } from "../../lib/speakerMoves";
import { message } from "../../lib/useRefresh";
import { type RecordingPlayerHandle } from "../RecordingPlayer";
import type { RefObject } from "react";
import { ReadScope } from "../../lib/readScope";
import { listenUntilDisposed } from "../../lib/tauriEvents";

/** Rows, attachments and provider labels all refer to this note instance.
 * NoteWorkspace remounts on a note switch or an explicit reload. */
export function useNoteTranscript(
  noteId: number, flush: () => Promise<void>, playerRef: RefObject<RecordingPlayerHandle | null>,
) {
  const [transcript, setTranscript] = useState<{
    rows: Awaited<ReturnType<typeof getNoteTranscriptRows>>;
    recording: Awaited<ReturnType<typeof getNoteRecording>>;
    suggestions: string[];
  } | null>(null);
  const [transcriptError, setTranscriptError] = useState<string | null>(null);
  const [attaching, setAttaching] = useState(false);
  const [attachmentError, setAttachmentError] = useState<string | null>(null);
  const [recordingState, setRecordingState] = useState<NoteRecordingState | null>(null);
  const [retryingDeletion, setRetryingDeletion] = useState(false);
  const [speakerLabels, setSpeakerLabels] = useState<SpeakerLabelState | null>(null);
  const [speakerLabelsBusy, setSpeakerLabelsBusy] = useState(false);
  const [speakerLabelsError, setSpeakerLabelsError] = useState<string | null>(null);
  const [reads] = useState(() => new ReadScope());
  const [labels] = useState(() => new ReadScope());
  const [lifetime] = useState(() => new ReadScope());
  const active = useRef<() => boolean>(() => false);
  const labelAction = useRef(false);
  const editingRecording = useRef(false);
  useEffect(() => {
    active.current = lifetime.next();
    return () => { lifetime.invalidate(); reads.invalidate(); labels.invalidate(); };
  }, [lifetime, reads, labels]);

  const loadTranscript = useCallback(async (rethrow = false) => {
    if (!active.current()) return;
    const valid = reads.next();
    setTranscriptError(null);
    try {
      const [rows, recording, suggestions, disposition] = await Promise.all([
        getNoteTranscriptRows(noteId, valid), getNoteRecording(noteId),
        getNoteSpeakerSuggestions(noteId), getNoteRecordingState(noteId),
      ]);
      if (!valid()) return;
      const removed = disposition?.status === "deleted-update-failed" || disposition?.status === "deleted";
      setRecordingState(disposition);
      setTranscript({ rows, recording: removed ? null : recording, suggestions });
    } catch (cause) {
      if (!valid()) return;
      if (rethrow) throw cause;
      setTranscriptError(message(cause));
    }
  }, [noteId, reads]);

  useEffect(() => {
    const loadLabels = async (changed: boolean) => {
      const valid = labels.next();
      try {
        const status = await getNoteSpeakerLabels(noteId);
        if (!valid()) return;
        setSpeakerLabels(status);
        if (changed) void loadTranscript();
      } catch {
        // Label state is optional. A failed transcript read has its own retry.
        if (valid() && changed) void loadTranscript();
      }
    };
    void loadTranscript();
    void loadLabels(false);
    return listenUntilDisposed(onNoteSpeakerLabelsChanged, id => {
      if (id === noteId) void loadLabels(true);
    }, cause => setSpeakerLabelsError(message(cause)));
  }, [noteId, loadTranscript, labels]);

  const actOnSpeakerLabels = async (work: (id: number) => Promise<SpeakerLabelState | null>) => {
    if (labelAction.current) return;
    labelAction.current = true;
    const valid = labels.next();
    const mounted = active.current;
    setSpeakerLabelsBusy(true);
    setSpeakerLabelsError(null);
    try {
      const next = await work(noteId);
      if (valid()) { setSpeakerLabels(next); void loadTranscript(); }
    } catch (cause) {
      if (valid()) setSpeakerLabelsError(message(cause));
    } finally {
      labelAction.current = false;
      if (mounted()) setSpeakerLabelsBusy(false);
    }
  };

  const updateRecording = async (remove: boolean) => {
    if (editingRecording.current) return;
    const mounted = active.current;
    editingRecording.current = true;
    const setPending = remove ? setRetryingDeletion : setAttaching;
    setPending(true);
    setAttachmentError(null);
    try {
      if (remove) {
        playerRef.current?.pause();
        await flush();
        if (!mounted()) return;
        const next = await retryNoteRecordingDeletion(noteId);
        if (!mounted()) return;
        reads.invalidate();
        setRecordingState(next);
        if (next.status === "deleted" || next.status === "deleted-update-failed") {
          setTranscript(previous => previous && { ...previous, recording: null });
        }
        await loadTranscript();
      } else {
        const recording = await attachNoteRecording(noteId);
        if (!mounted() || !recording) return;
        reads.invalidate();
        setRecordingState(null);
        setTranscript(previous => previous && { ...previous, recording });
        await loadTranscript();
      }
    } catch (cause) {
      if (mounted()) setAttachmentError(message(cause));
    } finally {
      editingRecording.current = false;
      if (mounted()) setPending(false);
    }
  };

  const renameSpeaker = useCallback(async (speakerId: string, name: string, remember = false, replaceId: number | null = null) => {
    if (remember && name.trim()) await enrollKnownVoice(noteId, speakerId, name, replaceId);
    else await renameNoteSpeaker(noteId, speakerId, name);
    // Rust resolves display names for both rows and export; reload those rows after each edit.
    if (active.current()) await loadTranscript(true);
  }, [noteId, loadTranscript]);
  const moveLines = useCallback(async (lines: readonly TranscriptRow[], to: MoveTarget) => {
    try {
      await setNoteLinesSpeaker(noteId, asShown(lines), to);
    } finally {
      // A lost reply can follow a committed move. Reread even then. If the
      // read fails, Retry must refresh the rows without submitting another move.
      if (active.current()) await loadTranscript();
    }
  }, [noteId, loadTranscript]);
  return { transcript, transcriptError, loadTranscript, renameSpeaker, moveLines, recordingState, attaching, attachmentError,
    attachRecording: () => updateRecording(false), retryingDeletion, retryDeletion: () => updateRecording(true),
    speakerLabels, speakerLabelsBusy, speakerLabelsError, actOnSpeakerLabels };
}
