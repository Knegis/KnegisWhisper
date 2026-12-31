import { MeetingRecap } from "./MeetingRecap";
import { LiveLanguageControl } from "../../components/LiveLanguageControl";
import { CalendarRecordingLine } from "../../components/MeetingPanel";
import { useFinalisationProgress } from "../../lib/useFinalisationProgress";
import { MeetingProgress } from "../../components/MeetingProgress";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { Chip } from "../../components/Chip";
import type { Disclosure } from "../../lib/processing";
import { ProcessingDisclosure } from "../../components/ProcessingDisclosure";
import { Icon } from "../../components/Icon";
import { LearnMore } from "../../components/LearnMore";
import { LevelMeter } from "../../components/LevelMeter";
import { formatClock } from "../../components/RecordingPlayer";
import { StatusNotice } from "../../components/StatusNotice";
import { timeOfDay } from "../../lib/dayGroups";
import { type MeetingOutcome, type MeetingState } from "../../lib/ipc";
import { meetingIsLive, meetingOutcomeLabel, meetingStateLabel } from "../../lib/labels";
import { type LiveRow } from "../../lib/liveTranscript";
import { meetingStatus } from "../../lib/meetingNotice";
import { elapsedLabel, liveMicrophone, speakerLabelsChip, recordedSources } from "../../lib/meetingView";
import type { MeetingStatus } from "../../lib/ipc";

type LiveProps = {
  current: MeetingState;
  status: MeetingStatus;
  statusView: ReturnType<typeof meetingStatus>;
  /** The audio can't be written to the disk right now. */
  unsaved: boolean;
  savedOutcome: Extract<MeetingOutcome, { outcome: "saved" }> | null;
  savedLabel: ReturnType<typeof meetingOutcomeLabel> | null;
  destination: string;
  liveTitle: string;
  startedAt: Date | null;
  liveClock: string | null;
  rows: readonly LiveRow[];
  notices: ReactNode;
  chips: ReactNode;
  footer: ReactNode;
  privacy: Disclosure;
  transcriberName: string;
  language: string;
  speakerLabels: ReturnType<typeof speakerLabelsChip>;
  notesFlushFailed: boolean;
  finalisation: ReturnType<typeof useFinalisationProgress>;
  onOpenNote: (id: number, row?: number) => void;
  onReviewSummary: (id: number) => void;
  recordAnother: () => void;
  takeNotes: () => void;
  stop: () => void;
  discard: () => void;
  discardAnyway: () => void;
};

