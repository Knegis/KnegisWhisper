import { TaskLoading } from "../components/TaskLoading";
import { calendarChipText, calendarProviderLabel, eventTitle, upcomingTime } from "../lib/upcoming";
import { useFinalisationProgress } from "../lib/useFinalisationProgress";
import { useCallback, useEffect, useRef, useState } from "react";
import { Chip } from "../components/Chip";
import { ChipMenu, type ChipMenuHandle } from "../components/ChipMenu";
import { ControlBar } from "../components/ControlBar";
import { FailureLine } from "../components/FailureLine";
import { Icon } from "../components/Icon";
import { LearnMore } from "../components/LearnMore";
import { LevelMeter } from "../components/LevelMeter";
import { StatusNotice } from "../components/StatusNotice";
import { processingFor } from "../lib/processing";
import { languageLabel } from "../lib/controlBar";
import { timeOfDay } from "../lib/dayGroups";
import {
  getFolders,
  getNoteSummaries,
  getRecoverableRecordings,
  getSummarySettings,
  getProcessingStatus,
  getDiarizationStatus,
  setDiarizationEnabled,
  setMeetingLanguage,
  setSummarySettings,
  startMeeting,
  focusMeetingNotes,
  type RecoverableRecording,
} from "../lib/ipc";
import { availabilityLabel, languageRequiredWarning, meetingIsLive, meetingOutcomeLabel, systemAudioValue } from "../lib/labels";
import { meetingStatus } from "../lib/meetingNotice";
import { transcriberLabel } from "../lib/meetingModel";
import { providerChoice, providerMenu } from "../lib/meetingProvider";
import {
  activeCall,
  elapsedLabel,
  folderMenu,
  liveElapsed,
  meetingLanguageMenu,
  meetingIntro,
  MICROPHONE_CHECK_LISTENING,
  microphoneCheckLine,
  privacyProvider,
  speakerLabelsChip,
  speakerLabelsNote,
  lostSourcesAdvice,
  lostSourcesLine,
  unheardOthers,
  unheardAdvice,
  recordingFileLine,
} from "../lib/meetingView";
import { earlierRecordingsNotice, interruptedNotice } from "../lib/interruptedNotice";
import type { ViewId } from "../lib/navigation";
import { localProviderProblem, meetingReadiness } from "../lib/readiness";
import { summaryConfigured } from "../lib/summaryConfigured";
import { useRefresh } from "../lib/useRefresh";
import { useMeetingSession } from "../lib/useMeetingSession";
import { applyMeetingChoice, meetingEngines, meetingPreferences, useProviderReview } from "../lib/meetingSetup";
import { MeetingHistory, OutcomeCaveat, RecoveryStatus, useRecordingRecovery } from "./meetings/MeetingHistory";
import { MeetingLive } from "./meetings/MeetingLive";
import { UpcomingMeetings } from "./meetings/UpcomingMeetings";
import { useRecordingControls } from "./meetings/useRecordingControls";
import { useMeetingCalendar } from "./meetings/useMeetingCalendar";
import { useMicrophone } from "../lib/useMicrophone";

/**
 * Meetings owns the next recording's name, location and input choices.
 * Current-session state is shared with the shell and Settings. Recovery,
 * recording actions and the calendar each own their asynchronous work.
 */
/**
 * A label read as a sentence: capitalised, and closed with a full stop when
 * it does not already end in one. `availabilityLabel` writes for a line
 * beside a provider's name ("refused: ..."); the hero's Learn more reads it
 * on its own.
 */
function asSentence(label: string): string {
  const text = label.charAt(0).toUpperCase() + label.slice(1);
  return /[.!?]$/.test(text) ? text : `${text}.`;
}

