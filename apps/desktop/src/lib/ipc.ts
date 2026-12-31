import { readFailure, writeCode, writeFailure } from "./writeError.js";
import { readTranscriptPages } from "./transcriptPages.js";
/**
 * Typed wrappers over the Tauri command boundary.
 *
 * Every call into Rust goes through this file. React components never call
 * `invoke` directly, so the set of commands the frontend can reach is greppable
 * in one place, and the payload types live next to the call rather than being
 * re-declared at each use site.
 *
 * **The payload types are not written here.** They come from
 * `../generated/ipc-types`, which `apps/desktop/src-tauri/src/ipc_types.rs`
 * renders from the Rust types themselves and `cargo test` checks. That used to
 * be hand-written, and three of the five defects found in the first hand-check
 * of the dashboard were the same defect twice over: a TypeScript type describing
 * a Rust struct and quietly disagreeing with it. An `electronPresent` field that
 * existed in no Rust struct rendered "not present" without checking anything.
 *
 * So: types are generated, wrappers are hand-written. The defect was never in
 * the wrappers. What this file adds on top of the generated declarations is the
 * command name, the argument names, and a handful of predicates that mirror a
 * Rust method and are asserted against it by a Rust test.
 */

import { convertFileSrc, invoke as tauriInvoke } from "@tauri-apps/api/core";
import type { Commands } from "../generated/commands.js";
import { actionFailure } from "./refusal.js";

type Args<K extends keyof Commands> = Commands[K]["args"];
type Params<K extends keyof Commands> = keyof Args<K> extends never ? [] : [args: Args<K>];

function invoke<K extends keyof Commands>(command: K, ...params: Params<K>): Promise<Commands[K]["result"]> {
  return tauriInvoke(command, params[0]);
}
export const getActivity = () => invoke("activity_snapshot");
export const getRecognition = (noteId: number) => invoke("meeting_recognition_status", { noteId });
export const startRecognition = (noteId: number, model: string, language: string, previous: string | null) =>
  invoke("meeting_recognition_start", { noteId, model, language, previous });
export const reviewRecognition = (noteId: number, operation: string, offset: number) =>
  invoke("meeting_recognition_review", { noteId, operation, offset });
export const cancelRecognition = (noteId: number, operation: string) =>
  invoke("meeting_recognition_cancel", { noteId, operation });
export const acceptRecognition = (noteId: number, operation: string, deleteAfter: boolean, confirmed: boolean) =>
  invoke("meeting_recognition_accept", { noteId, operation, confirmed, deleteAfter });
