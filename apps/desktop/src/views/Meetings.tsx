import { TaskLoading } from "../components/TaskLoading";
import { CalendarRecordingLine } from "../components/MeetingPanel";
import { calendarChipText, calendarProviderLabel, eventTitle, providerFreshness, startCalendarChoice, upcomingEmpty, upcomingEmptyLabels, upcomingTime } from "../lib/upcoming";
import { useFinalisationProgress } from "../lib/useFinalisationProgress";
import { MeetingProgress } from "../components/MeetingProgress";
import { askConfirm } from "../components/ConfirmDialog";
/**
 * Meetings: the recording task, the meeting under way, and the meetings
 * behind it.
 *
 * Four parts, the way the canvas draws them:
 *
 *   - **Idle**, a task page like Dictation's. The status notice says whether a
 *     meeting can be recorded (`lib/readiness.ts`, `lib/meetingNotice.ts`) and,
 *     when it cannot, the title carries the one problem and the Dusk tile the
 *     button that fixes it. Under the title, a card while a meeting application
 *     is in a call, with a way to record that call. Then the Dusk tile, with the
 *     clock, the meeting's name and Start, beside the white card: the microphone,
 *     chosen in its chip's menu and shared with dictation, whose footer runs a
 *     five-second "Test microphone" (KNEG-364) -- whether the other participants
 *     are captured, a choice kept on this page only, who transcribes in what
 *     language, each chosen in its chip's menu (`ChipMenu`), with the local
 *     windowed provider's models listed in the first of those, whether a summary is
 *     made, a toggle that is a link to Cleanup & summaries until a provider and
 *     model are chosen there, whether speakers are labelled, a toggle that is a
 *     link to Settings > Meetings until that is set up, and the folder the note
 *     is saved to. Then where the audio goes, which is never hidden, the caveats
 *     and what the microphone check heard.
 *     A local calendar choice supplies the event chip and name placeholder;
 *     Start refreshes the candidates and sends the event or explicit refusal.
 *     The name and the folder go to Rust with Start and stay with the meeting
 *     (KNEG-365); the page keeps neither for a meeting already running.
 *     While Settings > Meetings deletes each recording once its transcript
 *     is saved, a note in the card and the list's head say so, and the live
 *     view says it of a meeting started that way (KNEG-409).
 *   - **Live**, while a meeting is running, while it is finishing, and once it is
 *     saved: its state, a Dusk tile with the clock, how loud each capture is
 *     ("you", and "others" with system audio; `LevelMeter`, KNEG-371) and
 *     Discard and Stop, beside the live transcript and what is in effect -- the
 *     microphone the meeting actually opened, from Rust, not the one chosen now
 *     (KNEG-364). Finishing keeps the idle chips live, since turning Summary on
 *     then applies to the meeting being saved (below). Saved offers the note.
 *   - **Upcoming**, under either and before Recent: five cached calendar events,
 *     with independent loading, failure and provider freshness. Opening the page
 *     asks Rust for a throttled sync without holding rendering or Start.
 *   - **Recent**, under either: the meetings saved lately -- each opens its note
 *     in Notes -- and any recording an earlier session left behind, with Recover.
 *
 * Rendered by `App.tsx` straight into the card, with no `PageHeader`: the title
 * is the page's `h1`, and this page scrolls in its own `.split-main`.
 *
 * The provider and the language are chosen here, in their chips' menus, and
 * saved as they are chosen -- the same `meetings.provider` and
 * `meetings.language` Settings > Meetings sets, which keeps its own controls
 * (and the menus' footers go there, for a language the menu does not list).
 * The Summary toggle likewise writes `reasoning.summaries`, whole, as
 * Cleanup & summaries does; Rust refuses it where the settings are incomplete,
 * and the page shows why. The Speaker labels toggle writes `meetings.diarize`, as
 * Settings > Meetings does, and is read on its own: Rust reads it when a meeting
 * is saved, so Start has nothing to wait for and a failed read blanks nothing.
 * While a meeting runs or finishes that chip is a statement, not a control: the
 * pass may already have asked, so a press there might not reach this meeting.
 * Rust reads the language from the database when the meeting starts
 * (`start_live`); the provider is the one this page read back from
 * `meetings.provider` and passes to `meeting_start` itself. A choice is
 * written, then everything is read back, so the chip, the hero and the
 * privacy line follow what was saved rather than what was clicked. Start waits
 * while a write is in flight (`writing`): that is the save this page now has to
 * race, and a Start pressed before it landed would use the value the page was
 * still showing -- and, once it has, until the configuration review has
 * answered for the new values (`startHeld`). The hero's "Choose a provider" and the language fix open
 * those same menus rather than navigating; its other fixes still navigate.
 * The live view's chips stay static: a running meeting has its provider and
 * language already. The idle chips stay live while a meeting is finishing
 * (being saved after Stop): turning Summary on then applies to the meeting
 * being saved, because its summary is enqueued when the note is saved, while
 * a provider or language change applies to the next meeting.
 *
 * Two things it refuses to do, carried over from the screen it came out of.
 *
 * It does not decide which providers can be used -- that comes from Rust,
 * along with the reason each one cannot, and `selectProvider` only picks among
 * the usable ones.
 *
 * It does not report a meeting as recording both sources when it is recording
 * one. `Sources` comes back from `meeting_start` saying what actually opened,
 * and that is what the live view says (`recordedSources`, `lib/meetingView.ts`).
 *
 * Meeting state arrives from Rust by event as well as by read: a meeting can
 * be started from the notification window whether or not this page is open,
 * so it reads the live state when it mounts and follows the events after
 * that. Calendar plan changes have their own event and reread the status in
 * both recording windows; progress events do not carry a changed link.
 * (The meeting hotkey starts nothing yet -- `shortcuts.rs` dispatches
 * it as "Meeting capture is not built yet.") Detection has no event -- only
 * an offer does -- so while no meeting is running the page reads
 * `meeting_status` again every five seconds for the call card, and stops as
 * soon as one starts or the page is left.
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { Chip } from "../components/Chip";
import { ChipMenu, type ChipMenuHandle } from "../components/ChipMenu";
import { ControlBar } from "../components/ControlBar";
import { FailureLine } from "../components/FailureLine";
import { Icon } from "../components/Icon";
import { LearnMore } from "../components/LearnMore";
import { LevelMeter } from "../components/LevelMeter";
import { formatClock } from "../components/RecordingPlayer";
import { StatusNotice } from "../components/StatusNotice";
import { languageLabel, privacyLines } from "../lib/controlBar";
import { timeOfDay } from "../lib/dayGroups";
import {
  cancelMeeting,
  checkMicrophone,
  flushMeetingPanelNotes,
  getFolders,
  getMeetingDeleteRecordings,
  getMeetingKeyterms,
  getMeetingLanguage,
  getMeetingProvider,
  getMeetingProviders,
  getInputDevice,
  getInputDevices,
  getLocalStatus,
  getMeetingLocalModel,
  getMeetingStatus,
  getUpcomingMeetings,
  getMeetingCalendarCandidates,
  syncCalendarsIfStale,
  onCalendarChanged,
  onMeetingPlanChanged,
  getNoteSummaries,
  getRecoverableRecordings,
  getSherpaStatus,
  getSummarySettings,
  getDiarizationStatus,
  setDiarizationEnabled,
  setMeetingLanguage,
  setMeetingLocalModel,
  setMeetingProvider,
  onMeetingOutcome,
  onMeetingState,
  onMeetingTranscript,
  deleteMeetingRecordings,
  recoverMeetingRecording,
  setInputDevice,
  setSummarySettings,
  startMeeting,
  stopMeeting,
  focusMeetingNotes,
  type Detected,
  type CalendarLinkChoice,
  type MeetingOutcome,
  type MeetingState,
  type MicrophoneCheck,
  type RecoverableRecording,
  type Sources,
} from "../lib/ipc";
import {
  availabilityLabel,
  languageRequiredWarning,
  meetingIsLive,
  meetingOutcomeLabel,
  meetingStateLabel,
  systemAudioValue,
} from "../lib/labels";
import { emptyLiveTranscript, foldTranscriptEvent, liveRows, type LiveRow } from "../lib/liveTranscript";
import { meetingStatus } from "../lib/meetingNotice";
import { transcriberLabel } from "../lib/meetingModel";
import { providerChoice, providerMenu, selectProvider } from "../lib/meetingProvider";
import {
  activeCall,
  discardQuestion,
  elapsedLabel,
  folderMenu,
  interruptedTitle,
  liveElapsed,
  liveMicrophone,
  meetingLanguageMenu,
  meetingIntro,
  meetingMicrophone,
  MICROPHONE_CHECK_LISTENING,
  microphoneCheckLine,
  privacyProvider,
  speakerLabelsChip,
  speakerLabelsNote,
  recentMeta,
  recentPicture,
  recordedSources,
  sameMeetingStart,
  summaryPrivacyLine,
} from "../lib/meetingView";
import { earlierRecordingsNotice, interruptedMeta, interruptedNotice, unfinishedSummary, UNFINISHED_PILLS } from "../lib/interruptedNotice";
import type { ViewId } from "../lib/navigation";
import { localProviderProblem, meetingReadiness } from "../lib/readiness";
import { summaryConfigured } from "../lib/summaryConfigured";
import { useMeetingReviewFor } from "../lib/useMeetingReview";
import { message, useRefresh } from "../lib/useRefresh";
import { useTauriEvent } from "../lib/useTauriEvent";

/** How often detection is read again while no meeting is running. */
const DETECTION_POLL_MS = 5000;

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