export function MeetingLive({
  current, status, statusView, unsaved, savedOutcome, savedLabel, destination, liveTitle,
  startedAt, liveClock, rows, notices, chips, footer, privacy, transcriberName, language,
  speakerLabels, notesFlushFailed, finalisation, onOpenNote, onReviewSummary, recordAnother, takeNotes,
  stop, discard, discardAnyway,
}: LiveProps) {
  const liveSources = status.sources;
  const recording = meetingIsLive(current);
  const transcriptEnded = current === "recording-without-transcript";
  const stalled = current === "stalled";
  const finishing = current === "finishing";
  const sub = recording
    ? [
        recordedSources(liveSources, status.lostSources),
        destination,
        // This meeting's own choice, taken at its Start (KNEG-409): the
        // setting may have changed since, and applies to the next one.
        status.plan?.deleteRecording ? "Recording deleted after saving" : null,
      ].filter((part): part is string => part !== null)
    : [];
  // The microphone this meeting opened, as Rust reports it, and not the
  // setting: a choice made now applies to the next recording (KNEG-364).
  const openedMicrophone = liveMicrophone(liveSources);

  const clock = savedOutcome !== null ? elapsedLabel(savedOutcome.durationSeconds) : liveClock;
  return (
    <div className="split-main">
      <div className="task-page task-page-live task-arrival">
        <div className="task-notice">
          <StatusNotice tone={statusView.tone} wide {...statusView.notice} />
        </div>
        <section data-surface="meetings.record" className="meeting-live" aria-labelledby="live-title">
          <header className="live-head" data-tone={statusView.tone}>
            <span className="section-label live-stage">{savedOutcome !== null ? "saved to notes" : unsaved ? "not saving" : meetingStateLabel(current).toLowerCase()}</span>
            <h1 id="live-title" className="page-title live-title title-ink">
              {finishing ? "Finishing your meeting" : liveTitle}
            </h1>
            {sub.length === 0 && startedAt === null ? null : recording ? (
              <p className="live-sub">
                {startedAt === null ? null : <>Started <span className="live-sub-time">{timeOfDay(startedAt)}</span>{sub.length > 0 ? " · " : ""}</>}
                {sub.join(" · ")}
              </p>
            ) : null}
          </header>
          {recording ? <CalendarRecordingLine key={status.sessionId} status={status} /> : null}
          {notices}
          <div className="live-grid">
            <div className="picture-tile tile-dusk tile-live" data-tone={statusView.tone}>
              <div className="tile-weather" aria-hidden="true" />
              <span className="tile-label"><span className="tile-label-dot" aria-hidden="true" />{statusView.tile}</span>
              {clock === null ? null : <p className="tile-clock tile-clock-live" role="timer" aria-label="Elapsed recording time">{clock}</p>}
              {/* How loud each capture is (KNEG-371): you, and the others only
                  when system audio opened -- the line above says which.
                  Decoration, labels included: `LevelMeter` says why. Mounted
                  only while the capture runs. */}
              {recording ? (
                <div className="live-levels" aria-hidden="true">
                  <span className="live-level-label">you</span>
                  <LevelMeter session="meeting" source="microphone" />
                  {liveSources?.systemAudio ? (
                    <>
                      <span className="live-level-label">others</span>
                      <LevelMeter session="meeting" source="system" />
                    </>
                  ) : null}
                </div>
              ) : null}
              {finishing ? (
                <div className="live-finishing">
                  <span className="live-finishing-pill"><MeetingProgress progress={finalisation} /></span>
                  <span className="live-finishing-note">Your recording and typed notes are kept on this computer while the note is made. Long recordings take longer.</span>
                  {/* What Quit does now, so waiting is not the only way out anyone knows of (KNEG-631).
                      As quit.rs asks it: wait for the note, or quit now and Recover it later. */}
                  <span className="live-finishing-note">Quit from the tray asks first: it can wait until the note is saved, or quit now and keep the recording and your notes for Recover the next time KnegisWhisper opens.</span>
                </div>
              ) : null}
              {savedOutcome !== null ? (
                <div className="live-actions">
                  <button type="button" className="glass-plain" onClick={recordAnother}>Record another</button>
                  <button type="button" className="glass-action" onClick={() => onOpenNote(savedOutcome.noteId)}>
                    Open the note
                    <span className="glass-action-end" aria-hidden="true"><Icon name="forward" size={16} /></span>
                  </button>
                </div>
              ) : null}
              {/* Never held back by readiness: a meeting that is running has to
                  be stoppable whatever the settings now say. */}
              {recording ? (
                <div className="live-actions">
                  {notesFlushFailed ? (
                    <button type="button" className="glass-plain" onClick={discardAnyway}>Discard anyway</button>
                  ) : null}
                  {/* Notes are typed in the meeting window, so this brings it forward on
                      them rather than opening a second editor here (KNEG-369). */}
                  <button type="button" className="glass-plain" onClick={takeNotes}>
                    <Icon name="notes" size={16} />
                    Take notes
                  </button>
                  <button type="button" className="glass-plain" onClick={discard}>
                    <Icon name="discard" size={16} />
                    Discard
                  </button>
                  <button type="button" className="glass-action glass-action-signal" onClick={stop}>
                    Stop and save
                    <span className="glass-action-end" aria-hidden="true"><span className="glass-action-stop" /></span>
                  </button>
                </div>
              ) : null}
            </div>
            {savedOutcome !== null ? (
              <MeetingRecap key={savedOutcome.noteId} outcome={savedOutcome} onOpenNote={onOpenNote} onReviewSummary={onReviewSummary}>
                {savedLabel?.more ? <LearnMore><p>{savedLabel.more}</p></LearnMore> : null}
                {rows.length ? <details>
                  <summary>What appeared live</summary>
                  <LiveTranscript rows={rows} ended={false} saved />
                </details> : null}
              </MeetingRecap>
            ) : (
              <LiveTranscript rows={rows} ended={transcriptEnded || stalled} finishing={finishing}>
                {/* The live language is scoped to this recording. */}
                <div className="live-bar">
                  {finishing ? (
                    <div className="live-chips" role="group" aria-label="Settings in effect">{chips}</div>
                  ) : (
                    <div className="live-chips" role="group" aria-label="In effect for this meeting">
                      <Chip icon="microphone" label={openedMicrophone.label} title={openedMicrophone.title} srText={openedMicrophone.title} />
                      {liveSources?.systemAudio ? <Chip icon="others" label="Other participants" /> : null}
                      <Chip icon="computer" label={transcriberName} />
                      {!status.liveLanguage ? <Chip icon="language" label={language} /> : null}
                      {speakerLabels?.kind === "toggle" && speakerLabels.pressed ? <Chip icon="speakers" label="Speaker labels" /> : null}
                    </div>
                  )}
                  {!finishing ? <LiveLanguageControl key={status.sessionId} status={status} /> : null}
                  <ProcessingDisclosure value={privacy} />
                </div>
              </LiveTranscript>
            )}
          </div>
        </section>
        {footer}
      </div>
    </div>
  );
}