import type { ShareOptions } from "../generated/sharing-types.js";
export type { ShareOptions, SharePreview, ShareStatus } from "../generated/sharing-types.js";
export const folderSharePreview = (folderId: number) => invoke("folder_share_preview", { folderId });
export const folderShareExport = (folderId: number, noteIds: number[], options: ShareOptions) => invoke("folder_share_export", { folderId, noteIds, options });
export const folderSharePickImport = () => invoke("folder_share_pick_import");
export const folderShareStatus = () => invoke("folder_share_status");
export const folderShareImport = (operationId: string, folderName: string) => invoke("folder_share_import", { operationId, folderName });
export const folderShareCancel = (operationId: string) => invoke("folder_share_cancel", { operationId });
export const folderShareDismiss = (operationId: string) => invoke("folder_share_dismiss", { operationId });
export const folderShareShowExport = (operationId: string) => invoke("folder_share_show_export", { operationId });
import { emitTo, listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { QuitAnswer } from "./settingsDrafts.js";

import type {
  Accelerator,
  AccountStatus,
  AppleCalendarSupport,
  AudioLevel,
  AudioSource,
  Availability,
  BinaryLocation,
  Binding,
  CalendarProvider,
  CalendarProblem,
  CalendarOperation,
  PendingSignIn,
  LeftoverConnection,
  LeftoverOrigin,
  SecretChange,
  ClientSource,
  CalendarStatus,
  UpcomingMeetings,
  UpcomingEvent,
  ProviderFreshness,
  CalendarCandidates,
  CandidateEvent,
  ProviderSync,
  SyncSkip,
  CalendarSummary,
  CaptureExclusion,
  CleanupRoute,
  CleanupSettings,
  ClientAvailability,
  CliStatus,
  ConfigReview,
  Conflict,
  ConnectOutcome,
  CredentialKind,
  CredentialSlotStatus,
  CredentialStoreStatus,
  Delivered,
  Detected,
  Diagnostics,
  DiarizationModelStatus,
  DiarizationStatus,
  Dispatch,
  DiscoveryPermissions,
  DraftStatus,
  EnterpriseConfig,
  EnterpriseField,
  EnterpriseStatus,
  Evidence,
  ExportedTranscript,
  Folder,
  Format,
  GateReason,
  GgufIntegrity,
  HotkeyAction,
  HotkeyChange,
  HotkeyMode,
  HotkeyReport,
  ImportPickKind,
  ImportSelection,
  ImportReport,
  InputDevice,
  InstallProgress,
  SpeechInstall,
  SpeechInstallSnapshot,
  SpeechSetupOptions,
  KeytermSupport,
  LevelSession,
  LevelSource,
  Lists,
  LocalApiStatus,
  LocalLlmModelStatus,
  LocalLlmProgress,
  LocalLlmStatus,
  LocalRuntime,
  OverlayPreferences,
  ServerHealth,
  LocalStatus,
  McpStatus,
  MediaImportProgress,
  MediaImportResult,
  ImportSnapshot,
  MediaImportSource,
  MediaSidecar,
  MeetingOutcome,
  MeetingPlan,
  CalendarLinkChoice,
  CalendarSetChoice,
  CalendarLinkNotice,
  LinkedEvent,
  RecoverableRecording,
  MeetingProviderSummary,
  MeetingState,
  MeetingStatus,
  LiveLanguage,
  FinalisationUpdate,
  FinalisationProgress,
  MicrophoneCheck,
  MicrophoneSupport,
  ModelCacheStatus,
  ModelStatus,
  NewNoteRequest,
  NonActivating,
  Note,
  NoteListItem,
  NoteRecording,
  NoteRecordingState,
  NoteUpdateRequest,
  Offer,
  CutShort,
  Outcome,
  OverlayStatus,
  ParticipantRequest,
  Person,
  ProbeKind,
  ProbeOutcome,
  ProbeReport,
  ProbeResult,
  ProviderStatus,
  ProviderSummary,
  ProcessingStatus,
  ProcessingStep,
  ReasoningDispatch,
  ReasoningModelSummary,
  ReasoningProviderSummary,
  ReasoningStatus,
  RecheckOutcome,
  Registration,
  RefreshOutcome,
  RelocatedCredential,
  RouteReport,
  SearchHit,
  SessionState,
  ShortcutHookStatus,
  SherpaModelStatus,
  SherpaStatus,
  SidecarFreshness,
  SidecarStatus,
  SkipReason,
  Sources,
  SyncOutcome,
  SyncRecord,
  SystemAudioSupport,
  TableReport,
  TokenStatus,
  UsedFor,
  TranscriptEvent,
  Transcription,
  TranscriptRow,
  TranscriptPage,
  WorkspaceNote,
  TrashedNote,
  TrashSummary,
  UnhandledAction,
  UpdateCheckResult,
  UpdatePreferences,
  VerifiedBy,
  Word,
} from "../generated/ipc-types.js";

/*
 * Re-exported so components import from one place, and aliased where the Rust
 * name is ambiguous outside its own module. Each alias is a rename and nothing
 * more — the shape is still whatever Rust declares.
 */
export type {
  Accelerator,
  AccountStatus,
  AppleCalendarSupport,
  AudioLevel,
  AudioSource,
  BinaryLocation,
  Binding,
  CalendarProvider,
  CalendarProblem,
  CalendarOperation,
  PendingSignIn,
  LeftoverConnection,
  LeftoverOrigin,
  SecretChange,
  ClientSource,
  CalendarStatus,
  UpcomingMeetings,
  UpcomingEvent,
  ProviderFreshness,
  CalendarCandidates,
  CandidateEvent,
  ProviderSync,
  SyncSkip,
  CalendarSummary,
  CaptureExclusion,
  CleanupRoute,
  CleanupSettings,
  ClientAvailability,
  CliStatus,
  ConfigReview,
  Conflict,
  ConnectOutcome,
  CredentialKind,
  CredentialSlotStatus,
  CredentialStoreStatus,
  Delivered,
  Detected,
  Diagnostics,
  DiarizationModelStatus,
  DiarizationStatus,
  Dispatch,
  DiscoveryPermissions,
  DraftStatus,
  EnterpriseConfig,
  EnterpriseField,
  EnterpriseStatus,
  Evidence,
  ExportedTranscript,
  Folder,
  GateReason,
  GgufIntegrity,
  HotkeyAction,
  HotkeyChange,
  HotkeyMode,
  HotkeyReport,
  ImportPickKind,
  ImportSelection,
  ImportReport,
  InputDevice,
  InstallProgress,
  SpeechInstall,
  SpeechInstallSnapshot,
  SpeechSetupOptions,
  KeytermSupport,
  LevelSession,
  LevelSource,
  Lists,
  LocalApiStatus,
  LocalLlmModelStatus,
  LocalLlmProgress,
  LocalLlmStatus,
  LocalRuntime,
  LocalStatus,
  McpStatus,
  MediaImportProgress,
  MediaImportResult,
  ImportSnapshot,
  MediaImportSource,
  MediaSidecar,
  MeetingOutcome,
  MeetingPlan,
  CalendarLinkChoice,
  CalendarSetChoice,
  CalendarLinkNotice,
  LinkedEvent,
  RecoverableRecording,
  MeetingProviderSummary,
  MeetingState,
  MeetingStatus,
  FinalisationUpdate,
  FinalisationProgress,
  MicrophoneCheck,
  MicrophoneSupport,
  ModelCacheStatus,
  ModelStatus,
  NonActivating,
  Note,
  NoteListItem,
  NoteRecording,
  NoteRecordingState,
  Offer,
  OverlayStatus,
  ParticipantRequest,
  Person,
  ProbeKind,
  ProbeOutcome,
  ProbeReport,
  ProbeResult,
  ProviderStatus,
  ProviderSummary,
  ProcessingStatus,
  ProcessingStep,
  ReasoningDispatch,
  ReasoningModelSummary,
  ReasoningProviderSummary,
  ReasoningStatus,
  RecheckOutcome,
  Registration,
  RefreshOutcome,
  RelocatedCredential,
  RouteReport,
  SearchHit,
  SessionState,
  ShortcutHookStatus,
  SherpaModelStatus,
  SherpaStatus,
  SidecarFreshness,
  SidecarStatus,
  Sources,
  SyncOutcome,
  SyncRecord,
  SystemAudioSupport,
  TableReport,
  TokenStatus,
  UsedFor,
  TranscriptEvent,
  Transcription,
  TranscriptRow,
  TranscriptPage,
  WorkspaceNote,
  TrashedNote,
  TrashSummary,
  UnhandledAction,
  UpdateCheckResult,
  UpdatePreferences,
  VerifiedBy,
  Word,
};

/** `local_model::Availability` — whether a server binary exists for this platform. */
export type LocalAvailability = Availability;
/** `kw_app_core::dictation::Outcome` — how a dictation ended. */
export type DictationOutcome = Outcome;
/** `kw_notes_core::transcript::Format`. */
export type ExportFormat = Format;
/** `commands::NewNoteRequest`. */
export type NewNote = NewNoteRequest;
/** `commands::NoteUpdateRequest`. */
export type NoteUpdate = NoteUpdateRequest;
/** `provider_probe::SkipReason` — why a probe did not run. */
export type { SkipReason };

/* ------------------------------------------------------------- capabilities */

/** Only `active` means the overlay is genuinely hidden from screen capture. */
export function isCaptureExclusionConfirmed(c: CaptureExclusion): boolean {
  return c.state === "active";
}

export async function getDiagnostics(): Promise<Diagnostics> {
  return invoke("diagnostics");
}

/* ----------------------------------------------------------------- hotkeys */

export function startHotkeyCapture(): Promise<number> {
  return invoke("hotkey_capture_start");
}
export function endHotkeyCapture(token: number): Promise<void> {
  return invoke("hotkey_capture_end", { token });
}

export async function setHotkeyPortal(enabled: boolean): Promise<void> {
  return invoke("hotkey_set_portal", { enabled });
}

export async function getHotkeys(): Promise<HotkeyReport> {
  return invoke("hotkeys");
}

export async function setHotkey(
  action: HotkeyAction,
  accelerators: string,
): Promise<HotkeyChange> {
  return invoke("hotkey_set", { action, accelerators });
}

/**
 * Choose whether an action toggles on each press or runs while the key is held.
 *
 * Its own command rather than a second argument to `setHotkey`, because the two
 * are separate settings keys and separate controls: rebinding a key is not
 * choosing push-to-talk. Returns the same `HotkeyChange` so the row can say what
 * became of the binding either way.
 */
export async function setHotkeyMode(
  action: HotkeyAction,
  mode: HotkeyMode,
): Promise<HotkeyChange> {
  return invoke("hotkey_set_mode", { action, mode });
}

/** Fired when a registered hotkey is pressed. Mirrors `shortcuts::HotkeyFired`. */
export type HotkeyFired = {
  action: HotkeyAction;
  accelerator: string;
};

export async function onHotkey(
  handler: (fired: HotkeyFired) => void,
): Promise<UnlistenFn> {
  return listen<HotkeyFired>("hotkey", (event) => handler(event.payload));
}

/* ----------------------------------------------------------------- meetings */

/**
 * Every meeting provider, with whether it can be used.
 *
 * The list comes from Rust, and so does the reason a provider cannot be chosen.
 * A screen that decided that for itself would be a second source of truth about
 * which clients exist — which is exactly the defect that had all six providers
 * reporting as permitted with no client behind any of them.
 */
export async function getMeetingProviders(): Promise<MeetingProviderSummary[]> {
  return invoke("meeting_providers");
}

export function changeMeetingLanguage(sessionId: string, revision: number, language: string): Promise<LiveLanguage> {
  return invoke("meeting_change_language", { sessionId, revision, language });
}

export async function getMeetingStatus(): Promise<MeetingStatus> {
  return invoke("meeting_status");
}
export async function getRecoverableRecordings(): Promise<RecoverableRecording[]> {
  return invoke("meeting_recoverable_recordings");
}
export async function recoverMeetingRecording(storageKey: string): Promise<MeetingOutcome> {
  return invoke("meeting_recover_recording", { storageKey });
}

/**
 * Ask for native confirmation to delete the selected recoverable recordings
 * with their typed notes and plans (KNEG-575).
 * Refused while a meeting is being recorded, saved or recovered, and for a
 * recording a note owns.
 */
export async function deleteMeetingRecordings(storageKeys: readonly string[]): Promise<void> {
  return invoke("meeting_delete_recording", { storageKeys: [...storageKeys] });
}
export async function saveMeetingNotificationPlacement(): Promise<void> { return invoke("meeting_notification_placement_save"); }
export async function resetMeetingNotificationPlacement(): Promise<void> { return invoke("meeting_notification_placement_reset"); }

export type MeetingStartOptions = {
  title?: string | null;
  folderId?: number | null;
  calendar?: CalendarLinkChoice;
};

/**
 * Start recording with the person's title, folder and local calendar choice.
 * Rust captures the trusted plan at Start and keeps it for every save path.
 * A blank title can take the linked event's name; an absent calendar choice
 * means Auto. Whether its recording is deleted once saved is not sent:
 * Rust reads Settings ›
 * Meetings' choice at Start (KNEG-409).
 *
 * Returns which captures actually started: a meeting works microphone-only, and
 * the user should be told which one they got rather than left to assume.
 */
export async function startMeeting(
  provider: string,
  systemAudio: boolean,
  options: MeetingStartOptions = {},
): Promise<Sources> {
  return invoke("meeting_start", {
    provider, systemAudio, title: options.title ?? null, folderId: options.folderId ?? null,
    ...(options.calendar === undefined ? {} : { calendar: options.calendar }),
  });
}

export async function setMeetingCalendar(sessionId: string, choice: CalendarSetChoice): Promise<void> {
  return invoke("meeting_set_calendar", { sessionId, choice });
}

export async function onMeetingPlanChanged(handler: () => void): Promise<UnlistenFn> {
  return listen("meeting-plan-changed", () => handler());
}

type IndicatorRequest = { sessionId: string; documentId: string; requestId: string };
let registration: Promise<string> | undefined;
export function registerMeetingPanel(): Promise<string> {
  registration ??= invoke("meeting_panel_register").catch((error: unknown) => {
    registration = undefined;
    throw error;
  });
  return registration;
}

export async function minimizeMeetingPanel(sessionId: string): Promise<void> {
  const documentId = await registerMeetingPanel();
  return invoke("meeting_panel_minimize", { sessionId, documentId });
}

export function onMeetingIndicator(handler: (challenge: IndicatorRequest) => void): UnlistenFn {
  return onWindowMessage("meeting-indicator-request", handler);
}

export async function acknowledgeMeetingIndicator(challenge: IndicatorRequest): Promise<void> {
  return invoke("meeting_indicator_ack", challenge);
}

export function onMeetingNotesHandoff(handler: (challenge: IndicatorRequest) => void): UnlistenFn {
  return onWindowMessage("meeting-notes-handoff", handler);
}

export async function handoffMeetingEdit(challenge: IndicatorRequest, edit: MeetingEdit | null): Promise<void> {
  if (challenge.documentId !== await registerMeetingPanel()) throw new Error("Meeting window changed");
  if (edit?.sessionId === challenge.sessionId) await updateMeetingNotes(edit, true);
  return invoke("meeting_notes_flush_ack", challenge);
}

export function onMeetingEditUnconfirmed(handler: () => void): UnlistenFn {
  return onWindowMessage("meeting-edit-unconfirmed", handler);
}

/** `slept`: the computer slept, so the recording sign could not be confirmed (KNEG-725). */
export function onMeetingIndicatorLost(handler: (slept: boolean) => void): UnlistenFn {
  return onWindowMessage("meeting-indicator-lost", handler);
}

export type MeetingEdit = { sessionId: string; revision: number; markdown: string };
export async function stopMeeting(sessionId: string | null, edit?: MeetingEdit): Promise<MeetingOutcome> {
  const lastEdit: [number, string] | null = edit?.sessionId === sessionId ? [edit.revision, edit.markdown] : null;
  const documentId = registration ? await registration : null;
  return invoke("meeting_stop", { sessionId, documentId, lastEdit });
}
export async function updateMeetingNotes(edit: MeetingEdit, stageOnly = false): Promise<void> {
  const request = { ...edit, documentId: await registerMeetingPanel() };
  if (stageOnly) return invoke("meeting_notes_stage", request);
  return invoke("meeting_notes_update", request);
}
export async function pendingMeetingDraft(dismiss: string | null = null): Promise<[string, string] | null> {
  return invoke("meeting_pending_draft", { dismiss });
}
export async function getMeetingNotes(sessionId: string): Promise<string> { return invoke("meeting_notes_get", { sessionId, documentId: await registerMeetingPanel() }); }

type MeetingNotesFlush = { requestId: string; error: string | null };
let nextMeetingNotesFlush = 0;

/** Settings can stop or discard a meeting while the other window has an unsaved edit. */
export async function flushMeetingPanelNotes(): Promise<void> {
  if (!("__TAURI_INTERNALS__" in window)) return;
  const requestId = `${Date.now()}-${++nextMeetingNotesFlush}`;
  let receive!: (reply: MeetingNotesFlush) => void;
  const reply = new Promise<MeetingNotesFlush>(resolve => { receive = resolve; });
  const unlisten = await listen<MeetingNotesFlush>("meeting-notes-flushed", event => {
    if (event.payload.requestId === requestId) receive(event.payload);
  });
  // Said beside Meetings' caveat, which names the two ways on from here: so the same noun, and no
  // "Try again" to contradict them.
  const timeout = window.setTimeout(() => receive({ requestId, error: "The meeting window didn't answer when asked to save your notes." }), 5000);
  try {
    await emitTo("meeting", "meeting-notes-flush", { requestId });
    const result = await reply;
    if (result.error) throw new Error(result.error);
  } finally {
    window.clearTimeout(timeout);
    unlisten();
  }
}

export async function onMeetingNotesFlush(handler: (requestId: string) => void): Promise<UnlistenFn> {
  return listen<{ requestId: string }>("meeting-notes-flush", event => handler(event.payload.requestId));
}

export async function confirmMeetingNotesFlush(requestId: string, error: string | null): Promise<void> {
  return emitTo("main", "meeting-notes-flushed", { requestId, error } satisfies MeetingNotesFlush);
}

/** Quit from the tray asks the main window about its unsaved work first (KNEG-597, `quit.rs`). */
export async function onQuitAsksAboutUnsavedWork(handler: (requestId: string) => void): Promise<UnlistenFn> {
  return listen<{ requestId: string }>("unsaved-work-quit", event => handler(event.payload.requestId));
}

export async function answerQuitAboutUnsavedWork(requestId: string, answer: QuitAnswer): Promise<void> {
  return emitTo("main", "unsaved-work-quit-answer", { requestId, answer });
}

/**
 * Take notes, from the main window (KNEG-369): bring the meeting window forward
 * on its notes. Refused unless a meeting is being recorded.
 */
export async function focusMeetingNotes(): Promise<void> {
  return invoke("meeting_notes_focus");
}

/** The meeting window was asked to show its notes. */
export function onMeetingNotesFocus(handler: () => void): UnlistenFn {
  return onWindowMessage<null>("meeting-notes-focus", () => handler());
}

export async function cancelMeeting(sessionId: string | null): Promise<void> {
  if (!sessionId) throw new Error("Wait for the current meeting to load before discarding it.");
  return invoke("meeting_cancel", { sessionId });
}

export async function onMeetingState(
  handler: (state: MeetingState) => void,
): Promise<UnlistenFn> {
  return onWindowMessage("meeting-state", handler);
}

/** Live transcript, a window at a time. Every one is a partial. */
export async function onMeetingTranscript(
  handler: (event: TranscriptEvent) => void,
): Promise<UnlistenFn> {
  return onWindowMessage("meeting-transcript", handler);
}

// Native code schedules these DOM events only inside an authorized webview.
function onWindowMessage<T>(name: string, handler: (message: T) => void): UnlistenFn {
  const receive = (event: Event) => handler((event as CustomEvent<T>).detail);
  window.addEventListener(name, receive);
  return () => window.removeEventListener(name, receive);
}

export async function onMeetingOutcome(
  handler: (outcome: MeetingOutcome) => void,
): Promise<UnlistenFn> {
  return onWindowMessage("meeting-outcome", handler);
}

/** `meeting_detect::Lists` — the user's own process names. */
export type DetectLists = Lists;

/**
 * Turn away an offer to record.
 *
 * The provider stays suppressed until its process goes away, so a dismissed
 * offer does not come back five seconds later.
 */
export async function dismissMeetingOffer(): Promise<void> {
  return invoke("meeting_dismiss");
}

export async function setMeetingPrompt(enabled: boolean): Promise<void> {
  return invoke("meeting_set_prompt", { enabled });
}

/**
 * Whether each meeting's recording is deleted once its transcript is saved
 * (KNEG-409). Off until it is turned on. A meeting reads it when it starts,
 * so a running meeting's own choice is `MeetingStatus.plan.deleteRecording`.
 */
export async function getMeetingDeleteRecordings(): Promise<boolean> {
  return invoke("meeting_delete_recordings");
}

export async function setMeetingDeleteRecordings(enabled: boolean): Promise<void> {
  return invoke("meeting_set_delete_recordings", { enabled });
}

/** The two diarization models, and whether speaker labels can run. */
export async function getDiarizationStatus(): Promise<DiarizationStatus> {
  return invoke("diarization_status");
}

/**
 * Install one of the two models, and the sherpa runtime with the first of
 * them.
 *
 * Resolves when the install finishes. Progress arrives on the
 * `diarization://install` event, which this wrapper does not subscribe to —
 * the screen decides whether it wants the detail.
 */
export async function installDiarizationModel(modelId: string): Promise<void> {
  return invoke("diarization_install_model", { modelId });
}

/**
 * Turn speaker labels on or off.
 *
 * Rejects when turning on something that cannot run, with a message naming
 * which half is missing. Accepting it and skipping silently at save time is
 * how somebody comes to believe the feature is on for three meetings.
 */
export async function setDiarizationEnabled(enabled: boolean): Promise<void> {
  return invoke("diarization_set_enabled", { enabled });
}

export async function getMeetingDetectLists(): Promise<DetectLists> {
  return invoke("meeting_detect_lists");
}

export async function setMeetingDetectLists(lists: DetectLists): Promise<void> {
  return invoke("meeting_set_detect_lists", { lists });
}

/**
 * The language to give the provider, or the empty string for automatic
 * detection where the provider supports it.
 */
export async function getMeetingLanguage(): Promise<string> {
  return invoke("meeting_language");
}

export async function setMeetingLanguage(language: string): Promise<void> {
  return invoke("meeting_set_language", { language });
}

/**
 * The provider chosen on Settings > Meetings, or `null` before anybody has
 * chosen one. The dashboard uses it to seed its provider selection. Accepting
 * a detection offer reads the same choice inside the native recording command.
 */
export async function getMeetingProvider(): Promise<string | null> {
  return invoke("meeting_provider");
}

/** Rejects an id this build has no client for; the setting never holds one. */
export async function setMeetingProvider(provider: string): Promise<void> {
  return invoke("meeting_set_provider", { provider });
}

/**
 * The Whisper model chosen for meetings on the `local` provider, or `null` for
 * Automatic. Read by Rust at Start; the screens read it to show and to check it.
 */
export async function getMeetingLocalModel(): Promise<string | null> {
  return invoke("meeting_local_model");
}

/** `null` is Automatic. Rejects a model this build doesn't know. */
export async function setMeetingLocalModel(model: string | null): Promise<void> {
  return invoke("meeting_set_local_model", { model });
}

/** Terms to bias recognition towards. How many survive depends on the provider. */
export async function getMeetingKeyterms(): Promise<string[]> {
  return invoke("meeting_keyterms");
}

export async function setMeetingKeyterms(keyterms: string[]): Promise<void> {
  return invoke("meeting_set_keyterms", { keyterms });
}

/**
 * Preview what `provider` will actually do with `language` and `keyterms`,
 * without saving anything or starting a meeting.
 *
 * `kw_meeting_core::validate` does the arithmetic; this only carries its
 * answer across the wire, so the screen never has to know a provider's cap or
 * whether it detects a language on its own.
 */
export async function reviewMeetingConfig(
  provider: string,
  language: string,
  keyterms: string[],
): Promise<ConfigReview> {
  return invoke("meeting_review_config", {
    provider,
    language,
    keyterms,
  });
}

/**
 * A meeting appears to be in progress, or `null` to clear the offer.
 *
 * Only fires for a meeting actually in a call. A client merely being open never
 * produces one — see `meeting.rs` on why, which is a measurement rather than a
 * preference.
 */
export async function onMeetingOffer(
  handler: (offer: Offer | null) => void,
): Promise<UnlistenFn> {
  return onWindowMessage("meeting-offer", handler);
}

/* ---------------------------------------------------------------- providers */

export async function getProviders(): Promise<ProviderSummary[]> {
  return invoke("providers");
}

/**
 * Every credential slot, in registry order, with whether each is filled.
 *
 * One call rather than one `isProviderCredentialPresent` per slot: there are
 * twenty and the screen re-reads after every save. The list comes from
 * `config/provider-registry.json` through Rust, so no screen writes a slot name.
 */
export async function getCredentialSlots(): Promise<CredentialSlotStatus[]> {
  return invoke("credential_slots");
}

/**
 * Store a provider credential in the OS credential store.
 *
 * Write-only by design: there is no command that reads a secret back out, so a
 * screen cannot display one and a compromised renderer cannot exfiltrate one.
 * See `docs/SECURITY.md`.
 */
export type CortiSpeechScope = { region: string; tenant: string; clientId: string };

export async function setProviderCredential(
  slot: string,
  value: string,
  cortiRegion?: string,
  speech?: CortiSpeechScope,
): Promise<void> {
  if (slot === "corti-models" && value !== "") {
    if (cortiRegion !== "eu" && cortiRegion !== "us") throw new Error("Select the region where this Models key was issued.");
    value = JSON.stringify({ region: cortiRegion, key: value });
  }
  if (slot === "corti" && value !== "") {
    if (!speech || !["eu", "us", "fr"].includes(speech.region) || !speech.tenant.trim() || !speech.clientId.trim()) {
      throw new Error("Enter the Speech region, tenant and OAuth client ID.");
    }
    value = JSON.stringify({ region: speech.region, tenant: speech.tenant.trim(), clientId: speech.clientId.trim(), secret: value });
  }
  return invoke("provider_credential_set", { slot, value });
}

/** Whether a secret is stored for this slot. Not whether it works. */
export async function isProviderCredentialPresent(
  slot: string,
): Promise<boolean> {
  return invoke("provider_credential_present", { slot });
}

/**
 * Run real connection tests. This is the only thing that may establish that a
 * provider is connected — a stored credential does not.
 */
export async function probeProviders(): Promise<ProbeReport> {
  return invoke("probe_providers");
}

/**
 * Whether `provider` may be shown as connected: at least one probe ran for it
 * and none failed. Mirrors `ProbeReport::is_connected` in Rust; kept in step by
 * a test on the Rust side and deliberately duplicated here rather than
 * recomputed ad hoc in a component.
 */
export function isProviderConnected(
  report: ProbeReport,
  provider: string,
): boolean {
  const mine = report.results.filter((r) => r.provider === provider);
  const ran = mine.some((r) => r.kind !== "authentication" && r.outcome.outcome !== "skipped");
  return ran && !mine.some((r) => r.outcome.outcome === "fail");
}

/* ---------------------------------------------------------------- reasoning */

/**
 * What tidies a dictation, and where that request would go.
 *
 * `route` is the resolved destination rather than the stored setting: a provider
 * with no credential resolves differently from what the setting says.
 */
export async function getReasoningStatus(): Promise<ReasoningStatus> {
  return invoke("reasoning_status");
}

/**
 * Store a cleanup configuration and apply it to the running session.
 *
 * Rust refuses a configuration that cannot resolve rather than storing it, so a
 * rejection here means nothing was saved. Returns where cleanup now goes.
 */
export async function setCleanup(
  settings: CleanupSettings,
): Promise<CleanupRoute> {
  return invoke("reasoning_set_cleanup", { settings });
}

/**
 * Store one enterprise connector's configuration.
 *
 * The whole document goes into a single OS-credential-store slot, because some
 * of its fields are secrets and splitting it would put half in SQLite. Rust
 * validates before storing, so a rejection means nothing was saved.
 *
 * Write-only, like every other credential path: nothing reads a configuration
 * back, which is why `EnterpriseStatus` reports field names and not values.
 */
export async function setEnterpriseConfig(
  config: EnterpriseConfig,
): Promise<void> {
  return invoke("enterprise_config_set", { config });
}

export async function clearEnterpriseConfig(provider: string): Promise<void> {
  return invoke("enterprise_config_clear", { provider });
}

/* -------------------------------------------------------------- setup guide */

/**
 * Whether the setup guide on Dictation is still to be shown (KNEG-329): not
 * yet dismissed, on a profile that has never dictated.
 */
export async function isSetupGuidePending(): Promise<boolean> {
  return invoke("setup_guide_pending");
}

/** The setup guide was finished or skipped. It is not shown again. */
export async function dismissSetupGuide(): Promise<void> {
  return invoke("setup_guide_dismiss");
}

/* --------------------------------------------------------- start at sign-in */

/** Whether KnegisWhisper starts when you sign in: the system's own entry, read each time (KNEG-630). */
export async function getStartAtSignIn(): Promise<boolean> {
  return invoke("autostart_get");
}

/** Start, or stop starting, at sign-in. Resolves to the state read back. Refused in a development build. */
export async function setStartAtSignIn(enabled: boolean): Promise<boolean> {
  return invoke("autostart_set", { enabled });
}

/* ------------------------------------------------------------------ history */

export async function getHistory(
  limit?: number,
  after?: number,
): Promise<Transcription[]> {
  // `after` is a cursor, not an offset: entries are ordered by id descending,
  // so paging by id stays stable while new dictations arrive.
  return invoke("history", {
    limit: limit ?? null,
    after: after ?? null,
  });
}

export async function deleteHistoryEntry(id: number): Promise<boolean> {
  return invoke("history_delete", { id });
}

export async function clearHistory(): Promise<number> {
  return invoke("history_clear");
}

/**
 * Whether each dictation is written down at all.
 *
 * On by default, and read by the sink before every row, so switching it off
 * applies to the next thing said rather than after a relaunch.
 *
 * Off is not empty. It stops new rows and deletes none of the old ones --
 * `clearHistory` above is the only thing that removes what is already stored.
 */
export async function getHistoryEnabled(): Promise<boolean> {
  return invoke("history_enabled");
}

export async function setHistoryEnabled(enabled: boolean): Promise<void> {
  return invoke("history_set_enabled", { enabled });
}

/**
 * Whether the pre-cleanup transcript is kept beside the cleaned one.
 *
 * Off by default. Switched on, a history row that carries a `rawText` is proof
 * cleanup changed something on that dictation -- which is otherwise only
 * answerable by dictating the same sentence twice.
 *
 * Subordinate to `getHistoryEnabled`: with history off there are no rows for a
 * second version to be kept on.
 */
export async function getKeepRawText(): Promise<boolean> {
  return invoke("history_keep_raw_text");
}

export async function setKeepRawText(enabled: boolean): Promise<void> {
  return invoke("history_set_keep_raw_text", { enabled });
}

/* --------------------------------------------------------------------- notes */

/**
 * Notes, most recently updated first.
 *
 * There is no cursor and that is deliberate — notes are ordered by `updatedAt`,
 * so an id cursor would skip or repeat rows as notes are edited. The local API
 * refuses one for the same reason.
 */
export async function getNotes(options?: {
  noteType?: string;
  folderId?: number;
  /**
   * An email: the notes that person is on, for the People list (KNEG-362). A
   * filter of its own -- Rust refuses it beside `noteType` or `folderId`.
   */
  person?: string;
  limit?: number;
}): Promise<Note[]> {
  return invoke("notes_list", {
    noteType: options?.noteType ?? null,
    folderId: options?.folderId ?? null,
    person: options?.person ?? null,
    limit: options?.limit ?? null,
  });
}

/** Lightweight desktop lists; full `getNotes` remains available to existing callers. */
export async function getNoteSummaries(options?: { noteType?: string; folderId?: number; person?: string; limit?: number; unfiled?: boolean }): Promise<NoteListItem[]> {
  return invoke("notes_list_summaries", {
    noteType: options?.noteType ?? null, folderId: options?.folderId ?? null,
    person: options?.person ?? null, limit: options?.limit ?? null,
    unfiled: options?.unfiled ?? null,
  });
}
/** How many notes there are outside Trash: in all, in no folder and per folder (KNEG-601). */
export const getNoteCounts = () => invoke("notes_counts");
export const getNoteSummaryMetadata = (id: number) => invoke("notes_get_summary", { id });

/**
 * Everyone named by email on a note, the most notes first (KNEG-362). People
 * with a name and no email are not listed: the email is who they are.
 */
export async function getPeoplePage(limit = 51, offset = 0): Promise<Person[]> {
  return invoke("people_page", { limit, offset });
}

export async function getPeople(): Promise<Person[]> {
  return invoke("people_list");
}

/**
 * Replace a note's people, returning whether the note existed. Rust checks
 * and tidies the list, and what it refuses -- an email that isn't one --
 * comes back in plain words, to be shown as it is.
 */
export async function setNoteParticipants(id: number, participants: ParticipantRequest[]): Promise<boolean> {
  return invoke("notes_set_participants", { id, participants });
}

/** Full-text search. The query is prose; Rust escapes it into FTS5 syntax. */
export async function searchNotes(
  query: string,
  limit?: number,
): Promise<SearchHit[]> {
  return invoke("notes_search", {
    query,
    limit: limit ?? null,
  });
}

export async function getNote(id: number): Promise<WorkspaceNote | null> {
  return invoke("notes_get", { id });
}

export async function createNote(request: NewNote): Promise<number> {
  return invoke("notes_create", { request });
}

/** Returns whether the note existed. */
export const changedElsewhere = (cause: unknown) => writeCode(cause) === "conflict";

export async function updateNote(
  id: number,
  request: NoteUpdate,
): Promise<boolean> {
  return invoke("notes_update", { id, request }).catch(writeFailure);
}

/**
 * Move a note into a folder, or out of every folder with `null`. Returns
 * whether the note existed. `updateNote` cannot unfile: its `folderId` is
 * absent or set.
 */
export async function setNoteFolder(id: number, folderId: number | null): Promise<boolean> {
  return invoke("notes_set_folder", { id, folderId });
}

/* --------------------------------------------------------------------- trash */

/**
 * Move a note to Trash (KNEG-401): what Delete does, with nothing deleted.
 * Returns whether it moved -- `false` for a note that isn't there or is
 * already in Trash. `restoreNote` undoes it.
 */
export async function trashNote(id: number): Promise<boolean> {
  return invoke("notes_trash", { id });
}

/** Bring a note back from Trash. Returns whether it came back. */
export async function restoreNote(id: number): Promise<boolean> {
  return invoke("notes_restore", { id });
}

/**
 * Delete a note in Trash forever, with its recording. Returns whether it went:
 * Rust refuses a note that isn't in Trash, so a live note can never be deleted
 * for good from here.
 */
export async function deleteNoteForever(id: number): Promise<boolean> {
  return invoke("notes_delete_forever", { id });
}

/** Everything in Trash, most recently trashed first, with what their recordings take. */
export async function getTrash(): Promise<TrashSummary> {
  return invoke("notes_trash_list");
}

/**
 * Delete forever, with their recordings, the notes `ids` that are still in Trash: the ones Empty
 * trash asked about, so a note moved to Trash while the question was open -- through the local API,
 * say -- stays. Returns how many went.
 */
export async function emptyTrash(ids: number[]): Promise<number> {
  return invoke("notes_empty_trash", { ids });
}

export async function getFolders(): Promise<Folder[]> {
  return invoke("folders_list");
}

export async function createFolder(name: string): Promise<number> {
  return invoke("folder_create", { name });
}

/** Delete a folder. Its notes survive, with no folder. */
export async function deleteFolder(id: number): Promise<boolean> {
  return invoke("folder_delete", { id });
}

/* --------------------------------------------------------------- recordings */

/**
 * The recording a note was made from, or `null` for a typed note and for any
 * older note that has not yet had its original recording attached.
 *
 * Nothing here is a path. `storageKey` is the file's bare name inside the
 * application's recordings directory, and playback goes through
 * `recordingSrc`, so the renderer never names a file to Rust in either
 * direction.
 */
export async function getNoteRecordingState(id: number): Promise<NoteRecordingState | null> {
  return invoke("note_recording_state", { id }).catch(readFailure);
}
export async function retryNoteRecordingDeletion(id: number): Promise<NoteRecordingState> {
  return invoke("note_recording_retry_deletion", { id }).catch(writeFailure);
}

export async function getNoteRecording(
  id: number,
): Promise<NoteRecording | null> {
  return invoke("note_recording_get", { id });
}

/** Rust picks and copies the original WAV; cancellation returns null. */
export async function attachNoteRecording(id: number): Promise<NoteRecording | null> {
  return invoke("note_recording_attach_from_dialog", { id }).catch(writeFailure);
}

/**
 * The stored transcript as playable rows: seconds from the start of the
 * recording, speaker resolved the way export resolves it. Empty for a note
 * with no transcript. Rust does the normalising so this screen and the export
 * files cannot disagree about a timestamp or a name.
 */
export async function getNoteTranscriptRows(
  id: number,
  active?: () => boolean,
): Promise<TranscriptRow[]> {
  return readTranscriptPages(continuation => invoke("note_transcript_rows", { id, continuation }), active);
}

/** Name one diarised speaker of a note. An empty name removes the name; the rows go back to "Speaker N". */
export async function renameNoteSpeaker(id: number, speakerId: string, name: string): Promise<void> {
  return invoke("note_speaker_rename", { id, speakerId, name });
}

/** Give lines of a note to another speaker, or put them back (KNEG-578). Rust refuses when any line is no longer as `lines` says. */
export async function setNoteLinesSpeaker(id: number, lines: MovedLine[], target: MoveTarget): Promise<void> {
  return invoke("note_lines_set_speaker", { id, lines, target }).catch(writeFailure);
}

/** Names worth offering while typing: this note's calendar participants, then names used on other notes. */
export async function getNoteSpeakerSuggestions(id: number): Promise<string[]> {
  return invoke("note_speaker_suggestions", { id });
}

/**
 * The URL an `<audio>` element plays a note's recording from.
 *
 * The `recording` scheme is served by Rust (`src-tauri/src/recordings.rs`),
 * which looks the note up in `note_recordings` and streams the file from inside
 * the recordings directory with HTTP range support. The only thing in the URL
 * is the note id, so no path crosses the boundary in either direction.
 * `convertFileSrc` spells the scheme the way the platform's webview needs:
 * `http://recording.localhost/<id>` on Windows, `recording://localhost/<id>`
 * elsewhere.
 */
export function recordingSrc(noteId: number): string {
  return convertFileSrc(String(noteId), "recording");
}

/* --------------------------------------------------------- transcript export */

/**
 * Every format, so a picker cannot miss one. Mirrors `Format::all`.
 *
 * The one list here that is not generated: `ts-rs` declares the union type but
 * cannot emit a runtime array. `commands::tests::every_export_format_has_the_\
 * wire_spelling_the_frontend_sends` asserts these exact strings on the Rust
 * side, so a renamed variant fails a test rather than a render.
 */
export const EXPORT_FORMATS: readonly ExportFormat[] = [
  "txt",
  "md",
  "json",
  "srt",
  "vtt",
];

/** Render a transcript without writing anything. */
export async function exportNote(
  id: number,
  format: ExportFormat,
): Promise<ExportedTranscript> {
  return invoke("note_export", { id, format });
}

/**
 * Render a transcript and write it to a file the user picks.
 *
 * Returns the path written, or `null` if the user cancelled. The save dialog is
 * opened by Rust, so no path is ever passed from here — which is why this needs
 * no filesystem capability. See `docs/SECURITY.md`.
 */
export async function exportNoteToFile(
  id: number,
  format: ExportFormat,
): Promise<string | null> {
  return invoke("note_export_to_file", { id, format });
}

/* ------------------------------------------------------------------ settings */

export const getHomeTitlesHidden = () => invoke("home_titles_hidden");
export async function setHomeTitlesHidden(hidden: boolean): Promise<void> {
  return invoke("home_set_titles_hidden", { hidden });
}

export async function getSetting(key: string): Promise<unknown> {
  return invoke("settings_get", { key });
}

export async function setSetting(key: string, value: unknown): Promise<void> {
  return invoke("settings_set", { key, value });
}

/**
 * Every settings key that currently has a stored value. Values are not returned.
 *
 * Not the set of keys Rust will accept, which this said until 2026-08-31: the
 * command reads the `settings` table, so a key at its default has never been
 * written and does not appear. The list of keys the application has, and which
 * screen changes each one, is `config/settings-keys.json`, gated by
 * `tools/settings-audit/scan.mjs`.
 *
 * This and the two wrappers above it have no caller. Every screen goes through
 * a command named for the setting it changes instead, which is what lets that
 * gate tell a key with a way in from one without -- a generic writer would make
 * every key look reachable.
 */
export async function getSettingsKeys(): Promise<string[]> {
  return invoke("settings_keys");
}

/* -------------------------------------------------------------------- import */

export async function importOpenWhispr(path: string): Promise<ImportReport> {
  return invoke("import_openwhispr", { request: { path } });
}

/**
 * Open a native "choose a file" dialog for one of the files `Notes > Upload`
 * needs, and return the path and its selection ID, or `null` if cancelled.
 *
 * The renderer has no independent way to obtain a path here -- there is no
 * filesystem or dialog capability, so the only path this screen can ever
 * hold is one a real OS dialog returned from this call. **And that is now
 * checked rather than assumed.** Rust records the exact returned string and
 * keeps the file open, and the three commands that take a path --
 * `importAudioFile`, `importVideoFile` and `importOpenWhispr` -- refuse a path
 * that is not in that set. So a path this screen holds can be imported, and
 * tried again after a failure; a path invented anywhere else cannot. A path
 * leaves the set when it has been imported, when another file is chosen in its
 * place, or with `releaseImportFiles`.
 *
 * Two consequences worth knowing on this side. The string returned is the
 * display form, which is what to show the user and what to derive a note
 * title from -- Rust checks the exact string before resolving it, so do not
 * rewrite or normalise it here or it will stop matching. And a path whose
 * name does not survive lossy conversion cannot be imported at all; it is
 * refused rather than silently read.
 *
 * See `pick_import_file`'s doc comment in `commands.rs`, `docs/SECURITY.md`'s
 * Webview section, and `docs/BENCH_CHECK.md`'s Task 12 entry -- which still
 * carries the by-hand check that the policy is consulted on the real path.
 */
export async function pickImportFile(
  kind: ImportPickKind,
): Promise<ImportSelection | null> {
  return invoke("pick_import_file", { kind });
}

/**
 * Let go of the files chosen on `Notes > Upload`, because its page or its window has closed.
 *
 * Rust keeps a chosen file open so that what is imported is what was chosen. It lets go by itself
 * when the file has been imported or another is chosen in its place, but it can't see that the page
 * gave one up. A file left open keeps its drive from being ejected.
 */
export async function releaseImportFiles(selectionId?: string): Promise<void> {
  return invoke("release_import_files", { selectionId: selectionId ?? null });
}

/* ---------------------------------------------------------------- dictation */

export function pendingPaste(dismiss: number | null = null): Promise<[number, string, string | null] | null> {
  return invoke("dictation_pending_paste", { dismiss });
}

/**
 * The oldest recording that could not be transcribed, as its id and length in
 * milliseconds. `discard` first throws that one away.
 */
export function keptRecording(discard: number | null = null): Promise<[number, number] | null> {
  return invoke("dictation_kept_recording", { discard });
}

/**
 * Transcribe a kept recording with the service chosen now. The text joins
 * `pendingPaste`. False when no words were heard, and the recording stays.
 */
export function retryRecording(id: number): Promise<boolean> {
  return invoke("dictation_retry", { id });
}

export async function getDictationState(): Promise<SessionState> {
  return invoke("dictation_state");
}

/** Start recording, or finish and transcribe. One call, because one hotkey. */
export async function toggleDictation(): Promise<DictationOutcome> {
  return invoke("dictation_toggle");
}

export async function cancelDictation(): Promise<DictationOutcome> {
  return invoke("dictation_cancel");
}

export async function getInputDevices(): Promise<InputDevice[]> {
  return invoke("input_devices");
}

/**
 * Choose the microphone dictation and meetings record from, or `null` for the
 * system default: one choice for both, made on either page, saved before it
 * is applied (`audio.inputDevice`, KNEG-341). A meeting already running keeps
 * the microphone it opened.
 */
export async function setInputDevice(device: string | null): Promise<void> {
  return invoke("dictation_set_device", { device });
}

/**
 * The microphone the next recording will use, or `null` for the system
 * default. Read back so the screen can show the choice rather than assume
 * one -- the select was uncontrolled and showed "System default" whatever
 * was chosen. Saved (`audio.inputDevice`) and brought back at startup since
 * KNEG-341, and meetings read the same choice at Start.
 */
export async function getInputDevice(): Promise<string | null> {
  return invoke("dictation_device");
}

/**
 * The Meetings page's "Test microphone" (KNEG-364): five seconds of the saved
 * microphone, then what was heard. Its level arrives meanwhile as
 * `audio-level` with session `microphone-check`. Nothing is recorded or sent.
 * Refused, in a sentence starting "Not now: ", while a meeting is under way,
 * a dictation records, or another check runs.
 */
export async function checkMicrophone(): Promise<MicrophoneCheck> {
  return invoke("microphone_check").catch(actionFailure);
}

/**
 * Whether this platform can put text at the cursor at all.
 *
 * Asked up front so the UI can say so, rather than the user discovering it at
 * the end of their first dictation. False on Linux today.
 */
export async function isInsertionSupported(): Promise<boolean> {
  return invoke("insertion_supported");
}

export async function onDictationState(
  handler: (state: SessionState) => void,
): Promise<UnlistenFn> {
  return listen<SessionState>("dictation-state", (event) =>
    handler(event.payload),
  );
}

export async function onDictationOutcome(
  handler: (outcome: DictationOutcome) => void,
): Promise<UnlistenFn> {
  return onWindowMessage("dictation-outcome", handler);
}

export async function onOverlayDictationError(handler: (message: string) => void): Promise<UnlistenFn> {
  return onWindowMessage("overlay-dictation-error", handler);
}

/** A dictation was typed but cut short: the minutes kept, never its text (KNEG-602). */
export async function onOverlayDictationNotice(handler: (why: CutShort) => void): Promise<UnlistenFn> {
  return onWindowMessage("overlay-dictation-notice", handler);
}

export const toggleOverlayDictation = (): Promise<void> => invoke("overlay_toggle");
export const acceptMeetingOffer = (): Promise<void> => invoke("meeting_accept_offer");

/* ------------------------------------------------------------ sound levels */

/**
 * Every capture's live level (KNEG-371): about ten a second while it runs,
 * and a last 0 when it stops. One event for all of them; `session` and
 * `source` say whose, so a meter keeps only its own (`useAudioLevel`).
 */
export async function onAudioLevel(
  handler: (reading: AudioLevel) => void,
): Promise<UnlistenFn> {
  return listen<AudioLevel>("audio-level", (event) => handler(event.payload));
}

/* -------------------------------------------------------- local transcription */

export type { ServerHealth };
export async function getServerHealth(): Promise<ServerHealth> {
  return invoke("local_server_health");
}

export async function getLocalStatus(): Promise<LocalStatus> {
  return invoke("local_model_status");
}

/** Download and verify the server and one model. Returns how it was verified. */
export async function installLocalModel(modelId: string, approvedBytes?: number): Promise<string> {
  return invoke("local_model_install", { modelId, approvedBytes: approvedBytes ?? null });
}

export async function getSpeechSetupOptions(): Promise<SpeechSetupOptions> {
  return invoke("speech_setup_options");
}

/** After startup, store the engine, route and language in one transaction. */
export async function activateSpeechSetup(modelId: string, setupLanguages: string[]): Promise<number> {
  return startLocalServer(modelId, setupLanguages);
}

export async function startLocalServer(modelId: string, setupLanguages?: string[]): Promise<number> {
  return invoke("local_server_start", { modelId, setupLanguages: setupLanguages ?? null }).catch(actionFailure);
}

export async function stopLocalServer(): Promise<void> {
  return invoke("local_server_stop").catch(actionFailure);
}

/**
 * Replace the installed server binary with the one this build pins.
 *
 * Stops the running server, installs, and starts it again. The outcome says
 * whether it came back -- see `RefreshOutcome`, which reports that separately
 * from the replacement because they can go different ways.
 */
export async function refreshLocalServer(): Promise<RefreshOutcome> {
  return invoke("local_server_refresh").catch(actionFailure);
}

/* ---------------------------------------------------- local ASR (sherpa) */

/** The sherpa models, what is installed, and which one is selected. */
export async function getSherpaStatus(): Promise<SherpaStatus> {
  return invoke("sherpa_status");
}

/**
 * Install one model, and the offline CLI if it is not already there.
 *
 * Reports through the same `InstallProgress` event the whisper installer
 * uses -- one install at a time either way, and two progress channels for one
 * progress bar would be a way for them to disagree.
 */
export async function installSherpaModel(modelId: string): Promise<void> {
  return invoke("sherpa_install_model", { modelId });
}

/** Send dictation to one installed sherpa model. */
export async function selectSherpaModel(modelId: string): Promise<void> {
  return invoke("sherpa_use_model", { modelId });
}

/**
 * Record meetings with one installed streaming model.
 *
 * A separate call writing a separate setting, not a second use of
 * {@link selectSherpaModel}: the two engines run different models, and one
 * selection would mean choosing a Parakeet model for dictation silently
 * changed what a meeting recorded with.
 *
 * Does not start the server. That happens when a meeting starts, because a
 * 630 MB model loaded by a settings click is a cost the click did not
 * advertise.
 */
export async function selectSherpaStreamModel(modelId: string): Promise<void> {
  return invoke("sherpa_use_stream_model", { modelId });
}

export async function onInstallProgress(
  handler: (progress: InstallProgress) => void,
): Promise<UnlistenFn> {
  return listen<InstallProgress>("local-model-progress", (event) =>
    handler(event.payload),
  );
}

/* --------------------------------------------------- local text generation */

export async function getLocalLlmStatus(): Promise<LocalLlmStatus> {
  return invoke("local_llm_status");
}

/**
 * Download the server and one model, and its drafter if it has one.
 *
 * These are gigabytes. The caller shows the size before offering the button.
 */
export async function installLocalLlm(modelId: string): Promise<void> {
  return invoke("local_llm_install", { modelId });
}

/** Start the server on a model, and return the port it took. */
export async function startLocalLlm(modelId: string): Promise<number> {
  return invoke("local_llm_start", { modelId }).catch(actionFailure);
}

export async function stopLocalLlm(): Promise<void> {
  return invoke("local_llm_stop").catch(actionFailure);
}

/**
 * Replace the installed llama.cpp server binary with the build this version
 * pins.
 *
 * The same stop-replace-restart `refreshLocalServer` performs for
 * `whisper-server`, and it resolves with the same `RefreshOutcome` -- one shape
 * for both, because the two answer the same three questions and a second Rust
 * type rendering to the same TypeScript name is a failing `ipc_types` test
 * rather than a duplicate nobody notices.
 *
 * The llama server stops itself when idle, and a refresh that restarts it
 * re-arms that timer. Without it the replaced server would hold several
 * gigabytes until the application exits.
 */
export async function refreshLocalLlmServer(): Promise<RefreshOutcome> {
  return invoke("local_llm_refresh_server").catch(actionFailure);
}

/**
 * Hash an installed model against its pinned digest.
 *
 * **Slow, on purpose, and only when asked.** Everything else the screen reports
 * about an installed file compares two integers against a record written when it
 * was downloaded; this reads the whole file back, which is a minute or more for
 * the largest models. It is the only thing that proves the bytes.
 *
 * Resolves with the finding rather than rejecting on one: a file that does not
 * match its digest is an answer, not a transport failure, and the two must not
 * arrive through the same channel. It rejects only when the check could not be
 * made at all.
 */
export async function recheckLocalLlmModel(
  modelId: string,
): Promise<RecheckOutcome> {
  return invoke("local_llm_recheck_model", { modelId });
}

/**
 * Install progress, and the idle-stop notice.
 *
 * One channel for both because they change the same screen: a server that
 * stopped itself is as much news as a download that finished.
 */
export async function onLocalLlmProgress(
  handler: (progress: LocalLlmProgress) => void,
): Promise<UnlistenFn> {
  return listen<LocalLlmProgress>("local-llm-progress", (event) =>
    handler(event.payload),
  );
}

/* ---------------------------------------------------------------- local api */

export async function getLocalApiStatus(): Promise<LocalApiStatus> {
  return invoke("local_api_status");
}

export async function startLocalApi(): Promise<number> {
  return invoke("local_api_start");
}

export async function stopLocalApi(): Promise<void> {
  return invoke("local_api_stop");
}

/* ---------------------------------------------------------------- CLI, MCP */

export async function getCliStatus(): Promise<CliStatus> {
  return invoke("cli_status");
}

export async function getMcpStatus(): Promise<McpStatus> {
  return invoke("mcp_status");
}

/* ------------------------------------------------------------ media import */

/** ffmpeg's and yt-dlp's availability and install state, for `Notes > Upload`. */
export async function getMediaImportStatus(): Promise<SidecarStatus[]> {
  return invoke("media_import_status");
}

/** Download, verify and unpack one media-import sidecar. Nothing installs on its own. */
export async function installMediaImportSidecar(
  sidecar: MediaSidecar,
): Promise<void> {
  return invoke("media_import_install_sidecar", { sidecar });
}

/** Convert a local audio file with ffmpeg, then transcribe it. */
export async function importAudioFile(
  path: string,
  retryOf?: string | null,
): Promise<MediaImportResult> {
  return invoke("media_import_audio", { path, retryOf: retryOf ?? null });
}

/** Convert a local video file with ffmpeg (which drops the video track), then transcribe it. */
export async function importVideoFile(
  path: string,
  retryOf?: string | null,
): Promise<MediaImportResult> {
  return invoke("media_import_video", { path, retryOf: retryOf ?? null });
}

/** Progress of installing a media-import sidecar, or of a running import. */
export async function onMediaImportProgress(
  handler: (progress: MediaImportProgress) => void,
): Promise<UnlistenFn> {
  return listen<MediaImportProgress>("media-import-progress", (event) =>
    handler(event.payload),
  );
}

/* ------------------------------------------------------------------- route */

export async function getProcessingStatus(): Promise<ProcessingStatus> {
  return invoke("processing_status");
}

export async function setLocalOnly(localOnly: boolean): Promise<void> {
  return invoke("processing_set_local_only", { localOnly });
}

export async function getDictationRoute(): Promise<RouteReport> {
  return invoke("dictation_route");
}

/** Point dictation at the local model, or back at the configured provider. */
export async function setLocalModelEnabled(useLocal: boolean): Promise<void> {
  return invoke("dictation_use_local", { useLocal }).catch(actionFailure);
}

/**
 * Point dictation at a cloud provider and model.
 *
 * Both together, never one at a time: a provider change that left the previous
 * provider's model behind resolves to a model the new provider does not offer.
 * Rust refuses an unknown pair rather than storing it.
 */
export async function setCloudProvider(
  provider: string,
  model: string,
): Promise<void> {
  return invoke("dictation_set_cloud_provider", { provider, model });
}

/* -------------------------------------------------------------- updater */

/**
 * Check this project's own GitHub releases immediately on a person's click.
 * Rust also checks automatically on its daily schedule unless switched off;
 * this manual entry point does not change that schedule. See `updater.rs`.
 */
export async function checkForUpdate(): Promise<UpdateCheckResult> {
  return invoke("update_check");
}

/** What the last check found, without starting a new one. `null` until the first manual or automatic check. */
export async function getLastUpdateCheck(): Promise<UpdateCheckResult | null> {
  return invoke("update_check_last");
}

/** Hide the update notification window without forgetting what it found. */
export async function dismissUpdateNotification(): Promise<void> {
  return invoke("update_dismiss");
}

/** Open the Rust-built release page and dismiss this version for the session. */
export async function openUpdateReleasePage(): Promise<void> {
  return invoke("update_open_release");
}

/** Read automatic checking and the attempt time without reaching the network. */
export async function getUpdatePreferences(): Promise<UpdatePreferences> {
  return invoke("update_preferences");
}

/** Takes effect at the next hourly evaluation. */
export async function setAutomaticUpdateCheck(enabled: boolean): Promise<void> {
  return invoke("update_set_automatic", { enabled });
}

/** Fired whenever a check completes, whatever it found. */
export async function onUpdateCheckResult(
  handler: (result: UpdateCheckResult) => void,
): Promise<UnlistenFn> {
  return listen<UpdateCheckResult>("update-check-result", (event) =>
    handler(event.payload),
  );
}

/* -------------------------------------------------------------- calendars */

/**
 * The whole calendar picture: both OAuth providers plus Apple's unsupported
 * state. A pure local read — see `calendar.rs`'s module doc — so calling
 * this on every mount and after every mutation, the way `useRefresh` does,
 * never reaches the network on its own.
 */
export async function getCalendarStatus(): Promise<CalendarStatus> {
  return invoke("calendar_status");
}

/** Cached calendar projections never refresh tokens or make network requests. */
export async function getUpcomingMeetings(limit: number): Promise<UpcomingMeetings> {
  return invoke("calendar_upcoming", { limit });
}

export async function getMeetingCalendarCandidates(): Promise<CalendarCandidates> {
  return invoke("meeting_calendar_candidates");
}

/** Called when Meetings opens; Rust applies the per-provider five-minute throttle. */
export async function syncCalendarsIfStale(): Promise<ProviderSync[]> {
  return invoke("calendar_sync_if_stale");
}

export async function onCalendarChanged(handler: () => void): Promise<UnlistenFn> {
  return listen<void>("calendar-changed", () => handler());
}

/**
 * Save (or, given a blank string, clear) the OAuth client ID for `provider`.
 * The ID is a public setting. Replacing or clearing it also clears the saved
 * custom Google secret so credentials cannot carry over to a different client.
 */
export async function setCalendarClientId(
  provider: CalendarProvider,
  clientId: string,
): Promise<void> {
  return invoke("calendar_set_client_id", { provider, clientId });
}

/** Save an Advanced custom client. Secret changes stay in the Rust credential store. */
export async function setCustomCalendarClient(
  provider: CalendarProvider,
  clientId: string | null,
  googleSecret: SecretChange,
): Promise<void> {
  return invoke("calendar_set_custom_client", { provider, clientId, googleSecret });
}

/**
 * Run the loopback OAuth flow for `provider`: opens the system browser,
 * waits for it to come back, and identifies the account from its own
 * calendar list. Takes as long as the person takes at the consent screen —
 * up to five minutes — so this is only ever an explicit click, never
 * anything automatic.
 */
export async function connectCalendar(
  provider: CalendarProvider,
): Promise<ConnectOutcome> {
  return invoke("calendar_connect", { provider });
}

/** Stop waiting for browser sign-in; a no-op when no redirect is pending. */
export async function cancelCalendarConnect(provider: CalendarProvider): Promise<void> {
  return invoke("calendar_cancel_connect", { provider });
}

/** Remove a leftover account and queue its stored credential for cleanup. */
export async function removeLeftoverCalendar(provider: CalendarProvider, email: string): Promise<void> {
  return invoke("calendar_remove_leftover", { provider, email });
}

/** Retry pending credential deletions without contacting a provider. */
export async function retryCalendarCleanup(provider: CalendarProvider): Promise<void> {
  return invoke("calendar_retry_cleanup", { provider });
}

/** Disconnect whichever account is connected for `provider`, if any. */
export async function disconnectCalendar(
  provider: CalendarProvider,
): Promise<void> {
  return invoke("calendar_disconnect", { provider });
}

/**
 * Refresh the calendar list and every selected calendar's events for the
 * connected account. Also an explicit click — the only two commands that
 * reach the network on this screen are this one and `connectCalendar`.
 */
export async function syncCalendar(
  provider: CalendarProvider,
): Promise<SyncOutcome> {
  return invoke("calendar_sync", { provider });
}

/** Toggle whether one calendar is synced. */
export async function setCalendarSelected(
  provider: CalendarProvider,
  calendarId: string,
  selected: boolean,
): Promise<void> {
  return invoke("calendar_set_selected", { provider, calendarId, selected });
}

export function getMediaImportSnapshot(): Promise<ImportSnapshot | null> {
  return invoke("media_import_snapshot");
}


export type { OverlayPreferences };
export async function getOverlayPreferences(): Promise<OverlayPreferences> { return invoke("overlay_preferences"); }
export async function setOverlayPreferences(enabled: boolean): Promise<OverlayPreferences> { return invoke("overlay_preferences_set", { enabled }); }
export async function resetOverlayPosition(): Promise<void> { return invoke("overlay_position_reset"); }
export function onOverlayPreferences(handler: (value: OverlayPreferences) => void) { return listen<OverlayPreferences>("overlay-preferences", e => handler(e.payload)); }
export async function dragOverlay(phase: "start" | "move" | "end" | "cancel"): Promise<void> { return invoke("overlay_drag", { phase }); }
export async function setOverlayMessage(visible: boolean): Promise<void> { return invoke("overlay_message", { visible }); }

export async function getLocalDictationLanguages(): Promise<string[]> {
  return invoke("dictation_local_language");
}
export async function setLocalDictationLanguages(languages: string[]): Promise<void> {
  return invoke("dictation_set_local_language", { languages });
}

export function onLocalDictationLanguages(handler: (languages: string[]) => void) {
  return listen<string[]>("dictation-languages", event => handler(event.payload));
}

export async function setOverlayLanguageMenu(visible: boolean): Promise<void> { return invoke("overlay_message", { visible, menu: true }); }

/* Shared vocabulary: types generated from Rust. */
export type { DictionaryWord, DictionaryChange, VocabularyReview } from "../generated/ipc-types.js";
export const getVocabulary = () => invoke("vocabulary_list");
export const updateVocabulary = (add: string[], remove: string[]) => invoke("vocabulary_update", { add, remove });
export const editVocabulary = (id: number, word: string) => invoke("vocabulary_edit", { id, word });
export const reviewVocabulary = (provider: string, model: string | null = null) => invoke("vocabulary_review", { provider, model });

export const deleteVocabulary = (id: number) => invoke("vocabulary_delete", { id });
export const restoreVocabulary = () => invoke("vocabulary_restore");


export type { SummarySettings, SummaryState, SummaryReference, SummaryTopic, SummaryReadiness, SummarySetupTarget } from "../generated/ipc-types.js";
export type { SemanticStatus, MeaningHit, IndexCounts } from "../generated/ipc-types.js";

/* --------------------------------------------------------- search by meaning */

/** Search by meaning (KNEG-73): whether it is on, the model, the index's progress. */
export async function getSemanticStatus(): Promise<import("../generated/ipc-types.js").SemanticStatus> {
  return invoke("semantic_status");
}
/** The `search.semantic` writer. Called from Settings > Local text models only (settings audit, rule F). */
export async function setSemanticSearchEnabled(enabled: boolean): Promise<void> {
  return invoke("semantic_set_enabled", { enabled });
}
/** Download the embedding model, verified against its pinned digest; the person's own press. */
export async function installSemanticModel(): Promise<void> {
  return invoke("semantic_install");
}
/** Turn search by meaning off and delete its index and model. Notes are untouched. */
export async function removeSemanticModel(): Promise<void> {
  return invoke("semantic_remove");
}
// Reserve turns in typing order. A delayed reservation from an abandoned
// query must never invalidate a newer one. The searches themselves can overlap.
let lastReservation: Promise<number | null> = Promise.resolve(null);

/** The transcript rows closest in meaning; empty while it is off or not installed. */
export async function searchByMeaning(query: string, limit = 5, signal?: AbortSignal): Promise<import("../generated/ipc-types.js").MeaningHit[]> {
  if (signal?.aborted) return [];
  const reservation = lastReservation.then(() => signal?.aborted ? null : invoke("semantic_search_reset", { previous: null }));
  lastReservation = reservation.catch(() => null);
  const requestId = await reservation;
  if (requestId === null || signal?.aborted) return [];
  const cancel = () => { void invoke("semantic_search_reset", { previous: requestId }).catch(() => {}); };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    return await invoke("semantic_search", { query, limit, requestId });
  } finally {
    signal?.removeEventListener("abort", cancel);
  }
}
export const onSemanticChanged = (handler: () => void) => listen("semantic-changed", () => handler());
import type { SummarySettings } from "../generated/ipc-types.js";
export const getSummaryReadiness = () => invoke("summary_readiness_get");
export const getSummarySettings = () => invoke("summary_settings_get");
export async function setSummarySettings(settings: SummarySettings): Promise<void> { return invoke("summary_settings_set", { settings }); }
export const getNoteSummary = (id: number) => invoke("note_summary_get", { id }).catch(readFailure);
export const generateNoteSummary = (id: number, revision: number, replaceEdited: boolean, retry: boolean) => invoke("note_summary_generate", { id, revision, replaceEdited, retry }).catch(writeFailure);
export const cancelNoteSummary = (id: number) => invoke("note_summary_cancel", { id }).catch(writeFailure);
export const updateNoteSummary = (id: number, revision: number, content: string) => invoke("note_summary_update", { id, revision, content }).catch(writeFailure);
export const exportNoteSummary = (id: number, format: "md" | "txt") => invoke("note_summary_export", { id, format });
export const onNoteSummaryChanged = (handler: (id: number) => void) => listen<number>("note-summary-changed", event => handler(event.payload));

