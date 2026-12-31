import { forwardRef, useCallback, useContext, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { retryNoteSpeakerLabels, dismissNoteSpeakerLabels, type WorkspaceNote } from "../lib/ipc";
import { workspaceSaveText } from "../lib/saveStatus";
import { transcriptToMarkdown } from "../lib/noteBody";
import { noteMeta, noteWhen } from "../lib/noteMeta";
import {
  lastStartedLine,
  NO_SELECTION,
  sectionMarks,
  selectionInterval,
  summaryTopics,
  transcriptSections,
  type LineSelection,
} from "../lib/transcriptLayout";
import { message } from "../lib/useRefresh";
import { speakerLabelLine } from "../lib/speakerLabels";
import { FailureLine } from "./FailureLine";
import { Icon } from "./Icon";
import { NoteEditor } from "./NoteEditor";
import { Correction } from "./note/Correction";
import { NotePeople } from "./NotePeople";
import { PlayerHeader } from "./PlayerHeader";
import { SummaryPane } from "./SummaryPane";
import type { SummarySetupTarget } from "../lib/ipc";
import { RecordingPlayer, type RecordingPlayerHandle } from "./RecordingPlayer";
import { ListToggle, PanelCollapsed } from "./SplitView";
import { TranscriptHeading, TranscriptPanel } from "./TranscriptPanel";
import type { SummaryState } from "../lib/ipc";
import { useNoteLayout, type Tab } from "./note/useNoteLayout";
import { useNoteDraft } from "./note/useNoteDraft";
import { useNoteTranscript } from "./note/useNoteTranscript";
import { NoteTabs } from "./note/NoteTabs";
import { RecordingDisposition } from "./note/RecordingDisposition";

export type NoteWorkspaceHandle = {
  flush: () => Promise<void>;
  flushSummary: () => Promise<void>;
  revision: () => number;
  unsaved: () => boolean;
};
/**
 * One open note: its title and meta row, and the Notes /
 * Transcript / Replay tabs.
 *
 * **Above the editor**, the tabs share their row with the save status and
 * two buttons that hand back to `Notes.tsx`, which owns both actions:
 * Export runs the same Export… the library's right-click menu does, and More
 * opens that menu under the button. At the width a third, Hide transcript or
 * Show transcript, is the transcript column's own.
 *
 * **Wide** (`WIDE`, tracked with a change listener): the transcript leaves
 * its tab for a column on the right, the Transcript tab is hidden, and the
 * player is a card floating at the foot of that column (KNEG-448) -- except
 * while Replay is open, which has the full player over it in the note column,
 * as it does in a narrower window. A Transcript tab that is open when the
 * window widens gives way to Notes; narrowing brings the tab back. The three tab ids stay the
 * same in both layouts -- the hidden tab keeps its button and its (empty)
 * panel, so no `aria-controls` points at nothing.
 *
 * **Hiding the column** (`columnHiddenChoice`) puts the note back in the
 * narrower layout at any width: one column, the Transcript tab back, the
 * player in the note. It is the same switch as crossing the width, and is
 * carried across the same way (below); while the column is hidden, crossing
 * the width moves nothing. Showing it again gives an open Transcript tab way
 * to Notes, as widening does.
 *
 * There is only ever one player, so one `<audio>`. It is drawn in one of
 * three slots (`playerSlotOf`) but rendered once, into an element that the
 * slot on screen holds (`holdPlayer`). A tab switch, a crossing of the width
 * or hiding the column moves that element and never mounts the player
 * afresh, so playback, its speed and an interval's end carry on (KNEG-488).
 *
 * **Crossing the width** -- maximising the 1000px window, or snapping it to
 * half a screen -- or hiding or showing the column moves the transcript and
 * the player to their places in the other layout. What the reader was doing
 * is carried across (`Flip`), taken in the media listener or the column's
 * button before React renders and put back in the new layout:
 *
 * - the reading position -- the element at the top of the scroller that is
 *   going (`.notes-main`, or the note's own column when wide), as recorded
 *   after its last scroll -- placed at the same offset in the one that takes
 *   over;
 * - focus, if it was on something that moves: the Transcript tab hands it
 *   to Notes, and anything inside the transcript or the player hands it to
 *   the selected tab.
 *
 * A summary source is shown once and then cleared (`onSourceShown`), so the
 * transcript does not scroll to it again. The selected lines are the note's
 * (`selection`, KNEG-448), so they survive the switch, and so does Follow.
 * The transcript itself stays mounted across it (KNEG-455), so a speaker
 * rename left open, Find and a closed section survive it too.
 *
 * **The player card's header** (`PlayerHeader`), while the transcript is on
 * screen -- the column at the width, or the Transcript tab below it -- names
 * who is speaking at the player's time, or offers to play the selected lines
 * and to clear them, and carries the Follow chip (`follow`): while it is on,
 * the transcript keeps the playing line in view, until the person scrolls it.
 * Below the width the mini player shows on the Transcript tab before anything
 * has played, so that offer is there to press; on Notes it waits for
 * playback, as before, and has no header, so no chip.
 */
export const NoteWorkspace = forwardRef<NoteWorkspaceHandle, {
  note: WorkspaceNote;
  /**
   * A transcript row to open at, from a search hit (KNEG-406): selected and in
   * view, and the player left alone. Shown once per object, so a request
   * repeated as a new object -- the same hit chosen again -- is shown again.
   */
  revealRow?: { index: number } | null;
  reload: () => Promise<void>;
  /**
   * Read the note again and start over from it, after a save found it changed elsewhere (KNEG-598).
   * `drop` is called only once the stored version is in hand, so a read that fails keeps the
   * draft and both choices.
   */
  reopen: (drop: () => void) => Promise<void>;
  onSaved: (id: number, patch: { title?: string; content?: string }) => Promise<void>;
  onExport: () => void;
  onMore: (anchor: HTMLButtonElement) => void;
  /** Whether the menu More opens is open, for its `aria-expanded`. */
  moreOpen: boolean;
  onSummarySetup: (target: SummarySetupTarget) => Promise<void>;
  focusSummary: boolean;
  focusRecognition: boolean;
}>(function NoteWorkspace({ note, revealRow = null, reload, reopen, onSaved, onExport, onMore, moreOpen, onSummarySetup, focusSummary, focusRecognition }, ref) {
  const { title, setTitle, draft, saver, seed, setSeed, ready, setReady, empty, setEmpty, blocked,
    draftNotice, copyDraft, restore, retain, discard, error, setError, autosave, flush, normalizeTitle,
    changedElsewhere, setChangedElsewhere, reloading, setReloading, overwrite, summaryRef, summarySave, setSummarySave } =
    useNoteDraft(note, onSaved);
  // Count input, including an undo or an edit that has already autosaved. An
  // earlier decision to drop the draft cannot cover any of those changes.
  const revision = useRef(0);
  const edited = () => { revision.current += 1; };
  const { hasPending } = autosave;
  useImperativeHandle(ref, () => ({
    flush,
    flushSummary: async () => { await summaryRef.current?.flush(); },
    revision: () => revision.current,
    unsaved: () => hasPending() || summaryRef.current?.unsaved() === true,
  }), [flush, summaryRef, hasPending]);
  const { tab, setTab, articleRef, bodyRef, wide, windowWide, hasTranscript, columnHidden,
    columnMove, endColumnMove, toggleColumn, renderedWide, playerSlot, playerHost, holdPlayer, holdObservedPlayer, shown } =
    useNoteLayout(note);
  const playerRef = useRef<RecordingPlayerHandle>(null);
  const [mediaReady, setMediaReady] = useState(false);
  const [sourceRequest, setSourceRequest] = useState<{ index: number; nonce: number } | null>(null);
  // The transcript lines selected, here rather than in the panel so the player card can offer to
  // play them (KNEG-448).
  const [selection, setSelection] = useState<LineSelection>(NO_SELECTION);
  // Follow (KNEG-448): whether the transcript keeps the playing line in view. On as each note opens
  // (`Notes.tsx` mounts a workspace per note); the panel turns it off when the person scrolls the
  // transcript, and the card's chip, a line or word pressed, Play selection and a summary source
  // turn it back on. Here, beside the chip.
  const [follow, setFollow] = useState(true);
  // Set as the chip turns Follow on and taken once by the panel, which then centres the line the
  // player is at. Turning it on by pressing a line leaves the transcript where it is: that line is
  // in view already, and moving it would move the next press's target.
  const recentre = useRef(false);
  const takeRecentre = useCallback(() => {
    const due = recentre.current;
    recentre.current = false;
    return due;
  }, []);
  const releaseFollow = useCallback(() => setFollow(false), []);
  const [currentTime, setCurrentTime] = useState(0);
  const [playing, setPlaying] = useState(false);
  const [playbackStarted, setPlaybackStarted] = useState(false);
  const alive = useRef(true);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);

  const { transcript, transcriptError, loadTranscript, renameSpeaker, moveLines, recordingState, attaching, attachmentError,
    attachRecording, retryingDeletion, retryDeletion, speakerLabels, speakerLabelsBusy, speakerLabelsError, actOnSpeakerLabels } =
    useNoteTranscript(note.id, flush, playerRef);
  // The transcript's sections and turns, which the column draws, and where the player ticks its
  // scrubber: every section start after the first (KNEG-448). Computed once per rows, so a render
  // for playback, four a second, hands the panel and the player the same arrays.
  const transcriptRows = transcript?.rows;
  const [summary, setSummary] = useState<SummaryState | null>(null);
  const topics = useMemo(() => summaryTopics(summary), [summary]);
  const summarySource = useMemo(() => ({ participants: note.participants, transcriptRows }), [note.participants, transcriptRows]);
  const sections = useMemo(() => transcriptSections(transcriptRows ?? [], topics), [transcriptRows, topics]);
  const marks = useMemo(() => sectionMarks(sections), [sections]);
  // Who the card names: the speaker of the last line to have started, which holds through the
  // gaps between lines (KNEG-448).
  const currentLine = useMemo(() => lastStartedLine(transcriptRows ?? [], currentTime), [transcriptRows, currentTime]);
  // What the card offers to play while two lines or more are selected: the first one's start to
  // the last one's end, or to the recording's end when that line runs to it.
  const duration = transcript?.recording?.durationSeconds ?? null;
  const toPlay = useMemo(() => selectionInterval(transcriptRows ?? [], selection.rows, duration), [transcriptRows, selection.rows, duration]);
  const switchTab = async (next: Tab, focus = false) => {
    try {
      await flush();
      if (!alive.current) return;
      setError(null); setTab(next);
      if (focus) document.getElementById(`note-${note.id}-tab-${next}`)?.focus();
    } catch (cause) { setError(message(cause)); }
  };
  const clearSource = useCallback(() => setSourceRequest(null), []);
  const playInterval = useCallback((start: number, end: number | null) => {
    setPlaybackStarted(true); playerRef.current?.playInterval(start, end);
  }, []);
  const onPlayingChange = useCallback((value: boolean) => { setPlaying(value); if (value) setPlaybackStarted(true); }, []);
  // A line or a word pressed: played from there to the end, with Follow on (KNEG-448).
  const playFrom = useCallback((start: number) => { setFollow(true); playInterval(start, null); }, [playInterval]);
  const playSelection = () => { if (toPlay !== null) { setFollow(true); playInterval(toPlay.start, toPlay.end); } };
  // The card's chip: off, or on and back to the line the player is at.
  const toggleFollow = () => {
    if (!follow) recentre.current = true;
    setFollow(!follow);
  };
  const clearSelection = useCallback(() => setSelection(NO_SELECTION), []);
  // For a transcript row highlighting word by word (KNEG-408). Read through the ref, so whichever
  // slot the one player is drawn in answers.
  const playerTime = useCallback(() => playerRef.current?.time() ?? null, []);
  // The Transcript at row `index`, selected and in view, and nothing else. False when the save
  // failed or the note has gone.
  const openRow = useCallback(async (index: number): Promise<boolean> => {
    try {
      await flush();
      if (!alive.current) return false;
      // A wide window already shows the transcript, in its column; only a narrower one has a tab to
      // open. Read now, after the save, as `switchTab` reads it. The panel only scrolls to the row.
      setError(null); if (!renderedWide.current) setTab("transcript");
      setSelection({ rows: new Set([index]), anchor: index }); setSourceRequest({ index, nonce: Date.now() });
      return true;
    } catch (cause) { setError(message(cause)); return false; }
  }, [flush, renderedWide, setTab, setError]);
  // A summary's source link: the row, played, with Follow on.
  const showSource = async (index: number) => {
    if (!(await openRow(index))) return;
    setFollow(true);
    const row = transcript?.rows.find(item => item.index === index);
    if (row?.startSeconds != null && transcript?.recording) playInterval(row.startSeconds, row.endSeconds);
  };
  // A search hit's row: only shown. Sound doesn't start because a search was answered -- the
  // owner's ruling of 2026-10-07 (KNEG-406). While something plays, Follow lets go, or it would
  // take the transcript straight back from the row to the playing line (KNEG-448).
  const revealed = useRef<object | null>(null);
  useEffect(() => {
    if (!revealRow || revealed.current === revealRow) return;
    revealed.current = revealRow;
    if (playing) setFollow(false);
    void openRow(revealRow.index);
  }, [revealRow, playing, openRow]);
  const startFromTranscript = () => {
    if (!ready || draft.current.content.trim() || !transcript?.rows.length) return;
    const content = transcriptToMarkdown(transcript.rows);
    if (!content.trim()) return;
    edited();
    draft.current.content = content; setEmpty(false); setReady(false);
    setSeed(previous => ({ content, generation: previous.generation + 1 }));
    autosave.schedule({ content });
  };

  const { date, minutes, transcribed } = noteMeta(note, []);
  const when = noteWhen(date, minutes);
  // With the list panel closed, its toggle is on the date line, in the sheet's margin beside it.
  const listClosed = useContext(PanelCollapsed).collapsed;
  const disposition = <RecordingDisposition state={recordingState} readOnly={blocked !== null}
    busy={retryingDeletion} onRetry={() => { void retryDeletion(); }} error={attachmentError} />;
  const labelLine = speakerLabelLine(speakerLabels);
  const speakerLabelStatus = labelLine && <div className="speaker-label-status">
    {labelLine.kind === "failed"
      ? <FailureLine text={labelLine.text} detail={labelLine.detail} />
      : <p role="status" className="muted">{labelLine.text}</p>}
    <div className="speaker-label-actions">
      {labelLine.retry && <button type="button" className="secondary" disabled={blocked !== null || speakerLabelsBusy} onClick={() => { void actOnSpeakerLabels(retryNoteSpeakerLabels); }}>{labelLine.retry}</button>}
      {labelLine.dismiss && <button type="button" className="secondary" disabled={blocked !== null || speakerLabelsBusy} onClick={() => { void actOnSpeakerLabels(dismissNoteSpeakerLabels); }}>{labelLine.dismiss}</button>}
    </div>
    {speakerLabelsError && <p className="error" role="alert">{speakerLabelsError}</p>}
  </div>;
  const recordingDetails = note.recordingDetails && <details className="recording-details" open><summary>Recording details</summary><p>{note.recordingDetails}</p></details>;
  const transcriptBody = transcriptError ? <p className="error" role="alert">{transcriptError} <button type="button" onClick={() => { void loadTranscript(); }}>Retry</button></p> : !transcript ? <p role="status">Loading transcript and recording…</p> : transcript.rows.length ?
    <TranscriptPanel noteId={note.id} readOnly={blocked !== null} sourceRequest={sourceRequest} onSourceShown={clearSource} rows={transcript.rows} sections={sections}
      recording={transcript.recording} currentTime={currentTime} playing={playing} visible={wide || tab === "transcript"} wide={wide} playFrom={playFrom}
      time={playerTime} selection={selection} onSelectionChange={setSelection}
      suggestions={transcript.suggestions} onRename={renameSpeaker} onMoveLines={moveLines}
      follow={follow} onReleaseFollow={releaseFollow} takeRecentre={takeRecentre} currentIndex={currentLine?.index ?? null} />
    : <p className="muted">This note has no transcript.</p>;
  // The panel heads itself (`TranscriptHeading`, sticky in whatever scrolls it); the column's
  // loading, error and empty lines get the same label over them, so it is there before the rows.
  const transcriptShown = !transcriptError && transcript !== null && transcript.rows.length > 0;
  // The header follows transcript visibility, including Replay's wide full player.
  const transcriptOnScreen = wide || tab === "transcript";
  const header = transcriptOnScreen && transcriptShown
    ? <PlayerHeader speaker={currentLine === null ? null : currentLine.speaker ?? currentLine.speakerId} playing={playing}
      selection={toPlay?.label ?? null} hasSelection={selection.rows.size > 0} canPlaySelection={mediaReady} onPlaySelection={playSelection} onClearSelection={clearSelection}
      follow={follow} onToggleFollow={toggleFollow} />
    : null;
  // Drawn in one of three slots (`playerSlotOf`), never more than once: rendered into `playerHost`,
  // which that slot holds. The header is a prop, so it comes and goes without remounting the
  // player or moving it (KNEG-377).
  const player = transcript?.recording
    ? <RecordingPlayer ref={playerRef} noteId={note.id} onCurrentTime={setCurrentTime} onPlayingChange={onPlayingChange} onReadyChange={setMediaReady} marks={marks} header={header} />
    : null;

  return <article ref={articleRef} id={`note-detail-${note.id}`} className={wide ? "note-detail note-detail-wide" : "note-detail"} aria-label={title}
    data-column={columnMove ?? undefined} onAnimationEnd={event => { if (event.target === event.currentTarget) endColumnMove(); }}>
    <div className="note-body" ref={bodyRef}>
      <div className="note-page">
        {autosave.status === "failed" && changedElsewhere ? <p className="save-status error" role="alert">
        This note was changed outside this window since you opened it, so what you typed wasn't saved. Reload it to see that version, which drops what you typed here, or keep yours, which replaces it.{" "}
        <button type="button" disabled={reloading} onClick={() => { setReloading(true); void reopen(() => { autosave.discard(); setChangedElsewhere(false); }).finally(() => setReloading(false)); }}>Reload note</button>{" "}
        <button type="button" disabled={blocked !== null || reloading} onClick={() => { overwrite.current = true; void autosave.retry().catch(() => undefined); }}>Keep my version</button>{" "}
        <button type="button" onClick={copyDraft}>Copy draft</button>
      </p> : autosave.status === "failed" && <p className="save-status error" role="alert">Couldn't save: {autosave.error} <button type="button" disabled={blocked !== null} onClick={() => { void autosave.retry().catch(() => undefined); }}>Retry save</button>{" "}<button type="button" onClick={copyDraft}>Copy draft</button></p>}
        <header className="note-detail-header">
          {when === null && !listClosed ? null : <div className="note-when-line">
            {listClosed ? <ListToggle /> : null}
            {when === null ? null : <p className="note-when"><span className="note-when-mark" aria-hidden="true" />{when}</p>}
          </div>}
          {/* The title is the page's heading and a field. A textarea, because at this size a
              one-line field would cut off most titles; Enter stays out of it, and a line break
              pasted in becomes a space, since a title has one line to Rust. The heading is
              named outright, so what it is called does not depend on how a screen reader
              treats a field inside a heading. */}
          <h1 className="note-title-heading" aria-label={title}>
            <textarea className="note-title" rows={1} aria-label="Title" value={title} disabled={!ready || blocked !== null}
              onKeyDown={event => { if (event.key === "Enter") event.preventDefault(); }}
              onChange={event => {
                edited();
                const value = event.target.value.replace(/\r?\n/g, " "); draft.current.title = value; setTitle(value);
                autosave.schedule({ title: value.trim() || "Untitled note", content: draft.current.content });
              }} onBlur={normalizeTitle} />
          </h1>
          {/* Always drawn: the people item is always there, so a note with nobody on it can be given someone (KNEG-362). */}
          <ul className="note-meta">
            <NotePeople disabled={blocked !== null} noteId={note.id} participants={note.participants} onSaved={reload} />
          </ul>
          {/* Where the transcript was made (KNEG-368). Notes saved before it was recorded say nothing. */}
          {(transcribed !== null || note.noteType === "meeting") && <div className="note-transcription-actions">
            {transcribed !== null && <p className="note-where"><Icon name="computer" size={18} />{transcribed}</p>}
            {note.noteType === "meeting" && <Correction noteId={note.id} initiallyOpen={focusRecognition}
              disabled={blocked !== null} flush={flush} onReplaced={async () => {
                setSourceRequest(null);
                setSelection(NO_SELECTION);
                setSummary(null);
                await Promise.all([loadTranscript(true), reload()]);
              }} />}
          </div>}
        </header>
        <div className="note-controls">
          <NoteTabs noteId={note.id} active={tab} shown={shown} onChange={(next, focus) => { void switchTab(next, focus); }} />
          <div className="note-actions">
            {/* Keep the live region mounted so save changes are announced reliably. */}
            <p className="save-status" role="status" aria-live="polite">{workspaceSaveText(autosave.status, summarySave)}</p>
            <button type="button" className="note-action-button" aria-label="Export…" title="Export…" onClick={onExport}><Icon name="export" size={16} /></button>
            <button type="button" className="note-action-button" disabled={blocked !== null} aria-label="More" title="More" aria-haspopup="dialog" aria-expanded={moreOpen} onClick={event => onMore(event.currentTarget)}><Icon name="more" /></button>
            {/* Only where there is a column to hide. `aria-controls` only while it is on screen, so it never names nothing. */}
            {windowWide && hasTranscript ? <button type="button" className="note-action-button" aria-label={columnHidden ? "Show transcript" : "Hide transcript"}
              title={columnHidden ? "Show transcript" : "Hide transcript"} aria-expanded={!columnHidden}
              aria-controls={wide ? `note-${note.id}-side` : undefined} onClick={toggleColumn}><Icon name="panelRight" /></button> : null}
          </div>
        </div>
        {blocked && <div className="caveat" role="status">
          <p>{blocked === "trashed" ? "This note was moved to Trash elsewhere. Your unsaved draft is retained here." : blocked === "deleted" ? "This note was deleted elsewhere. Your unsaved draft is retained here." : "The note was restored. Save the retained draft explicitly before continuing to edit."}</p>
          <button type="button" onClick={copyDraft}>Copy draft</button>
          {blocked === "trashed" && <button type="button" onClick={() => { void restore(); }}>Restore note</button>}
          {blocked === "restored" && <button type="button" onClick={retain}>Save retained draft</button>}
          <button type="button" onClick={() => { void discard(); }}>Discard unsaved draft</button>
        </div>}
        {draftNotice && <p role="status">{draftNotice}</p>}
        {error && <p className="error" role="alert">{error}</p>}
        <div className="note-workspace">
          <section id={`note-${note.id}-panel-notes`} role="tabpanel" aria-labelledby={`note-${note.id}-tab-notes`} hidden={tab !== "notes"}>
            <div className="note-prose">
              <h2 className="note-section-heading">your notes</h2>
              {ready && empty && transcript?.rows.some(row => row.text.trim()) && <button type="button" className="start-from-transcript" disabled={blocked !== null} onClick={startFromTranscript}>Start from transcript</button>}
              <NoteEditor readOnly={blocked !== null} key={seed.generation} noteId={note.id} initialContent={seed.content}
                {...(seed.generation === 0 ? { legacyTitle: note.title } : {})}
                // Only the first editor's body is the stored text as it opened: Start from transcript
                // builds a new editor around a body that is an edit, and must be saved.
                onReady={(content, strippedTitle) => { draft.current.content = content; saver.ready(content, strippedTitle); setEmpty(!content.trim()); setReady(true); }}
                onChange={content => { edited(); draft.current.content = content; setEmpty(!content.trim()); autosave.schedule({ content }); }} />
            </div>
            <h2 className="note-section-heading note-summary-heading">ai summary</h2>
            <SummaryPane readOnly={blocked !== null} ref={summaryRef} noteId={note.id} visible={tab === "notes"} onEdit={edited}
              source={summarySource} onState={setSummary}
              hasTranscript={transcript === null ? null : transcript.rows.some(row => row.text.trim())}
              focusOnReady={focusSummary}
              onSetup={onSummarySetup} onSource={index => { void showSource(index); }} onSaveStatus={setSummarySave} />
          </section>
          {/* The ref changes with the tab, the element does not: Replay's full player is not a card.
              The mini card waits for playback only on Notes; on Transcript it is there from the
              start, with its header (KNEG-448). */}
          {player && playerSlot === "note" ? <div ref={tab === "replay" ? holdPlayer : holdObservedPlayer} className={tab === "replay" ? "note-full-player" : "note-mini-player"} hidden={tab === "notes" && !playbackStarted} /> : null}
          <section id={`note-${note.id}-panel-replay`} role="tabpanel"
            aria-labelledby={`note-${note.id}-tab-replay`} hidden={tab !== "replay"}>
            {recordingDetails}{disposition}
            {transcriptError ? <p className="error" role="alert">{transcriptError} <button type="button" onClick={() => { void loadTranscript(); }}>Retry</button></p> : !transcript ? <p role="status">Loading recording…</p> : !transcript.recording && <div className="recording-empty">
              <p>{recordingState?.status === "deleted" || recordingState?.status === "deleted-update-failed" ? "If you have another copy, you can attach it to replay this note." : "This note has no recording attached. Select its original recording to replay it. A copy is saved; your original stays in place."}</p>
              <button type="button" disabled={blocked !== null || attaching || retryingDeletion} onClick={() => { void attachRecording(); }}>{attaching ? "Attaching…" : recordingState?.status === "deleted" || recordingState?.status === "deleted-update-failed" ? "Attach another recording…" : "Attach recording…"}</button>
              <p className="muted">16-bit PCM WAV, mono or stereo.</p>
              {!recordingState?.canRetry && attachmentError && <p className="error" role="alert">{attachmentError}</p>}
            </div>}
          </section>
        </div>
      </div>
    </div>
    {/* No recording details here: the Replay tab still has them, and beside it they would be on screen twice. */}
    <div id={wide ? `note-${note.id}-side` : `note-${note.id}-panel-transcript`}
      role={wide ? undefined : "tabpanel"} aria-labelledby={wide ? undefined : `note-${note.id}-tab-transcript`}
      className={wide ? "note-side" : "note-transcript-inline"} hidden={!wide && tab !== "transcript"}>
      {!wide && <>{recordingDetails}{disposition}</>}
      <div className="note-side-body">{speakerLabelStatus}{transcriptShown ? null : <TranscriptHeading />}{transcriptBody}</div>
      {player && playerSlot === "side" ? <div ref={holdObservedPlayer} className="note-side-player" /> : null}
    </div>
    {player && playerSlot === "inline" ? <div className="note-inline-player" hidden={tab === "notes" && !playbackStarted}>
      <div ref={holdObservedPlayer} className="note-mini-player" hidden={tab === "notes" && !playbackStarted} />
    </div> : null}
    {player ? createPortal(player, playerHost) : null}
  </article>;
});