/** "Recording from 1 Sep" as it reads inside a sentence. */
function lowerFirst(text: string): string {
  return text.charAt(0).toLowerCase() + text.slice(1);
}

export function Meetings({
  onGoTo,
  onOpenNote,
}: {
  /** Where the setup fix, the chips and Recent's Calendar take you. */
  onGoTo: (id: ViewId) => void;
  /** Opens a Recent meeting's note in Notes. */
  onOpenNote: (id: number) => void;
}) {
  const finalisation = useFinalisationProgress();
  // Everything Start, Stop and the privacy line depend on, read together:
  // the summary settings are here, so while they load or fail the line has
  // nothing to go on and the page shows no control bar at all rather than a
  // line that might leave a summary out.
  // Whether recordings are deleted once transcribed is read with them too:
  // the page says so whenever it is on (KNEG-409), and a failure to read it
  // must not leave the page saying nothing.
  const load = useCallback(async () => {
    const [providers, status, provider, recoverable, language, keyterms, summaries, deleteRecordings] =
      await Promise.all([
        getMeetingProviders(),
        getMeetingStatus(),
        getMeetingProvider(),
        getRecoverableRecordings().then(rows => ({ rows, warning: rows[0]?.cleanupWarning ?? null }))
          .catch((cause: unknown) => ({ rows: [] as RecoverableRecording[], warning: String(cause) })),
        getMeetingLanguage(),
        getMeetingKeyterms(),
        getSummarySettings(),
        getMeetingDeleteRecordings(),
      ]);
    return { providers, status, provider, recoverable: recoverable.rows, recoveryWarning: recoverable.warning, language, keyterms, summaries, deleteRecordings };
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
  // Calendar cache reads never join the page's main read. A slow provider
  // sync cannot delay recording, Recent, or the cached upcoming rows.
  const loadUpcoming = useCallback(() => getUpcomingMeetings(5), []);
  const upcomingRead = useRefresh(loadUpcoming);
  const candidatesRead = useRefresh(getMeetingCalendarCandidates);
  const [calendarChoice, setCalendarChoice] = useState<CalendarLinkChoice | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [syncError, setSyncError] = useState<string | null>(null);
  const syncRequest = useRef<Promise<unknown> | null>(null);
  const [starting, setStarting] = useState(false);
  const startPending = useRef(false);
  const upcomingGuard = upcomingRead.guard;
  const candidatesGuard = candidatesRead.guard;
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onCalendarChanged(() => {
      if (disposed) return;
      setSyncError(null);
      void upcomingGuard(async () => {});
      void candidatesGuard(async () => {});
    }).then(stop => {
      if (disposed) { stop(); return; }
      unlisten = stop;
      // Keep one request across React's effect replay, too. Rust owns the
      // five-minute throttle; this page has no calendar timer or focus sync.
      syncRequest.current ??= syncCalendarsIfStale();
      void syncRequest.current.catch(cause => { if (!disposed) setSyncError(message(cause)); });
    }).catch(cause => { if (!disposed) setSyncError(message(cause)); });
    return () => { disposed = true; unlisten?.(); };
  }, [upcomingGuard, candidatesGuard]);
  // What the two local providers need on this computer (KNEG-387), read on
  // their own for the same reason: a failure leaves both unknown, which holds
  // nothing back, and Start still says what went wrong.
  const loadEngines = useCallback(async () => {
    const [whisper, sherpa, meetingModel] = await Promise.all([getLocalStatus(), getSherpaStatus(), getMeetingLocalModel()]);
    return { whisper, sherpa, meetingModel };
  }, []);
  const enginesRead = useRefresh(loadEngines);
  const engines = enginesRead.data ?? null;
  // The microphone meetings and dictation both record (KNEG-341), chosen in
  // the chip's menu here as on Dictation (KNEG-364), read on its own: a
  // failed read leaves the chip saying the default, which is what a meeting
  // falls back to anyway, with the failure in view under the bar. A choice is
  // written through this read's `guard`, so it is read back -- the chip names
  // what was saved -- and a failure to save it is in view the same way.
  const loadMicrophone = useCallback(async () => {
    const [devices, chosen] = await Promise.all([getInputDevices(), getInputDevice()]);
    return { devices, chosen };
  }, []);
  const microphoneRefresh = useRefresh(loadMicrophone);
  const microphoneRead = microphoneRefresh.data ?? null;
  const microphone = meetingMicrophone(microphoneRead?.devices ?? null, microphoneRead?.chosen ?? null);
  /**
   * The five-second "Test microphone" (KNEG-364): listening, what it heard,
   * or why it couldn't. `null` before the first. Start is held while it
   * listens, and a choice made meanwhile applies to the next check -- this
   * one keeps the microphone it opened, as a meeting does.
   */
  const [check, setCheck] = useState<
    | { state: "listening" }
    | { state: "done"; result: MicrophoneCheck }
    | { state: "failed"; error: string }
    | null
  >(null);
  const checking = check?.state === "listening";
  // The folders the Folder chip offers (KNEG-365), read on their own for the
  // same reason: a failure leaves only "No folder", which is where a note
  // goes anyway, and nothing else on the page waits for them.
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

  const [state, setState] = useState<MeetingState | null>(null);
  const [wantSystem, setWantSystem] = useState(true);
  /**
   * What the next meeting started here is saved as (KNEG-365): its name, and
   * the folder chosen in the Folder chip. Kept on this page only, like
   * `wantSystem`, and handed to Rust at Start, which keeps them with the
   * meeting however it ends. The name clears once a start from here works.
   */
  const [meetingName, setMeetingName] = useState("");
  const [folderId, setFolderId] = useState<number | null>(null);
  const [sources, setSources] = useState<Sources | null>(null);
  const [transcript, setTranscript] = useState(emptyLiveTranscript);
  const [outcome, setOutcome] = useState<MeetingOutcome | null>(null);
  const stopPending = useRef(false);
  const [notesFlushFailed, setNotesFlushFailed] = useState(false);
  /** A provider or language write is in flight: Start waits for it. */
  const [writing, setWriting] = useState(false);
  const providerMenuRef = useRef<ChipMenuHandle>(null);
  const languageMenuRef = useRef<ChipMenuHandle>(null);
  const [recoveringKey, setRecoveringKey] = useState<string | null>(null);
  const [recoveryError, setRecoveryError] = useState<string | null>(null);
  /** The recording being deleted, or "*" while all of them are. */
  const [deletingKey, setDeletingKey] = useState<string | null>(null);
  /** Whether the list of recordings with no note is open, when there are too many to show at once. */
  const [reviewing, setReviewing] = useState(false);
  const [recoveryOutcome, setRecoveryOutcome] = useState<MeetingOutcome | null>(null);
  /** Detection as last read, by the load or by the poll -- whichever was later. */
  const [detected, setDetected] = useState<readonly Detected[] | null>(null);
  /** The detection poll's own failure, which the next poll that works clears. */
  const [pollError, setPollError] = useState<string | null>(null);
  /** When the running meeting started, from Rust's `elapsedSeconds`; `null` with none running. */
  const [startedAt, setStartedAt] = useState<Date | null>(null);
  /** When this page saw the meeting stall, which is where its clock stops. */
  const [stalledAt, setStalledAt] = useState<Date | null>(null);
  /** The clock's "now", moved on once a second while a meeting records. */
  const [clockNow, setClockNow] = useState(() => new Date());
  /** What was heard in the meeting just saved, kept for the page that says so. */
  const [savedRows, setSavedRows] = useState<readonly LiveRow[]>([]);
  const liveRowsNow = useRef<readonly LiveRow[]>([]);
  /** The saved meeting's name: `status.plan` is gone by then. */
  const lastTitle = useRef("Meeting");
  const checkGeneration = useRef(0);
  useEffect(() => () => { checkGeneration.current++; }, []);


  // Subscribed once each, and removed when the page closes even before
  // `listen` has resolved (`useTauriEvent`).
  useTauriEvent<void>(onMeetingPlanChanged, () => { void reload(); }, cause => setPollError(message(cause)));
  useTauriEvent(onMeetingState, (next) => {
    setState(next);
    if (next === "idle") { setSources(null); setNotesFlushFailed(false); }
    // A new meeting's own outcome has not happened yet, so the last one's
    // "Saved as note ..." must not sit under it. Start clears it too, but a
    // meeting started from the notification window never passes through
    // this page's Start. The same for what the last microphone check heard;
    // a result still in flight is invalidated.
    if (next === "recording") {
      setOutcome(null);
      checkGeneration.current++; setCheck(null);
    }
    // The state event carries the state and nothing else, and the sentence
    // explaining it lives on `MeetingStatus`. Reloading is how it gets here
    // -- the same thing the outcome listener below does, for the same reason.
    // Both failure states, because both put a sentence on screen and a state
    // that arrived without one would render the caveat empty. And
    // `recording`, because a meeting started from the notification window
    // while this page is open brings its provider, its sources and its
    // running time only on `MeetingStatus` too -- without the read, the
    // live view would name this page's provider rather than the one
    // actually in use, and that is where it says whether the audio leaves
    // this computer.
    if (
      next === "recording" ||
      next === "recording-without-transcript" ||
      next === "stalled"
    ) {
      void reload();
    }
  });
  // Folded rather than replaced: `foldTranscriptEvent` keeps a line open
  // while each partial extends it and closes it when one does not, so the
  // live view reads as lines of a conversation rather than as the latest
  // few seconds per source.
  useTauriEvent(onMeetingTranscript, (event) => {
    setTranscript((prev) => foldTranscriptEvent(prev, event));
  });
  useTauriEvent(onMeetingOutcome, (result) => {
    setOutcome(result);
    setSavedRows(result.outcome === "saved" ? liveRowsNow.current : []);
    setTranscript(emptyLiveTranscript());
    void reloadAll();
  });

  // Every read of the status resets what is counted from it: detection, and
  // when the meeting started, which the clock below is read against. Only a
  // meeting that is running has a start: `elapsedSeconds` is 0 otherwise, and
  // a start taken from it would be the time of the read.
  const loadedStatus = data?.status ?? null;
  useEffect(() => {
    if (loadedStatus === null) return;
    setDetected(loadedStatus.detected);
    setStartedAt(
      meetingIsLive(loadedStatus.state)
        ? new Date(Date.now() - loadedStatus.elapsedSeconds * 1000)
        : null,
    );
  }, [loadedStatus]);

  const currentState: MeetingState | null = state ?? loadedStatus?.state ?? null;
  const idle = currentState === "idle";
  const previousState = useRef<MeetingState | null>(null);
  useEffect(() => {
    // A second recording on this visit needs a new local snapshot as well.
    // The initial snapshot is already owned by useRefresh above.
    if (currentState === "idle" && previousState.current !== null && previousState.current !== "idle") {
      void candidatesGuard(async () => {});
    }
    previousState.current = currentState;
  }, [currentState, candidatesGuard]);
  // Kept here rather than asked for every second: the runtime owns the
  // clock, and an IPC round trip a second for a timer is arithmetic's job.
  // Each tick reads the time since the start (`liveElapsed`) rather than
  // adding a second, so a window throttled in the background, whose ticks
  // arrive seldom, still shows the right time when they do. Stopped while
  // stalled, at the moment this page saw the stall: nothing is being
  // recorded then, and a clock still running would say otherwise.
  const ticking = currentState === "recording" || currentState === "recording-without-transcript";
  const stalledNow = currentState === "stalled";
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

  // Detection is only read, never pushed -- only an offer has an event -- so
  // the call card would otherwise go on saying Zoom is in a call long after
  // the call ended. Only `detected` is taken from the poll: the state comes
  // from events, and a second writer of it would race them. A failed read
  // is shown until one succeeds, in its own state rather than the page's
  // `error`: clearing that on the next good poll would also clear a Start
  // or Stop failure nobody had read yet.
  useEffect(() => {
    if (!idle) return undefined;
    let disposed = false;
    const timer = window.setInterval(() => {
      getMeetingStatus()
        .then((next) => {
          if (disposed) return;
          setDetected(next.detected);
          setPollError(null);
        })
        .catch((cause: unknown) => { if (!disposed) setPollError(message(cause)); });
    }, DETECTION_POLL_MS);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      // The poll stops while a meeting runs; what it last said is not news
      // by the time it starts again.
      setPollError(null);
    };
  }, [idle]);

  const rows = useMemo(() => liveRows(transcript), [transcript]);
  liveRowsNow.current = rows;

  // Computed defensively before `data` is known to have loaded, and reused
  // below once it has, so the review hook can sit above the loading guard
  // rather than after it -- a hook cannot be called only on some renders.
  const usable = (data?.providers ?? []).filter(
    (p) => p.availability.state === "available",
  );
  // No `chosen`: the menu saves a choice and the page reads it back, so what
  // is shown is what was saved. The saved choice wins over
  // the first usable provider, exactly as on Settings > Meetings, so the two
  // screens name the same provider, and this page passes it to `meeting_start`
  // itself -- Rust does not read `meetings.provider` at start. The
  // notification's Record button reads the same key but not through this
  // fallback: it passes the saved id as it is, or `local` when nothing is
  // saved (`RECORD_WITH`), which is why a meeting it started is named from
  // `status.provider` below. `lib/meetingProvider.ts` says why the fallback
  // never writes (KNEG-317).
  const { selected, savedUnusable } = selectProvider(
    null,
    data?.provider ?? null,
    usable.map((p) => p.id),
  );
  // The saved language, not a draft: the review has to describe the language
  // `start_live` will read back from the database.
  const { review, current: reviewCurrent } = useMeetingReviewFor(
    selected,
    data?.language ?? "",
    (data?.keyterms ?? []).join("\n"),
  );
  if (!data) return <TaskLoading task="meetings" error={error} />;

  const { providers, status, recoverable, summaries } = data;
  const recent = recentRead.data;
  const current = state ?? status.state;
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
  const selectedProvider = providers.find((p) => p.id === selected) ?? null;
  const savedProvider = savedUnusable
    ? (providers.find((p) => p.id === savedUnusable) ?? null)
    : null;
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
    localProblem: localProviderProblem(selected, engines?.whisper ?? null, engines?.sherpa ?? null, engines?.meetingModel ?? null),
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
  const liveSources = sources ?? status.sources;
  // The running meeting's name, from Rust rather than this page: a meeting
  // started from the notification window has none, and one started here may
  // have been named before the page was last mounted (KNEG-365).
  const liveTitle = status.plan?.title ?? "Meeting";
  const language = languageLabel(data.language.trim() === "" ? [] : [data.language.trim()]);
  // The privacy fact, never hidden: whether this meeting's audio leaves this
  // computer, from `audioLeavesDevice` -- the field Rust sets for exactly that
  // question -- and, when an automatic summary will send the transcript
  // somewhere, where (`summaryPrivacyLine`). With no provider nothing can
  // start, so nothing is sent.
  const summaryLine = summaryPrivacyLine(summaries);
  // Not the fallback while Start waits on an unusable saved provider: nothing
  // is sent until somebody chooses (`privacyProvider`).
  const sentTo = privacyProvider(liveProvider, selectedProvider, savedUnusable !== null);
  const privacy = [
    ...privacyLines(
      sentTo
        ? {
            isLocal: !sentTo.audioLeavesDevice,
            leavesDevice: sentTo.audioLeavesDevice,
            destination: sentTo.name,
          }
        : { isLocal: false, leavesDevice: false, destination: "", problem: "not set up" },
      null,
    ),
    ...(summaryLine === null ? [] : [summaryLine]),
  ];
  // The card is for a call nobody is recording yet. While one is being
  // recorded or transcribed there is nothing it could offer.
  const call = current === "idle" ? activeCall(detected ?? status.detected) : null;
  const candidates = candidatesRead.data;
  const chosenEventId = calendarChoice?.mode === "event" ? calendarChoice.eventId : calendarChoice?.mode === "none" ? null : candidates?.auto;
  const chosenEvent = candidates?.events.find(event => event.id === chosenEventId) ?? null;
  const upcoming = upcomingRead.data;
  const emptyUpcoming = upcoming ? upcomingEmpty(upcoming) : null;
  const upcomingSection = <section className="upcoming" aria-labelledby="upcoming-title">
    <div className="history-head"><h2 id="upcoming-title" className="section-label">upcoming</h2></div>
    {upcomingRead.error ? <div className="recent-error" role="alert">
      <p className="error">Couldn't load upcoming meetings: {upcomingRead.error}</p>
      <button type="button" className="pill" onClick={() => { void upcomingGuard(async () => {}); }}>Retry</button>
    </div> : !upcoming ? <div className="upcoming-loading" role="status" aria-label="Loading upcoming meetings">
      {[0, 1, 2].map(row => <span key={row} className="task-placeholder" aria-hidden="true" />)}
    </div> : <>
      {emptyUpcoming ? <p className="history-note">{upcomingEmptyLabels[emptyUpcoming]} {emptyUpcoming !== "no-events" ? <button type="button" className="pill" onClick={() => onGoTo("calendar")}><Icon name="calendar" size={16} />Calendar</button> : null}</p>
        : <ul className="upcoming-rows">{upcoming.events.map(event => <li key={event.id}>
          <span className="upcoming-time">{upcomingTime(event, now)}</span><span className="upcoming-title" dir="auto">{eventTitle(event)}</span><span className="upcoming-provider">{calendarProviderLabel(event.provider)}</span>
        </li>)}</ul>}
      {!emptyUpcoming && upcoming.hasMore ? <p className="history-note">and more this week</p> : null}
      <div className="calendar-freshness">{upcoming.providers.filter(provider => provider.connected).map(provider => {
        const freshness = providerFreshness(provider, now);
        return <p key={provider.provider}>{freshness.settings ? <button type="button" className="calendar-settings-link" onClick={() => onGoTo("calendar")}>{freshness.text}</button> : freshness.text}</p>;
      })}</div>
    </>}
    {syncError ? <p className="calendar-freshness error" role="alert">Couldn't sync calendars: {syncError} <button type="button" className="calendar-settings-link" onClick={() => onGoTo("calendar")}>See Settings</button></p> : null}
  </section>;

  // The two menus. A choice is written and then everything is read back
  // (`guard`), so `selected`, the review, the hero and the privacy line all
  // follow the saved value. Choosing what is already saved writes nothing --
  // except the fallback shown when the saved provider cannot be used: that one
  // is not what is saved, so choosing it is the write that replaces it.
  const providerOptions = providerMenu(
    providers,
    data.provider,
    selected,
    engines ? { models: engines.whisper.models, chosen: engines.meetingModel } : null,
  );
  const transcriberName = transcriberLabel(transcriber, engines?.whisper.models ?? [], engines?.meetingModel ?? null);
  const languageOptions = meetingLanguageMenu(data.language, selectedProvider);
  // Its `folderId` is the folder Start sends: the one the chip names, so a
  // folder deleted in Notes since it was chosen here is no folder.
  const folderChoice = folderMenu(folders, folderId);
  const choose = (write: () => Promise<void>) => {
    // One write at a time, as Dictation's switch does: a second choice made
    // while the first is in flight is ignored, so `writing` clears only when
    // the one write it stands for has landed.
    if (writing) return;
    setWriting(true);
    void guard(write).finally(() => setWriting(false));
  };

  // The microphone chip's choice: written, then the microphone read again,
  // through that read's own `guard`. Shared with dictation (KNEG-341), so
  // this changes its microphone too, as the chip's title says.
  const chooseMicrophone = (id: string) => {
    checkGeneration.current++; setCheck(null);
    void microphoneRefresh.guard(() => setInputDevice(id || null));
  };
  // "Test microphone": Rust opens the saved microphone for five seconds and
  // sends its level as `microphone-check` meanwhile (KNEG-364). Its refusals
  // -- a meeting under way, a dictation recording, a check already running --
  // start "Not now: ", and `FailureLine` shows them as the line itself.
  const testMicrophone = () => {
    if (checking) return;
    const generation = ++checkGeneration.current;
    setCheck({ state: "listening" });
    checkMicrophone()
      .then((result) => { if (generation === checkGeneration.current) setCheck({ state: "done", result }); })
      .catch((cause: unknown) => { if (generation === checkGeneration.current) setCheck({ state: "failed", error: message(cause) }); });
  };

  const start = (withSystem: boolean) => {
    if (startHeld || startPending.current) return;
    startPending.current = true;
    setStarting(true);
    void guard(async () => {
      setOutcome(null);
      setCheck(null);
      // The outcome event clears the last meeting's lines; this makes sure a
      // new meeting never opens on them should that event not have arrived.
      setTranscript(emptyLiveTranscript());
      // Rust tidies the name (`note_title`); a blank one is no name.
      const title = meetingName.trim() === "" ? null : meetingName;
      // Resolve Auto again at the point of Start. Explicit event/none choices
      // remain explicit even if the cache changed; Rust validates their ids.
      let calendar = calendarChoice ?? undefined;
      try {
        const candidates = await getMeetingCalendarCandidates();
        calendar = startCalendarChoice(candidates, calendarChoice);
        candidatesRead.clearError();
      } catch (cause) {
        // Calendar context is optional. Preserve an explicit choice, otherwise
        // leave Auto to Rust, which can record with a calendar-unreadable notice.
        candidatesRead.fail(cause);
      }
      setSources(await startMeeting(selected, withSystem, { title, folderId: folderChoice.folderId, ...(calendar ? { calendar } : {}) }));
      // That meeting has the name now; the next one starts unnamed. The
      // folder stays chosen, as the chips do.
      setMeetingName("");
      setCalendarChoice(null);
      setPickerOpen(false);
    }).finally(() => { startPending.current = false; setStarting(false); });
  };
  const stop = () => {
    if (stopPending.current) return;
    stopPending.current = true;
    void guard(async () => {
      setNotesFlushFailed(false);
      setOutcome(await stopMeeting(status.sessionId));
    }).finally(() => { stopPending.current = false; });
  };
  // Discard asks first, with what is about to be lost (KNEG-394): it sat
  // beside Stop and save and deleted the recording on one click. True only
  // for a yes about the meeting still running; saying no changes nothing, and
  // the meeting goes on recording.
  const confirmDiscard = async (question: (elapsedSeconds: number) => string): Promise<boolean> => {
    const before = await getMeetingStatus();
    if (!meetingIsLive(before.state)) return false;
    const began = Date.now() - before.elapsedSeconds * 1000;
    // The page's clock, which stops at a stall, when it has one; Rust's
    // count before the page has read a start, so the length is never
    // "under a minute" for a meeting it has not timed yet.
    if (!(await askConfirm(question(startedAt === null ? before.elapsedSeconds : elapsed), { confirm: "Discard recording", destructive: true }))) return false;
    // The question holds the page, so the meeting may have changed while it
    // was open: stopped from its own window, or stopped and another one
    // started. Nothing is discarded unless the meeting asked about is still
    // running -- otherwise the page shows what happened instead.
    const after = await getMeetingStatus();
    return meetingIsLive(after.state) && sameMeetingStart(began, after, Date.now());
  };
  const discard = () => {
    void guard(async () => {
      if (!(await confirmDiscard((seconds) => discardQuestion(seconds)))) return;
      try { await flushMeetingPanelNotes(); }
      catch (cause) { setNotesFlushFailed(true); throw cause; }
      setNotesFlushFailed(false);
      await cancelMeeting(status.sessionId);
    });
  };
  // Discard without asking the meeting window again: it already didn't
  // answer. `cancel` still keeps the notes Rust holds (`notes.take()`,
  // `meeting.rs`), so what is lost is an edit the window hadn't sent -- the
  // question says so (KNEG-418).
  const discardAnyway = () => {
    void guard(async () => {
      if (!(await confirmDiscard((seconds) => discardQuestion(seconds, true)))) return;
      await cancelMeeting(status.sessionId);
      setNotesFlushFailed(false);
    });
  };
  const recover = (candidate: RecoverableRecording) => {
    setRecoveringKey(candidate.storageKey);
    setRecoveryError(null);
    setRecoveryOutcome(null);
    void recoverMeetingRecording(candidate.storageKey)
      .then(async (result) => {
        setRecoveryOutcome(result);
        await reloadAll();
      })
      .catch((cause: unknown) => setRecoveryError(String(cause)))
      .finally(() => setRecoveringKey(null));
  };

  /**
   * Delete recordings that have no note (KNEG-575). One question for however
   * many; they go one at a time, and the first that fails stops the rest and
   * says which, so "Delete all" never reports a success it did not have.
   */
  const deleteRecordings = (candidates: readonly RecoverableRecording[]) => {
    void (async () => {
      setDeletingKey(candidates.length === 1 ? candidates[0]!.storageKey : "*");
      setRecoveryError(null);
      setRecoveryOutcome(null);
      try {
        await deleteMeetingRecordings(candidates.map((candidate) => candidate.storageKey));
      } catch (cause: unknown) {
        setRecoveryError(String(cause));
      } finally {
        setDeletingKey(null);
        await reloadAll();
      }
    })();
  };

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
          Recording continues. When you stop, the app will try to transcribe
          the saved audio. If that fails, it will keep the available captions.
        </p>
      ) : null}
      {recording && notesFlushFailed && <p className="caveat">The meeting window couldn't confirm your latest edit. Stop and save will keep the current draft. Discard anyway deletes the recording.</p>}
      {outcome && outcome.outcome !== "saved" ? <OutcomeCaveat outcome={outcome} /> : null}
    </>
  );

  const pictureIndex = (position: number) => String(position + 1).padStart(2, "0");
  const recoverButton = (candidate: RecoverableRecording, title: string) => {
    const busy = recoveringKey === candidate.storageKey;
    return (
      <button
        type="button"
        className="pill"
        aria-label={`${busy ? "Recovering" : "Recover"} ${candidate.title ?? lowerFirst(title)}`}
        disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
        onClick={() => recover(candidate)}
      >
        {busy ? "Recovering…" : "Recover"}
      </button>
    );
  };
  // Picture tiles on the idle page; a line of pills while a meeting has the page,
  // as the canvas draws each.
  const recentSection = (compact: boolean) => (
    <section className="recent" aria-labelledby="recent-title">
      {compact ? (
        <h2 id="recent-title" className="section-label">recent</h2>
      ) : (
        <div className="history-head">
          <div className="history-title">
            <h2 id="recent-title" className="section-label">recent</h2>
            <span className="history-privacy">
              <Icon name="lock" size={16} />
              {data.deleteRecordings ? "Recordings are deleted after transcribing." : "Recordings are saved on this computer."}
            </span>
          </div>
          <div className="history-actions">
            <button type="button" className="pill" onClick={() => onGoTo("calendar")}>
              <Icon name="calendar" size={16} />
              Calendar
            </button>
          </div>
        </div>
      )}
      {/* Recent's own states, since it is read on its own: a failure to
          list notes says so here and offers to read again, and leaves the
          recording controls beside it alone. */}
      {recentRead.error !== null ? (
        <div className="recent-error" role="alert">
          <p className="error">{`Couldn't load recent meetings: ${recentRead.error}`}</p>
          <button type="button" className="pill" onClick={() => { void reloadRecent(); }}>
            Try again
          </button>
        </div>
      ) : null}
      {recent === null && recentRead.error === null ? <p className="history-note">Loading recent meetings…</p> : null}
      {data.recoveryWarning && <p className="caveat warn" role="alert">{data.recoveryWarning} <button type="button" className="pill" onClick={() => { void reload(); }}>Retry recovery check</button></p>}
      {!data.recoveryWarning && recent !== null && recent.length === 0 && recoverable.length === 0 ? <p className="history-note">No meetings saved yet.</p> : null}
      {/*
        Recordings with no note, first, as KNEG-562 ruled: one is the thing to
        act on, and after twenty saved meetings it was below everything else.
        One line for all of them, where each was a card ahead of every saved
        meeting (KNEG-575). The list waits behind Review, however few there
        are. Each can be recovered or deleted, and deleting asks first.
      */}
      {!compact && recoverable.length > 0 ? (
        <div className="unfinished">
          <div className="unfinished-head">
            <span className="unfinished-count">
              <span className="recent-interrupted-mark" aria-hidden="true" />
              {unfinishedSummary(recoverable.length)}
            </span>
            <span className="unfinished-note">Not notes yet. The recordings are kept on this computer.</span>
            <button type="button" className="pill" aria-expanded={reviewing} aria-controls="unfinished-list" onClick={() => setReviewing((open) => !open)}>
              {reviewing ? "Hide" : "Review"}
            </button>
          </div>
          {reviewing ? (
            <>
              <ul className="unfinished-list" id="unfinished-list">
                {recoverable.map((candidate) => {
                  // The name it was given before Start, from the plan Rust kept
                  // beside it (KNEG-365); otherwise when it started. The storage
                  // key is the title's tooltip.
                  const title = candidate.title ?? interruptedTitle(candidate.storageKey, now);
                  const deleting = deletingKey === candidate.storageKey || deletingKey === "*";
                  return (
                    <li className="unfinished-item" key={candidate.storageKey}>
                      <span className="unfinished-text">
                        <span className="recent-interrupted-title" title={candidate.storageKey}>{title}</span>
                        <span className="recent-interrupted-meta">{interruptedMeta(candidate)}</span>
                      </span>
                      <span className="unfinished-actions">
                        {recoverButton(candidate, title)}
                        <button
                          type="button"
                          className="pill"
                          aria-label={`${deleting ? "Deleting" : "Delete"} ${candidate.title ?? lowerFirst(title)}`}
                          disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
                          onClick={() => deleteRecordings([candidate])}
                        >
                          {deleting ? "Deleting…" : "Delete"}
                        </button>
                      </span>
                    </li>
                  );
                })}
              </ul>
              {recoverable.length > 1 ? (
                <button
                  type="button"
                  className="pill unfinished-all"
                  disabled={current !== "idle" || recoveringKey !== null || deletingKey !== null}
                  onClick={() => deleteRecordings(recoverable)}
                >
                  {`Delete all ${recoverable.length}`}
                </button>
              ) : null}
            </>
          ) : null}
        </div>
      ) : null}
      {(recent !== null && recent.length > 0) || (compact && recoverable.length > 0) ? (
        <div className={compact ? "recent-pills" : "recent-grid"}>
          {/* While a meeting has the page, the same recordings as a line of
              pills, the first few of them: nothing can be recovered or deleted
              until the meeting ends, so the rest are a count. */}
          {compact ? recoverable.slice(0, UNFINISHED_PILLS).map((candidate) => {
            const title = candidate.title ?? interruptedTitle(candidate.storageKey, now);
            return (
              <div className="recent-pill recent-pill-interrupted" key={candidate.storageKey}>
                <span className="recent-interrupted-label">interrupted</span>
                <span className="recent-title" title={candidate.storageKey}>{title}</span>
                {recoverButton(candidate, title)}
              </div>
            );
          }) : null}
          {compact && recoverable.length > UNFINISHED_PILLS ? (
            <div className="recent-pill recent-pill-interrupted recent-pill-more">
              <span className="recent-interrupted-label">{`and ${recoverable.length - UNFINISHED_PILLS} more unfinished`}</span>
            </div>
          ) : null}
          {(recent ?? []).map((note, position) => {
            const meta = recentMeta(note.createdAt, note.audioDurationSeconds, now).toLowerCase();
            return compact ? (
              <button type="button" key={note.id} className="recent-pill" title={note.title} onClick={() => onOpenNote(note.id)}>
                <span className="recent-index">{pictureIndex(position)}</span>
                <span className="recent-title">{note.title}</span>
                {meta === "" ? null : <span className="recent-pill-meta">{meta}</span>}
              </button>
            ) : (
              <button type="button" key={note.id} className="recent-tile" title={note.title} onClick={() => onOpenNote(note.id)}>
                <span className="recent-picture" data-picture={recentPicture(note.id)}>
                  <span className="recent-art" aria-hidden="true" />
                  <span className="recent-name">
                    <span className="recent-index">{pictureIndex(position)}</span>
                    <span className="recent-title">{note.title}</span>
                  </span>
                </span>
                {meta === "" ? null : <span className="recent-meta">{meta}</span>}
              </button>
            );
          })}
        </div>
      ) : null}
    </section>
  );

  // What recovering a recording did, and any failure, wherever the page is.
  const recoveryNotes = (
    <>
      {recoveringKey !== null ? (
        <p className="control-note" role="status">
          Recovering{" "}
          {recoverable.find((candidate) => candidate.storageKey === recoveringKey)?.title ??
            `the ${lowerFirst(interruptedTitle(recoveringKey, now))}`}
          …
        </p>
      ) : null}
      {recoveryOutcome && <OutcomeCaveat outcome={recoveryOutcome} />}
      {recoveryError && <p className="error" role="alert">{recoveryError}</p>}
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
                    const write = providerChoice(id, data.provider, engines ? engines.meetingModel : undefined);
                    if (write === null) return;
                    // The model first: a provider that fails to save then leaves
                    // the page on what it was, with only the model moved, which
                    // a meeting on another provider doesn't read.
                    choose(async () => {
                      if (write.model !== undefined) {
                        await setMeetingLocalModel(write.model);
                        await enginesRead.reload();
                      }
                      if (write.provider !== undefined) await setMeetingProvider(write.provider);
                    });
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
    destination,
  });
  if (recording) lastTitle.current = liveTitle;

  // The meeting's own page, from its first second to the note it became.
  if (current === "starting") {
    return <div className="split-main"><div className="task-page task-page-live">
      <div className="task-notice"><StatusNotice tone={statusView.tone} wide {...statusView.notice} /></div>
      <h1 className="page-title" tabIndex={-1}>Preparing your meeting…</h1>
      <p className="muted" role="status">Keep the meeting window visible while the microphone starts.</p>
    </div></div>;
  }
  if (recording || current === "finishing" || savedOutcome !== null) {
    const finishing = current === "finishing";
    const sub = recording
      ? [
          recordedSources(liveSources),
          destination,
          // This meeting's own choice, taken at its Start (KNEG-409): the
          // setting may have changed since, and applies to the next one.
          status.plan?.deleteRecording ? "Recording deleted after saving" : null,
        ].filter((part): part is string => part !== null)
      : [];
    // The microphone this meeting opened, as Rust reports it, and not the
    // setting: a choice made now applies to the next recording (KNEG-364).
    const openedMicrophone = liveMicrophone(liveSources);
    const shownRows = savedOutcome !== null ? savedRows : rows;
    const clock = savedOutcome !== null ? elapsedLabel(savedOutcome.durationSeconds) : liveClock;
    return (
      <div className="split-main">
        <div className="task-page task-page-live task-arrival">
          <div className="task-notice">
            <StatusNotice tone={statusView.tone} wide {...statusView.notice} />
          </div>
          <section data-surface="meetings.record" className="meeting-live" aria-labelledby="live-title">
            <header className="live-head" data-tone={statusView.tone}>
              <span className="section-label live-stage">{savedOutcome !== null ? "saved to notes" : meetingStateLabel(current).toLowerCase()}</span>
              <h1 id="live-title" className="page-title live-title title-ink">
                {finishing ? "Finishing your meeting" : savedOutcome !== null ? lastTitle.current : liveTitle}
              </h1>
              {sub.length === 0 && startedAt === null ? null : recording ? (
                <p className="live-sub">
                  {startedAt === null ? null : <>Started <span className="live-sub-time">{timeOfDay(startedAt)}</span>{sub.length > 0 ? " · " : ""}</>}
                  {sub.join(" · ")}
                </p>
              ) : null}
            </header>
            {recording ? <CalendarRecordingLine key={status.sessionId} status={status} /> : null}
            {error || pollError || stalled || transcriptEnded || notesFlushFailed || recoveringKey !== null || recoveryOutcome || recoveryError ? (
              <div className="live-caveats">
                {error && !notesFlushFailed ? <p className="error">{error}</p> : null}
                {pollError ? <p className="error">{`Couldn't check whether a meeting app is in a call: ${pollError}`}</p> : null}
                {caveats}
                {recoveryNotes}
              </div>
            ) : null}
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
                    <button type="button" className="glass-plain" onClick={() => { setOutcome(null); setSavedRows([]); }}>Record another</button>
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
              <LiveTranscript rows={shownRows} ended={transcriptEnded || stalled} finishing={finishing} saved={savedOutcome !== null}>
                {savedOutcome !== null ? (
                  savedLabel?.more ? <LearnMore><p>{savedLabel.more}</p></LearnMore> : null
                ) : (
                  /* Nothing here can be changed while the meeting runs -- Settings >
                     Meetings disables its fields too -- so the chips are statements
                     rather than controls. While it finishes they are live again:
                     see the head of this file. */
                  <div className="live-bar">
                    {finishing ? (
                      <div className="live-chips" role="group" aria-label="Settings in effect">{chips}</div>
                    ) : (
                      <div className="live-chips" role="group" aria-label="In effect for this meeting">
                        <Chip icon="microphone" label={openedMicrophone.label} title={openedMicrophone.title} srText={openedMicrophone.title} />
                        {liveSources?.systemAudio ? <Chip icon="others" label="Other participants" /> : null}
                        <Chip icon="computer" label={transcriberName} />
                        <Chip icon="language" label={language} />
                        {speakerLabels?.kind === "toggle" && speakerLabels.pressed ? <Chip icon="speakers" label="Speaker labels" /> : null}
                      </div>
                    )}
                    <ul className="control-privacy">
                      {privacy.map((line) => (
                        <li key={line}>
                          <Icon name="lock" size={16} />
                          {line}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
              </LiveTranscript>
            </div>
          </section>
          {upcomingSection}
          {recentSection(true)}
        </div>
      </div>
    );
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
                <FailureLine text="The microphone couldn't be tested." detail={check.error} />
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

/** The sentence over the live lines, while they are still arriving. */
const LIVE_NOTE =
  "Lines appear as they are heard, and the last one may still change. Local streaming models save the finalised transcript when you stop. Other models process the recording afterwards.";

/** The same, once nothing more will arrive. */
const ENDED_NOTE =
  "These are the last lines the provider sent before the live transcription stopped. Nothing further will appear here, and the transcript that gets saved comes from one pass over the whole recording when the meeting ends.";

/** The same, once the meeting is a note. */
const SAVED_NOTE = "What was heard while the meeting ran.";

/** The same, for a saved meeting whose lines this page never saw. */
const SAVED_EMPTY_NOTE = "Open the note to read what was saved.";

/** The same, after Stop and before the meeting is saved. */
const FINISHING_NOTE =
  "What was heard while the meeting ran. These lines stay until the meeting is saved to Notes.";

/**
 * How a meeting ended, with the note's id and the recording's path behind
 * Learn more (KNEG-354).
 */
function OutcomeCaveat({ outcome }: { outcome: MeetingOutcome }) {
  const { text, more } = meetingOutcomeLabel(outcome);
  return (
    <>
      <p className="caveat">{text}</p>
      {more ? (
        <LearnMore>
          <p>{more}</p>
        </LearnMore>
      ) : null}
    </>
  );
}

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