// Speaker labels are added to a meeting note after it is saved. `null` is a
// note that never asked for them.
import type { MovedLine, MoveTarget } from "../generated/ipc-types.js";
export type { MovedLine, MoveTarget, SpeakerLabelState } from "../generated/ipc-types.js";
export const getNoteSpeakerLabels = (id: number) => invoke("note_speaker_labels_get", { id }).catch(readFailure);
export const retryNoteSpeakerLabels = (id: number) => invoke("note_speaker_labels_retry", { id }).catch(writeFailure);
export const dismissNoteSpeakerLabels = (id: number) => invoke("note_speaker_labels_dismiss", { id }).catch(writeFailure);
export const onNoteSpeakerLabelsChanged = (handler: (id: number) => void) => listen<number>("note-speaker-labels-changed", event => handler(event.payload));

/** Lightweight participant acknowledgement; never fetch the note body. */
export async function getNoteMetadataForPeople(id: number): Promise<NoteListItem | null> {
  return invoke("notes_get_summary", { id });
}

export async function getSpeechInstallations(): Promise<SpeechInstallSnapshot> { return invoke("speech_installations"); }
export function onSpeechInstallations(handler: (jobs: SpeechInstallSnapshot) => void): Promise<UnlistenFn> { return listen<SpeechInstallSnapshot>("speech-installations", event => handler(event.payload)); }

/** Runtime progress for Stop/recovery; revisions order snapshots and events. */
export async function onMeetingProgress(handler: (update: FinalisationUpdate) => void): Promise<UnlistenFn> {
  return listen<FinalisationUpdate>("meeting-progress", event => handler(event.payload));
}

export async function getKnownVoicesStatus(noteId?: number, speakerId?: string): Promise<import("../generated/ipc-types.js").KnownVoicesStatus> { return invoke("known_voices_status", { noteId: noteId ?? null, speakerId: speakerId ?? null }); }
export async function setKnownVoicesEnabled(enabled: boolean): Promise<void> { return invoke("known_voices_set_enabled", { enabled }); }
export async function enrollKnownVoice(noteId: number, speakerId: string, name: string, replaceId: number | null): Promise<number> { return invoke("known_voice_enroll", { noteId, speakerId, name, replaceId }); }
export async function renameKnownVoice(id: number, name: string): Promise<void> { return invoke("known_voice_rename", { id, name }); }
export async function deleteKnownVoice(id: number): Promise<void> { return invoke("known_voice_delete", { id }); }
export async function repairKnownVoices(): Promise<void> { return invoke("known_voices_repair"); }