export function Meetings({
  onGoTo,
  onOpenNote,
  onReviewSummary,
}: {
  /** Where the setup fix, the chips and Recent's Calendar take you. */
  onGoTo: (id: ViewId) => void;
  /** Opens a Recent meeting's note in Notes. */
  onOpenNote: (id: number, row?: number) => void;
  onReviewSummary: (id: number) => void;
}) {
  const { status, state: current, problem: pollError, receivedAt, cycle, fresh } = useMeetingSession(true);
  const finalisation = useFinalisationProgress(status?.finalisation ?? null);
  const load = useCallback(async () => {
    const [preferences, recoverable, summaries, processing] = await Promise.all([
      meetingPreferences(),
      getRecoverableRecordings().then(rows => ({ rows, warning: rows[0]?.cleanupWarning ?? null }))
        .catch((cause: unknown) => ({ rows: [] as RecoverableRecording[], warning: String(cause) })),
      getSummarySettings(),
      getProcessingStatus().catch(() => null),
    ]);
    return { ...preferences, recoverable: recoverable.rows, recoveryWarning: recoverable.warning, summaries, processing };
  }, []);
  const { data, error, reload, guard, fail, clearError } = useRefresh(load);
  // Take notes changes nothing this page shows, so it reports a refusal without guard's reload.
  const takeNotes = () => { clearError(); focusMeetingNotes().catch(fail); };

  // The Recent list, read on its own: it is only a list of notes, and a
  // failure to read it used to blank Start and Stop with it. Its error and
  // its retry stay in its own section. Retried through `guard`, which clears the
  // last error before reading again -- a plain `reload` keeps it even when
  // the read succeeds.
  const loadRecent = useCallback(() => getNoteSummaries({ noteType: "meeting", limit: 20 }), []);
  const recentRead = useRefresh(loadRecent);
  const { candidates, chosenEvent, chosenEventId, candidatesRead, candidatesGuard, chooseForStart,
    setCalendarChoice, pickerOpen, setPickerOpen, syncError, upcomingRead } = useMeetingCalendar(current);
  const { microphone, microphoneRefresh, checking, check, chooseMicrophone, testMicrophone } = useMicrophone(cycle);
  const enginesRead = useRefresh(meetingEngines);
  const engines = enginesRead.data;
  const folderRead = useRefresh(getFolders);
  const speakerLabelsRead = useRefresh(getDiarizationStatus);
  const speakerLabels = speakerLabelsChip(speakerLabelsRead.data ?? null);
  const speakerLabelsCost = speakerLabelsNote(speakerLabelsRead.data ?? null);
  const folders = folderRead.data ?? [];
  const reloadFolders = folderRead.reload;
  const recentGuard = recentRead.guard;
  const reloadRecent = useCallback(() => recentGuard(async () => {}), [recentGuard]);
  // Every read that follows a meeting ending or a recording being recovered
  // reads both, since either can add a note to Recent -- and the folders,
  // since an outcome can say the chosen one was deleted, and the chip should
  // stop naming it then.
  const reloadAll = useCallback(async () => {
    await Promise.all([reload(), reloadRecent(), reloadFolders()]);
  }, [reload, reloadRecent, reloadFolders]);
  const recovery = useRecordingRecovery(reloadAll);
  const [wantSystem, setWantSystem] = useState(true);
  /**
   * What the next meeting started here is saved as (KNEG-365): its name, and
   * the folder chosen in the Folder chip. Kept on this page only, like
   * `wantSystem`, and handed to Rust at Start, which keeps them with the
   * meeting however it ends. The name clears once a start from here works.
   */
  const [meetingName, setMeetingName] = useState("");
  const [folderId, setFolderId] = useState<number | null>(null);
  /** A provider or language write is in flight: Start waits for it. */
  const [writing, setWriting] = useState(false);
  const providerMenuRef = useRef<ChipMenuHandle>(null);
  const languageMenuRef = useRef<ChipMenuHandle>(null);
  const writePending = useRef(false);
  const lastTitle = useRef("Meeting");
  useEffect(() => {
    if (status && meetingIsLive(status.state)) lastTitle.current = status.plan?.title ?? "Meeting";
  }, [status]);

  const startedAt = status && meetingIsLive(status.state) ? new Date(receivedAt - status.elapsedSeconds * 1000) : null;
  /** When this page saw the meeting stall, which is where its clock stops. */
  const [stalledAt, setStalledAt] = useState<Date | null>(null);
  /** The clock's "now", moved on once a second while a meeting records. */
  const [clockNow, setClockNow] = useState(() => new Date());
  const ticking = current === "recording" || current === "recording-without-transcript";
  const stalledNow = current === "stalled";
  useEffect(() => {
    if (!ticking) return undefined;
    setClockNow(new Date());
    const timer = window.setInterval(() => setClockNow(new Date()), 1000);
    return () => window.clearInterval(timer);
  }, [ticking]);
  useEffect(() => {
    setStalledAt(stalledNow ? new Date() : null);
  }, [stalledNow]);
  const elapsed = startedAt === null ? 0 : liveElapsed(startedAt, clockNow, stalledAt);
  const { starting, stop, discard, recordAnother, start: begin, notesFlushFailed, outcome, rows } =
    useRecordingControls({ status, cycle, elapsed: startedAt ? elapsed : null, reload: reloadAll, fail, clearError });
  const { usable, selected, savedUnusable, selectedProvider, savedProvider, review, reviewCurrent } = useProviderReview(data);

  if ((!data || !status) && current && meetingIsLive(current)) {
    return <div className="split-main"><div className="task-page task-page-live">
      <h1 className="page-title">Meeting in progress</h1>
      <p role="status">{error ?? pollError ?? "Loading recording details…"}</p>
      <button type="button" className="primary" onClick={stop}>Stop and save</button>
    </div></div>;
  }
  if (!data || !status || !current || (!fresh && current === "idle")) {
    return <TaskLoading task="meetings" error={error ?? pollError} />;
  }
  const { providers, recoverable, summaries } = data;
  const now = new Date();
  // A meeting whose provider died is still recording, so every control that
  // asks "is a session running" must keep saying yes: Stop and Discard have to
  // stay on screen, and Start has to stay off it. This was the whole shape of
  // the bug `stop` had -- a screen with no working button on it.
  const transcriptEnded = current === "recording-without-transcript";
  const stalled = current === "stalled";
  // Asked of `meetingIsLive` rather than compared here. A state added to the
  // union does not break a `===`, so when `stalled` arrived this screen kept
  // compiling and would have offered "Start recording" for a session that was
  // still held with a WAV still on disk.
  const recording = meetingIsLive(current);
  const languageWarning = review ? languageRequiredWarning(review) : null;
  const readiness = meetingReadiness({
    usable,
    selected,
    // Named and with its reason, so the hero can say which choice can't be
    // used and why, rather than the page quietly using another.
    // A provider this version does not offer has only its id for a name, so
    // it goes unnamed in view and the id goes to the detail (KNEG-354).
    savedUnusable: savedUnusable
      ? {
          name: savedProvider?.name ?? null,
          reason: savedProvider
            ? asSentence(availabilityLabel(savedProvider.availability))
            : `It was saved as “${savedUnusable}”, which this version of the app doesn't offer.`,
        }
      : null,
    languageWarning,
    localProblem: localProviderProblem(selected, engines?.local ?? null, engines?.sherpa ?? null, engines?.chosen ?? null),
    systemAudio: status.systemAudio,
  });
  // Where readiness holds Start back, the hero's fix is the one thing to do
  // next and takes the page's single filled button.
  const startBlocked = readiness.state === "needs-setup";
  // What holds Start and "Record this call" off, the same for both: setup is
  // missing, no provider, a provider or language write in flight, or the
  // review still describing the previous configuration -- its answer arrives
  // after the re-read, and until it does `readiness` cannot be trusted to
  // know that the new provider needs a language. And the microphone check
  // while it listens: five seconds, and a meeting would open the microphone
  // under it (KNEG-364).
  const startHeld = current === "starting" || current === "finishing" || startBlocked || selected === null || writing || !reviewCurrent || checking || starting;
  // While a meeting is running, the provider it is running with -- which the
  // notification's Record button may have picked rather than this page.
  const liveProvider =
    recording && status.provider !== null
      ? (providers.find((p) => p.id === status.provider) ?? null)
      : null;
  const transcriber = liveProvider ?? selectedProvider;
  const systemAudioAvailable = status.systemAudio.state === "available";
  // The running meeting's name, from Rust rather than this page: a meeting
  // started from the notification window has none, and one started here may
  // have been named before the page was last mounted (KNEG-365).
  const liveTitle = status.plan?.title ?? "Meeting";
  const language = languageLabel(data.language.trim() === "" ? [] : [data.language.trim()]);
  const sentTo = recording ? liveProvider : privacyProvider(null, selectedProvider, savedUnusable !== null);
  const privacy = processingFor("meeting", data.processing, sentTo);

  const call = current === "idle" ? activeCall(status.detected) : null;
  const upcomingSection = <UpcomingMeetings upcomingRead={upcomingRead} syncError={syncError} onGoTo={onGoTo} />;
  const recentSection = (compact: boolean) => <MeetingHistory
    compact={compact} current={current} recentRead={recentRead} reloadRecent={reloadRecent}
    reload={reload} recoverable={recoverable} recovery={recovery} onGoTo={onGoTo} onOpenNote={onOpenNote}
    deleteAfterSaving={data.deleteRecordings} warning={data.recoveryWarning} />;
  const recoveryNotes = <RecoveryStatus recovery={recovery} recoverable={recoverable} />;

  const providerOptions = providerMenu(
    providers,
    data.provider,
    selected,
    engines ? { models: engines.local.models, chosen: engines.chosen } : null,
  );
  const transcriberName = transcriberLabel(transcriber, engines?.local.models ?? [], engines?.chosen ?? null);
  const languageOptions = meetingLanguageMenu(data.language, selectedProvider);
  // Its `folderId` is the folder Start sends: the one the chip names, so a
  // folder deleted in Notes since it was chosen here is no folder.
  const folderChoice = folderMenu(folders, folderId);
  const choose = (write: () => Promise<void>) => {
    if (writePending.current) return;
    writePending.current = true;
    setWriting(true);
    void guard(write).finally(() => { writePending.current = false; setWriting(false); });
  };
  const start = (withSystem: boolean) => {
    if (startHeld || selected === null || writePending.current) return;
    begin(async () => {
      const title = meetingName.trim() === "" ? null : meetingName;
      const calendar = await chooseForStart();
      await startMeeting(selected, withSystem, { title, folderId: folderChoice.folderId, ...(calendar ? { calendar } : {}) });
      setMeetingName(name => name === meetingName ? "" : name);
      setCalendarChoice(null);
      setPickerOpen(false);
    });
  };

  const lost = recording && !stalled ? lostSourcesLine(status.lostSources) : null;
  const unheard = recording && !stalled && unheardOthers(status.lostSources) !== null;
  const disk = recording && !stalled ? recordingFileLine(status.recordingFile, lost !== null) : null;
  const unsaved = recording && !stalled && status.recordingFile.failing !== null;
  // Audio that isn't saved goes before a lost device. Room that is running out goes after it.
  const fileCaveat = disk ? (
    <p className="caveat warn">
      <strong>{disk}</strong>
      {unsaved ? " What is said meanwhile is lost. What was recorded before is kept." : null}
      {status.recordingFile.failing === "disk-full" ? " The note needs space too, so free some before you stop." : null}
    </p>
  ) : null;

  // Visible wherever they apply, live or idle: each is something that failed
  // or something to do now.
  const caveats = (
    <>
      {stalled ? (
        /*
         * A different sentence from the one below, because a different thing
         * has happened: there the recording continues and the transcript
         * does not, here neither does. The one instruction that matters is
         * the same in both — press Stop — because that is what turns what
         * was captured into a note.
         */
        <p className="caveat warn">
          <strong>The recording stopped unexpectedly.</strong>{" "}
          {status.transcriptFailure ??
            "The recording thread ended without saying why."}{" "}
          Nothing further is being captured. Stop will still transcribe what
          was recorded before it stopped, and Discard will throw it away.
        </p>
      ) : null}
      {unsaved ? fileCaveat : null}
      {lost ? (
        <p className="caveat warn">
          <strong>{lost}</strong>{" "}
          {lostSourcesAdvice(status.lostSources)}
        </p>
      ) : null}
      {unheard ? <p className="caveat">{unheardAdvice(navigator.platform)}</p> : null}
      {unsaved ? null : fileCaveat}
      {transcriptEnded ? (
        /*
         * The provider's own sentence, which is why `MeetingError::
         * ProviderFault` carries which of the two sockets died: "the
         * connection failed" would send someone looking at their network.
         *
         * Marked rather than red-texted, the same split `.caveat.warn` was
         * introduced for: nothing here has failed in a way that needs
         * repairing right now. The recording is running and the note will
         * still be produced -- from the whole-file pass, which reads the
         * complete audio and does not depend on the provider that died.
         */
        <p className="caveat warn">
          <strong>The live transcript stopped.</strong>{" "}
          {status.transcriptFailure ??
            "The transcription task ended without saying why."}{" "}
          {unsaved ? null : "Recording continues. "}
          When you stop, the app will try to transcribe the saved audio.
          {unsaved ? null : " If that fails, it will keep the available captions."}
        </p>
      ) : null}
      {recording && notesFlushFailed && <p className="caveat">The meeting window couldn't confirm your latest edit. Stop and save will keep the current draft. Discard anyway deletes the recording.</p>}
      {outcome && outcome.outcome !== "saved" ? <OutcomeCaveat outcome={outcome} /> : null}
    </>
  );
  const chips = (
    <>
      {/* Chosen here as on Dictation, one choice for both tasks
          (KNEG-341, KNEG-364): the rows sit under a heading that
          says so, and the `title` says choosing here changes
          dictation's too. The footer runs the five-second test;
          it is left off while one listens, so it is never a press
          that does nothing. */}
      <ChipMenu
        icon="microphone"
        name="Microphone"
        label={microphone.label}
        title={microphone.title}
        options={microphone.options}
        onChoose={chooseMicrophone}
        {...(checking ? {} : { footer: { label: "Test microphone", onClick: testMicrophone } })}
      />
      {/* Unpressed, not just disabled, where system audio cannot be
          captured: a pressed "Other participants" beside a caution
          saying they cannot be recorded would be two answers on one
          screen. The request itself is kept, so the chip comes back
          pressed where the capture does. */}
      <Chip
        icon="others"
        label="Other participants"
        pressed={wantSystem && systemAudioAvailable}
        disabled={!systemAudioAvailable}
        title={
          status.systemAudio.state === "available"
            ? "Record what the other participants say"
            : "Can't be recorded on this computer"
        }
        onClick={() => setWantSystem((want) => !want)}
      />
      {/* Named as Dictation's are: "Deepgram" or "Swedish" alone
          says nothing about which setting it is the value of.
          The label stays whole inside the name (WCAG 2.5.3). */}
      <ChipMenu
        ref={providerMenuRef}
        icon="computer"
        name="Meeting transcription"
        label={transcriberName}
        options={providerOptions}
        onChoose={(id) => {
          const write = providerChoice(id, data.provider, engines ? engines.chosen : undefined);
          if (write === null) return;
          choose(() => applyMeetingChoice(write, enginesRead.reload));
        }}
        footer={{ label: "More in Settings…", onClick: () => onGoTo("meeting-settings") }}
      />
      <ChipMenu
        ref={languageMenuRef}
        icon="language"
        name="Language"
        label={language}
        options={languageOptions}
        onChoose={(id) => {
          if (id !== data.language.trim()) choose(() => setMeetingLanguage(id));
        }}
        footer={{ label: "Another language in Settings…", onClick: () => onGoTo("meeting-settings") }}
      />
      {/* The summary, written here like the provider and the language
          (Settings > Cleanup & summaries keeps its own switch). Where
          the provider and model are not chosen yet there is nothing
          to turn on -- Rust refuses it -- so the chip says so and
          goes where they are chosen. */}
      {summaryConfigured(summaries) ? (
        <Chip
          icon="notes"
          label="Summary"
          pressed={summaries.enabled}
          title={
            summaries.enabled
              ? "A summary is made of each meeting when it ends"
              : "Make a summary of each meeting when it ends"
          }
          onClick={() => choose(() => setSummarySettings({ ...summaries, enabled: !summaries.enabled }))}
        />
      ) : (
        <Chip
          icon="notes"
          label="Summary: needs setup"
          chevron
          title="Choose a summary provider and model in Cleanup & summaries"
          onClick={() => onGoTo("intelligence")}
        />
      )}
      {/* Written here too (Settings > Meetings keeps its own switch and
          says what's missing). See `speakerLabelsChip` and the head of
          this file for why it isn't always a toggle. */}
      {speakerLabels === null ? null : speakerLabels.kind === "setup" ? (
        <Chip
          icon="speakers"
          label="Speaker labels: needs setup"
          chevron
          title={speakerLabels.title}
          onClick={() => onGoTo("meeting-settings")}
        />
      ) : current === "finishing" ? (
        speakerLabels.pressed ? <Chip icon="speakers" label="Speaker labels" /> : null
      ) : (
        <Chip
          icon="speakers"
          label="Speaker labels"
          pressed={speakerLabels.pressed}
          title={speakerLabels.title}
          onClick={() => void speakerLabelsRead.guard(() => setDiarizationEnabled(!speakerLabels.pressed))}
        />
      )}
      {/* Where the note goes (KNEG-365). Page state, not a
          setting: it applies to the next meeting started here and
          goes to Rust with it, so it holds however that meeting
          ends. */}
      <ChipMenu
        icon="folder"
        name="Folder"
        label={folderChoice.label}
        options={folderChoice.options}
        onChoose={(id) => setFolderId(id === "" ? null : Number(id))}
      />
    </>
  );
  // What the notice and the tile say, in every state.
  const savedOutcome = current === "idle" && outcome?.outcome === "saved" ? outcome : null;
  const savedLabel = savedOutcome === null ? null : meetingOutcomeLabel(savedOutcome);
  const destination = transcriber === null
    ? "Not set up"
    : transcriber.audioLeavesDevice
      ? `Sent to ${transcriber.name}`
      : "Transcribed on this computer";
  // A page opened while a meeting finishes has no start to count from, and a
  // clock at zero would say the meeting was empty.
  const liveClock = startedAt === null ? null : elapsedLabel(elapsed);
  const statusView = meetingStatus({
    state: current,
    saved: savedLabel === null ? null : savedLabel.text,
    ready: readiness.state === "ready",
    microphone: microphone.label,
    microphoneMissing: microphone.missing !== null,
    elapsed: liveClock,
    unsaved,
    destination,
  });
  // The meeting's own page, from its first second to the note it became.
  if (current === "starting") {
    return <div className="split-main"><div className="task-page task-page-live">
      <div className="task-notice"><StatusNotice tone={statusView.tone} wide {...statusView.notice} /></div>
      <h1 className="page-title" tabIndex={-1}>Preparing your meeting…</h1>
      <p className="muted" role="status">Keep the meeting window visible while the microphone starts.</p>
    </div></div>;
  }
  if (recording || current === "finishing" || savedOutcome !== null) {
    const notices = error || pollError || stalled || disk || lost || unheard || transcriptEnded || notesFlushFailed ||
      recovery.recoveringKey || recovery.recoveryOutcome || recovery.recoveryError ? (
        <div className="live-caveats">
          {error && !notesFlushFailed ? <p className="error">{error}</p> : null}
          {pollError ? <p className="error">Couldn't refresh meeting status: {pollError}</p> : null}
          {caveats}
          {recoveryNotes}
        </div>
      ) : null;
    return <MeetingLive
      current={current} status={status} statusView={statusView} unsaved={unsaved} savedOutcome={savedOutcome} savedLabel={savedLabel}
      destination={destination} liveTitle={savedOutcome ? lastTitle.current : liveTitle} startedAt={startedAt}
      liveClock={liveClock} rows={rows} notices={notices} chips={chips} footer={<>{upcomingSection}{recentSection(true)}</>}
      privacy={privacy} transcriberName={transcriberName} language={language} speakerLabels={speakerLabels}
      notesFlushFailed={notesFlushFailed} finalisation={finalisation} onOpenNote={onOpenNote} onReviewSummary={onReviewSummary}
      recordAnother={recordAnother} takeNotes={takeNotes} stop={stop}
      discard={() => discard(false)} discardAnyway={() => discard(true)}
    />;
  }

  // The title. Readiness answers "will starting work?"; when it will not, the
  // sentence under the title says why and the tile holds the fix.
  const hero = (
    <>
      <h1 id="meetings-title" className="page-title title-ink">Record a meeting</h1>
      <p className="page-sub">{meetingIntro(summaries.enabled)}</p>
      {readiness.state === "ready" ? (
        readiness.caution ? <p className="hero-note">{readiness.caution}</p> : null
      ) : (
        <>
          <p className="hero-note">{readiness.problem}</p>
          {readiness.detail ? <LearnMore>{readiness.detail}</LearnMore> : null}
        </>
      )}
    </>
  );

  return (
    <div className="split-main">
      <div className="task-page task-arrival">
        <div className="task-notice">
          <StatusNotice tone={statusView.tone} {...statusView.notice} />
        </div>
        <section data-surface="meetings.record" className="task task-meetings" aria-labelledby="meetings-title">
          <div className="task-hero" data-tone={statusView.tone}>
            {hero}
            {call === null ? null : (
              <div className="call-card">
                <span className="call-card-dot" aria-hidden="true" />
                <span className="call-card-text" role="status">
                  <span className="call-card-title">{call.name} is in a call</span>
                  <span className="call-card-detail">Detected just now. Nothing is recorded until you start.</span>
                </span>
                {/* Held back exactly as Start is (ruling R9), and recording
                    what the "Other participants" chip below says, as Start
                    does (R21): the card is a quicker way to the same start,
                    not a second choice about who is recorded. Both are pinned
                    by tools/visual-check/chip-menus.mjs check 10. */}
                <button
                  type="button"
                  className="glass-action call-card-record"
                  disabled={startHeld}
                  onClick={() => start(wantSystem && systemAudioAvailable)}
                >
                  Record this call
                  <span className="glass-action-end" aria-hidden="true"><Icon name="plus" size={12} /></span>
                </button>
              </div>
            )}
          </div>

          <div className="task-grid">
            <div className="picture-tile tile-dusk" data-tone={statusView.tone}>
              <div className="tile-weather" aria-hidden="true" />
              <span className="tile-label"><span className="tile-label-dot" aria-hidden="true" />{statusView.tile} · {timeOfDay(now)}</span>
              {/* No idle clock (KNEG-575): "00:00:00" filled the tile and, with
                  the options card grown beside it, put Start under the fold at
                  1280x800. The clock appears when there is time to show. */}
              <div className="tile-form">
                {candidates && candidates.events.length > 0 ? <div className="calendar-choice">
                  <div className="calendar-line">
                    <span>{chosenEvent ? calendarChipText(chosenEvent, now) : "Not linked"}</span>
                    <button type="button" className="glass-plain" disabled={starting} aria-expanded={pickerOpen} onClick={() => setPickerOpen(!pickerOpen)}>{chosenEvent ? "Change" : "Link to an event"}</button>
                    {chosenEvent ? <button type="button" className="glass-plain" disabled={starting} onClick={() => { setCalendarChoice({ mode: "none" }); setPickerOpen(false); }}>Don't link</button> : null}
                  </div>
                  {pickerOpen ? <div className="calendar-picker" role="group" aria-label="Choose an event">
                    {candidates.events.map(event => <button type="button" key={event.id} disabled={starting} aria-pressed={chosenEventId === event.id} onClick={() => { setCalendarChoice({ mode: "event", eventId: event.id }); setPickerOpen(false); }}>
                      <span>{upcomingTime(event, now)} · {eventTitle(event)}</span><small>{calendarProviderLabel(event.provider)}{event.meetingLike ? "" : " · no invitees"}</small>
                    </button>)}
                    <button type="button" disabled={starting} onClick={() => { setCalendarChoice({ mode: "none" }); setPickerOpen(false); }}>Don't link</button>
                    <button type="button" disabled={starting} onClick={() => setPickerOpen(false)}>Cancel</button>
                  </div> : null}
                </div> : null}
                {candidatesRead.error ? <p className="calendar-choice-error" role="alert">Couldn't read calendar choices: {candidatesRead.error} <button type="button" className="glass-plain" onClick={() => { void candidatesGuard(async () => {}); }}>Retry</button></p> : null}
                {startBlocked ? (
                  /* Needs setup always holds Start back (see Start's comment), so the
                     fix is the one thing to do next and takes the filled button. */
                  <button
                    type="button"
                    className="primary tile-cta"
                    onClick={() => {
                      const view = readiness.fix.view;
                      // The two choices this page makes itself open their menus; the
                      // rest are somewhere else.
                      if (view === "provider-menu") providerMenuRef.current?.open();
                      else if (view === "language-menu") languageMenuRef.current?.open();
                      else onGoTo(view);
                    }}
                  >
                    {readiness.fix.label}
                  </button>
                ) : null}
                {/* The meeting's name, the note's title (KNEG-365); left
                    blank, it uses the linked event or when the meeting started.
                    Rust caps a title at 200 characters. */}
                <input
                  type="text"
                  className="meeting-name"
                  value={meetingName}
                  maxLength={200}
                  placeholder={chosenEvent?.title?.trim() || "Name this meeting (optional)"}
                  aria-label="Meeting name (optional)"
                  onChange={(event) => setMeetingName(event.target.value)}
                />
                {/* Off whenever the page says Needs setup, not only when no
                    provider is selected: with a language the provider requires
                    left blank, `start_live` refuses (`resolve_provider_config`,
                    src-tauri/src/meeting.rs), so the button would lead straight
                    into an error, and with the saved provider unusable it would
                    record with one nobody chose. The page says what is wrong,
                    and its fix -- not this -- is the filled button then.
                    Records what the "Other participants" chip says, as the
                    call card does (R21): where system audio can't be captured
                    the chip reads unpressed, so Start doesn't ask for it
                    (KNEG-412). */}
                <button
                  type="button"
                  className="glass-action glass-action-wide glass-action-signal control-start"
                  disabled={startHeld}
                  onClick={() => start(wantSystem && systemAudioAvailable)}
                >
                  Start recording
                  <span className="glass-action-end" aria-hidden="true"><span className="start-dot" /></span>
                </button>
              </div>
            </div>

            <ControlBar strip={chips} privacy={privacy} label="this recording">
              {error ? <p className="error">{error}</p> : null}
              {pollError ? (
                <p className="error">{`Couldn't check whether a meeting app is in a call: ${pollError}`}</p>
              ) : null}
              {/* The microphone chip's own read and write (KNEG-364): a choice
                  that couldn't be saved, or a list that couldn't be read, in
                  view, with what the software said under Details. */}
              {microphoneRefresh.error !== null ? (
                <FailureLine text="The microphone choice couldn't be read or saved." detail={microphoneRefresh.error} />
              ) : null}
              {microphone.missing !== null ? (
                <p className="control-note">
                  Not connected, so meetings and dictation use the system default
                  until it is plugged back in.
                </p>
              ) : null}
              {/* The microphone check (KNEG-364). One live region from
                  "Listening" to what it heard, so the result is read out when
                  it replaces the line; the meter beside the line is decoration
                  (`LevelMeter`). Heard nothing is a caveat: something to look
                  at before a meeting, not a failure. A refusal or a failure is
                  `FailureLine`'s, outside the region, as an alert. */}
              {check !== null && check.state !== "failed" ? (
                <div className="microphone-check" role="status">
                  {check.state === "listening" ? (
                    <>
                      <p className="control-note">{MICROPHONE_CHECK_LISTENING}</p>
                      <LevelMeter session="microphone-check" source="microphone" />
                    </>
                  ) : (
                    <p className={check.result.heard ? "control-note" : "caveat"}>{microphoneCheckLine(check.result)}</p>
                  )}
                </div>
              ) : null}
              {check?.state === "failed" ? (
                <FailureLine text="The microphone couldn't be tested." detail={check.error} refusal={check.refusal} />
              ) : null}
              {/* Why the chip is off, said beside it in every state -- a
                  switched-off control with no reason on screen is the button
                  that silently does nothing. The failure is in view; why, which
                  names the platform's mechanism (about 70 words on macOS, and
                  PulseAudio, PipeWire and ALSA on Linux), is folded with the
                  device it would capture (KNEG-354). */}
              {status.systemAudio.state === "available" ? null : (
                <p className="control-note">Other participants can't be recorded on this computer.</p>
              )}
              {/* Believed, not tested, said in view rather than only in the fold
                  below: the one place a colleague would learn it (KNEG-351). */}
              {status.systemAudio.state === "available" && status.systemAudio.unverified ? (
                <p className="control-note">
                  Recording the other participants is available on this operating system but has never been tested here.
                </p>
              ) : null}
              {/* Said in view while it is on (KNEG-409): the switch is on
                  Settings > Meetings, and a note with no recording would
                  otherwise be the first anyone heard of it. */}
              {data.deleteRecordings ? (
                <p className="control-note">Recordings are deleted once each meeting is transcribed.</p>
              ) : null}
              {speakerLabelsRead.error !== null ? (
                <FailureLine text="Speaker labels couldn't be read or saved." detail={speakerLabelsRead.error} />
              ) : null}
              {speakerLabelsCost === null ? null : <p className="control-note">{speakerLabelsCost}</p>}
              {caveats}

              {/* The Interrupted rows are in Recent, below; what recovering one
                  did, and the sentence that changes what you get back, stay
                  here. What these are and how Recover works is folded. */}
              {recoverable.length > 0 ? (
                <>
                  <p className="caveat">
                    {interruptedNotice(recoverable) ?? earlierRecordingsNotice(recoverable)}{" "}
                    {recoverable.length === 1 ? "Recover or delete it" : "Recover or delete them"} under Recent, below; recovered audio may end abruptly.
                  </p>
                  <LearnMore>
                    <p>
                      These recordings are not attached to a saved note. Recover
                      uses the local whole-recording transcriber and saves any
                      notes typed during the meeting. Delete removes the
                      recording and those notes for good.
                    </p>
                    <p>
                      A meeting that was already saved as a note when it stopped keeps that note either
                      way: Recover puts the whole transcript into it, and Delete removes only the recording.
                    </p>
                  </LearnMore>
                </>
              ) : null}
              {recoveryNotes}

              <LearnMore
                summary={
                  status.systemAudio.state === "available"
                    ? "How the other participants are recorded"
                    : "Why they can't be recorded"
                }
              >
                <p>
                  {status.systemAudio.state === "unsupported"
                    ? status.systemAudio.reason
                    : `System audio: ${systemAudioValue(status.systemAudio)} — ${
                        status.systemAudio.state === "available"
                          ? `${status.systemAudio.mechanism} — ${status.systemAudio.device}`
                          : `${status.systemAudio.mechanism}. ${asSentence(status.systemAudio.reason)}`
                      }`}
                </p>
              </LearnMore>
            </ControlBar>
          </div>
        </section>
        {upcomingSection}
        {recentSection(false)}
      </div>
    </div>
  );
}