/** The sentence over the live lines, while they are still arriving. */
const LIVE_NOTE =
  "Lines appear as they are heard, and the last one may still change. Local streaming models save the finalised transcript when you stop. Other models process the recording afterwards.";

/** The same, once nothing more will arrive. */
const ENDED_NOTE =
  "These are the last lines the provider sent before the live transcription stopped. Nothing further will appear here, and the transcript that gets saved is prepared from the recording when the meeting ends.";

/** The same, once the meeting is a note. */
const SAVED_NOTE = "What was heard while the meeting ran.";

/** The same, for a saved meeting whose lines this page never saw. */
const SAVED_EMPTY_NOTE = "Open the note to read what was saved.";

/** The same, after Stop and before the meeting is saved. */
const FINISHING_NOTE =
  "What was heard while the meeting ran. These lines stay until the meeting is saved to Notes.";

/**
 * The live lines, as `foldTranscriptEvent` built them: time, speaker, text.
 * A line still open is muted and ends in the `--band` caret.
 *
 * It follows the newest line while it is scrolled to the bottom, and stops
 * following once scrolled up, so a line being read is not pulled away -- the
 * rule the meeting window's transcript tab keeps (`MeetingPanel.tsx`).
 */
function LiveTranscript({ rows, ended, finishing = false, saved = false, children }: { rows: readonly LiveRow[]; ended: boolean; finishing?: boolean; saved?: boolean; children?: ReactNode }) {
  const list = useRef<HTMLOListElement>(null);
  const following = useRef(true);
  useLayoutEffect(() => {
    const element = list.current;
    if (element !== null && following.current) element.scrollTop = element.scrollHeight;
  }, [rows]);
  const note = saved
    ? (rows.length > 0 ? SAVED_NOTE : SAVED_EMPTY_NOTE)
    : finishing ? FINISHING_NOTE : ended ? ENDED_NOTE : LIVE_NOTE;
  return (
    <div className="live-transcript" role="region" aria-label="Live transcript">
      <h2 className="section-label live-label">live transcript</h2>
      <p className="live-note">{note}</p>
      <ol
        className="live-rows"
        ref={list}
        onScroll={() => {
          const element = list.current;
          if (element !== null) following.current = element.scrollHeight - element.scrollTop - element.clientHeight <= 8;
        }}
      >
        {rows.map((row) => {
          const speaker = row.speaker ?? (row.source === "mic" ? "You" : "Others");
          return (
            <li key={row.id} className={row.committed ? "live-row" : "live-row live-row-open"}>
              <span className="live-time">{formatClock(row.startSeconds)}</span>
              <span className={speaker === "You" ? "live-speaker live-speaker-you" : "live-speaker"} title={speaker}>
                {speaker}
              </span>
              <span className="live-text" dir="auto">
                {row.text}
                {row.committed ? null : <span className="live-caret" aria-hidden="true" />}
              </span>
            </li>
          );
        })}
      </ol>
      {children}
    </div>
  );
}
