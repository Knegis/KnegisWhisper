# Architecture

KnegisWhisper pairs a Tauri 2 Rust backend with a React 19 frontend.
Rust owns hardware, processes, durable writes and network clients.
React owns editing sessions and current user intent. See the
[workflow traces](#trace-a-workflow) for the crossing points.

## Layout

```text
apps/desktop/
  src/                     React 19 + Vite + TypeScript
  src-tauri/               desktop workflows, runtime adapters, windows, IPC and capabilities
crates/
  app-core/                dictation orchestration, insertion outcomes, settings
  calendar-core/           calendar clients and cache
  audio-core/              cpal mic, per-OS system audio, VAD, levels, mixing, WAV
  transcription-core/      route resolution + executors (local, http-batch, streaming)
  reasoning-core/          BYOK, enterprise, and local llama.cpp dispatch
  meeting-core/            session lifecycle, audio feed and meeting providers
  transcript-text/         shared transcript text operations
  sidecar/                 verified tool installation and lookup
  notes-core/              notes, transcripts, recording ownership, recovery and sharing
  storage/                 SQLite pools, migrations, settings, jobs, history and import
  provider-registry/       data-driven registry; generates Rust and TS types
  provider-probe/          live connection tests; the only thing that may call a provider "connected"
  platform/                shortcuts and key hooks, text insertion, meeting and microphone detection
                           (the tray and start at sign-in are in apps/desktop/src-tauri)
  overlay/                 privacy overlay + capture-exclusion diagnostics
  local-api/               axum, loopback only, bearer auth
  security/                OS credential store, redaction, path and URL validation
  network-policy/          the only egress point; purpose-tagged requests
tools/
  knegiswhisper/           CLI
  knegiswhisper-mcp/       stdio MCP server
  integration-audit/       baseline generator + parity gate
config/                    the machine-readable contracts
docs/                      this directory
```

## Division of responsibility

**Rust owns** application lifecycle, window management, tray, global shortcuts, audio capture,
system audio, clipboard and text insertion, database access, credential access, process
detection, the local API, sidecar lifecycle, provider dispatch, network policy, file management,
and import orchestration.

The desktop runtime assembles the meeting session, summary pipeline and model
downloads. The [background worker](../apps/desktop/src-tauri/src/job_worker.rs)
checks generation changes for summaries and speaker labels. A failed status
read leaves the worker running. [Sidecar helpers](../crates/sidecar/src/process.rs)
share port selection, local model launch and shutdown operations. Each runtime
retains its own readiness checks, lifetime policy and restart behavior.

The meeting watchdog accepts an explicitly minimized taskbar window only for
the current, previously painted document and recording. Windows adds a recording
badge and title. Restoring the panel resumes frame acknowledgments. A replaced
webview must establish its own indicator. The synthetic Windows test in
[the meeting harness](../apps/desktop/src-tauri/src/meeting/runtime_harness/native_panel.rs)
exercises movement, live updates and the recording across two minimize cycles.
Losing captions leaves capture active. A stalled recorder clears the Windows
recording badge and restores the panel so the user can save the available audio.
Audio that can't be written restores the panel too. The badge stays, because the
microphone is still open.

**React owns** rendering, local UI state, forms, settings, transcript display, meeting controls,
notes, model selection, and provider configuration.

They communicate only through typed Tauri commands and events. The frontend has **no**
unrestricted shell, filesystem, HTTP, process-spawning, database, or credential access — and no
`http:` capability at all.

### Command contracts

The [command generator](../tools/command-audit/generate.mjs) reads the Tauri
registration list and command signatures. Run `node tools/command-audit/generate.mjs`
after changing a command. To refresh exported payload types, set
`KW_WRITE_IPC_TYPES=1` for `cargo test -p knegiswhisper --lib ipc_types`.
Clear the variable before checking the result. The renderer wrappers and the
development handlers use the same generated command map. Run
`npm --prefix apps/desktop test` to check regeneration, TypeScript, pure
logic and mounted React components. The repository contracts also check the
generated map. Body validation and native IPC permissions still need Rust tests.

### Recovering a note operation

The [write contract](../crates/notes-core/src/write_error.rs) covers note
updates, summary edits and job changes, and recording attachment or deletion
retries. Keep the draft until the result is known. The renderer uses the
code for decisions and displays the message and short support reference.

| Code | Recovery | Handling |
|---|---|---|
| `conflict` | `review` | Compare the stored revision before replacing another edit. |
| `missing` | `copy` | Keep a copy of the draft. The original note is gone. |
| `trashed` | `restore` | Restore the note before saving. |
| `rejected` | `retry` | The write did not commit. Correct the problem before retrying. |
| `unknown-commit` | `read-back` | Read storage first. Reconcile what survived before repeating the action. |

Only the last case sets `unchanged` to false. A lost reply, older string
response or unrecognized code gets the same conservative treatment in
[writeError.ts](../apps/desktop/src/lib/writeError.ts). For a summary, compare
the attempted text and the expected next revision. A match settles the save.
A different edit requires review. If the read fails, keep the draft and
try the read again. A failed read after a committed action also requires
read-back, even when the action was a recording deletion.

Read-only summary, recording and speaker-label commands distinguish
`missing` from `unavailable`. Retry an unavailable read without repeating
a mutation. Storage diagnostics record the failing category and a reference
or source location. Keep SQL values and provider responses out of the log.

### Direct Rust dependencies

The [allowlist](../tools/ci/rust-edges.json) names each permitted direct workspace
edge, split by normal, dev and build use. CI compares Cargo declarations, including
optional and target-specific dependencies, with `node tools/ci/rust-edges.mjs`.
Test the checker with `node --test tools/ci/rust-edges.test.mjs`. Update this map
and justify new edges in the same change. The check covers workspace and path
dependencies, Tauri and SQLx. Third-party dependencies outside those families and
transitive dependencies still need code review.

| Layer | Responsibility and exceptions |
|---|---|
| Desktop | Only `knegiswhisper` depends on Tauri, its plugins and build support. It composes providers, storage, platform services and domain crates. Direct SQLx is confined to desktop test setup and fault injection. |
| Workflow | `app-core` orchestrates dictation with audio, recognition and stored preferences. `meeting-core` owns the lifecycle transitions, live audio feed and provider interface. It can use the speech, sidecar, policy and audio crates. Storage, windows and device start acknowledgments enter through the caller. |
| Data | `storage` owns migrations. `notes-core` coordinates note transactions and recording ownership. Calendar cache and local API use SQLx for their own transactional operations. Calendar tests use storage for a migrated database. |
| Providers | Transcription and reasoning use the registry, policy and shared security primitives. Reasoning reuses endpoint validation and routing from transcription. Probes reuse reasoning and registry configuration. Only transcription tests depend on notes for interoperability checks. |
| Platform | Platform owns shortcuts and OS insertion and can use overlay services. Only its tests need the audio fixtures. Security, network policy, overlay and transcript text have no workspace dependencies. Audio depends on security for checked file handling. |
| External clients | CLI uses the local API and security primitives. MCP delegates to CLI. Direct database and server fixtures in both clients are limited to dev dependencies. |

### Desktop responsibility map

The root modules retain their exported types and command names. Tauri adapters
check window identity, collect state, deliver events and own real resources.
Reusable decisions include dictation delivery in `kw-app-core`, start, Stop,
exit and recovery claims in `kw-meeting-core::session`, capture permits in
`kw-audio-core` and storage ownership in `kw-notes-core`. Exercise these
without a webview with `cargo test -p kw-meeting-core -p kw-audio-core -p kw-notes-core -p kw-app-core`.
The [runtime harness](WORKFLOW_EVIDENCE.md) adds real desktop wiring around
controlled collaborators.

| Desktop root | Focused modules and retained work |
|---|---|
| `calendar` | `client` and `connection` own identity changes and cleanup. `sync` publishes provider snapshots. `status`, `events` and `problem` project local state and safe diagnostics. The runtime keeps account guards and command dispatch. |
| `commands` | Library edits, exports, shortcuts, provider setup, import grants and history have separate adapters. Root handles shared errors and basic settings. |
| `dictation` | `capture` owns the microphone thread. `routing`, `recognition` and `delivery` isolate destination choice, inference and insertion. Root coordinates hotkeys and runtime state. |
| `media` | `tools`, `conversion`, `process`, `speech` and `persistence` own installation, command arguments, supervised children, transcription leases and publication. Keep the import job sequence together so cleanup and cancellation remain visible across the file and URL paths. |
| `meeting` | `detection`, `start`, `providers`, `streaming` and `language` prepare and run the session. `finish` closes capture. `notes` chooses the transcript and `save` persists it. `recover_session` and `correction` handle interrupted recordings and explicit recognition requests. `ipc` exposes the main controls. |
| `activity` and `diagnostics` | Read current and persisted work. Project safe failure codes and support references. Each underlying workflow owns its writes, retries and cancellation. |

The larger calendar and meeting characterization suites stay together in
test-only modules because they share fault injection and fixture construction.
For the split, capture `node tools/command-audit/scan.mjs --json` and the Git
blob of `apps/desktop/src/generated/ipc-types.ts` before and after the move.
Compare the entire registered list and generated type file. The settings and
command audits walk nested modules, including these tests.

### React state ownership

| Screen | Source of truth | Intent and derived display |
|---|---|---|
| Shell, Meetings and meeting preferences | `MeetingSession` subscribes once per main window. An event immediately changes the available controls. Status reads after events, commands and visible polling compete by request order. The last subscriber invalidates the outstanding read. | `useRecordingControls` accepts an outcome once per cycle, whether IPC or the event delivers it first. Live rows derive from the current cycle. The page owns the name, folder and desired inputs until Start. Discard verifies the same session around confirmation and sends the session ID to Rust. |
| Meeting panel | The separate webview binds a status read to the current panel document. It can paint captions only after confirming capture exclusion or a deliberate reveal. | Its own draft is handed off by session ID and edit revision. The panel retains its separate registration handshake. Progress on both surfaces uses the greatest Rust revision. |
| Meeting setup | `meetingPreferences`, `meetingEngines` and `useProviderReview` share reads, availability, fallback selection and review identity. `applyMeetingChoice` writes the selected model before a dependent provider. | Meetings writes a menu choice immediately. Settings owns its draft until an ordered write confirms it. Choosing a local model from Settings leaves the provider alone. A stale review cannot enable Start. |
| Note and summary | The library keys a workspace by ID and explicit reopen. `useNoteDraft` owns text, conflict resolution and the close guard. `useNoteTranscript` owns row, attachment and speaker replies. `SummaryPane` owns one confirmed summary and one draft. | Pending edits take precedence over a delayed read. A newer event invalidates a prior speaker read or transcript page. Headings derive from the confirmed summary. Playback stays mounted across layouts. Hidden summary tabs refresh on a source change and pause routine polling. |

`listenUntilDisposed` handles synchronous registration failure, a late async
registration, queued callbacks after teardown and effect replay. The calendar
uses the ready callback to start a sync only after it can observe changes.
The note close listener prevents the native close synchronously while it waits
for pending writes. The language popup has two independent subscriptions and
one latest read. Callers own their error messages and any work already running.

Run `npm --prefix apps/desktop test` for the event and session ordering tests.
On Windows, `node tools/visual-check/run-all.mjs --only workflow-focus,workflow-races`
uses invented data and isolated browser profiles. Compare the geometry, screenshots
and selected tab in each timestamped results directory before and after a UI move.

## Trace a workflow

These diagrams show the order of ownership transfers. An arrow means the caller
hands control or a result to the next component. To change one, edit the text
here, follow the linked functions through their current callers, and rerun the
linked checks. Keep verification dates and measured outcomes in
[workflow evidence](WORKFLOW_EVIDENCE.md) and [dated reports](evidence/).

### Dictation

```text
Dictation button / overlay / global shortcut
  → DictationRuntime.press or finish_if_recording
  → microphone capture → speech gate → recognition → optional cleanup
  → stage delivery if history is enabled → OS insertion
  → settle the history row or keep undelivered text available for Copy
```

1. The [view](../apps/desktop/src/views/Dictation.tsx) calls
   [typed IPC](../apps/desktop/src/lib/ipc.ts). `dictation_toggle`,
   `overlay_toggle` and `on_hotkey` converge in the
   [desktop runtime](../apps/desktop/src-tauri/src/dictation.rs).
   A hold release targets the generation that started capture.
2. [Dictation](../crates/app-core/src/dictation.rs) owns the state machine
   and accepts a recorder, recognizer, inserter and history implementation.
   The desktop supplies [capture](../apps/desktop/src-tauri/src/dictation/capture.rs),
   [route selection](../apps/desktop/src-tauri/src/dictation/routing.rs),
   [recognition](../apps/desktop/src-tauri/src/dictation/recognition.rs)
   and [delivery](../apps/desktop/src-tauri/src/dictation/delivery.rs).
3. With history enabled, the application stages the text in
   [SQLite](../crates/storage/src/transcriptions.rs) before attempting
   [insertion](../crates/platform/src/insertion.rs). Finishing delivery
   updates that row. A staged row can survive a crash between those operations.
   There is no transaction spanning SQLite and another application's editor.
   Windows [screenshot handling](../crates/platform/src/insertion/screenshot.rs)
   restores supported image data only while the clipboard is still ours.
   With a copied file, or an image it can't restore, insertion leaves the
   clipboard alone and types the text directly.
4. Failed paste with a history row points back to Dictation. Without a saved
   row the main window shows [PendingPaste](../apps/desktop/src/components/PendingPaste.tsx)
   across pages. Each dismissal names the item. These copies live in memory
   and disappear on exit. Disabling history never silently creates a transcript
   on disk.
5. When transcription fails, the session keeps the recording in memory (at most
   256 MB, oldest dropped first) and the same window offers Try again and
   Discard. `dictation_retry` uses the destination chosen now, offers the text
   for copying and puts it on the failed history row if that row still exists.

Use the [application tests](../crates/app-core/src/dictation.rs), the
[desktop history exercise](../apps/desktop/src-tauri/src/meeting/runtime_harness/sustained/dictation.rs)
and the [Windows receiver](../crates/platform/tests/screenshot_clipboard.rs)
to check this path. The receiver uses a disposable window station.

### Meeting Stop

```text
Main window or recording panel → meeting_stop(session)
  → claim the matching live session → stop capture and request WAV close
  → confirm device release and recorder termination
  → finish live transcription → choose transcript and fallback
  → finalize note and recording ownership → publish outcome
```

1. [Recording controls](../apps/desktop/src/views/meetings/useRecordingControls.ts)
   and the [panel](../apps/desktop/src/components/MeetingPanel.tsx) send the stop
   command through the [IPC adapter](../apps/desktop/src-tauri/src/meeting/ipc.rs).
   The [session state machine](../crates/meeting-core/src/session.rs) arbitrates
   Stop, discard, exit and restart. A command for an older session cannot finish
   the replacement.
2. [Stop](../apps/desktop/src-tauri/src/meeting/finish.rs) takes the live
   handles, signals capture and sends the recorder close command before
   waiting for notes, speech or network responses. [Capture permits](../crates/audio-core/src/permit.rs)
   and the [recorder](../apps/desktop/src-tauri/src/meeting/recorder.rs)
   distinguish a stop request from actual device shutdown. A caller timeout
   leaves finalization running and blocks a new recording until it settles.
3. [Streaming](../apps/desktop/src-tauri/src/meeting/streaming.rs) drains the
   [audio feed](../crates/meeting-core/src/feed.rs). The
   [selection policy](../apps/desktop/src-tauri/src/meeting/notes.rs) weighs
   the live text, missing intervals and final recognition. A blank retry cannot
   replace usable captions. Multilingual Whisper switches on a future audio
   boundary. [Language checkpoints](../apps/desktop/src-tauri/src/meeting/language/checkpoint.rs)
   let recovery reuse the same boundaries.
4. The [save adapter](../apps/desktop/src-tauri/src/meeting/save.rs) composes
   metadata, notes and transcript, including the provisional path. The
   [notes transaction](../crates/notes-core/src/provisional.rs) and
   [ownership checks](../crates/notes-core/src/recordings/ownership.rs)
   protect the durable result. An interrupted save can leave a provisional
   note or an unclaimed WAV. [Recovery](../apps/desktop/src-tauri/src/meeting/recover_session.rs)
   checks for an existing owner before publishing. Retention and deletion
   follow the ownership rules below.

The [runtime harness](../apps/desktop/src-tauri/src/meeting/runtime_harness.rs)
tests these boundaries with controlled devices and providers. The
[restart tests](../crates/notes-core/tests/restart.rs) reopen files and
SQLite. [Native checks](../tools/ci/native-windows.mjs) exercise real WebViews.
Use [the workflow inventory](../tools/ci/workflows.json) to find the filter
for each scenario. Run `node tools/ci/workflows.mjs --layer rust` and
`node tools/ci/workflows.mjs --layer browser` from the repository root.

### Editor and navigation boundaries

| User action | Owner and guarantees |
|---|---|
| Edit a note | [NoteEditor](../apps/desktop/src/components/NoteEditor.tsx) seeds a Milkdown document when its identity changes. The editor publishes current Markdown on input. [The draft](../apps/desktop/src/components/note/useNoteDraft.ts) owns the unsaved title and body. |
| Save or change pages | [useAutosave](../apps/desktop/src/lib/useAutosave.ts) serializes queued edits. [Note writes](../apps/desktop/src/lib/noteSave.ts) and [summary writes](../apps/desktop/src/lib/summarySave.ts) compare against the expected version. After an uncertain reply they check the stored value before another write. [SettingsDrafts](../apps/desktop/src/components/SettingsDrafts.tsx) registers work for navigation and quit. |
| Open a transcript or recap | [The workspace](../apps/desktop/src/components/NoteWorkspace.tsx) owns tabs, selection and the player. [Recap items](../apps/desktop/src/lib/meetingRecap.ts) derive from the current summary. Links point into the transcript. Recheck a source before playback or sharing. |
| Correct a language | [The review dialog](../apps/desktop/src/components/note/Correction.tsx) previews a candidate. [Correction storage](../crates/notes-core/src/correction.rs) checks the source again before replacing it. The original remains readable until approval. |
| Return to unfinished work | Home shows a title-free summary of running work and review requests. Its [Activity](../apps/desktop/src-tauri/src/activity.rs) page lists ongoing and recent operations and links to the screen that owns each decision or retry. |

[IPC tests](../apps/desktop/src-tauri/src/commands/workflow_ipc_tests.rs)
exercise real command dispatch and a disposable database. Use the
[frontend tests](../apps/desktop/tests) for queue ordering and failure
reconciliation. Check focus, modal behavior and playback using the
[browser fixtures](../tools/visual-check/README.md).

### Updating the map

* When moving a command, follow its TypeScript wrapper to the registered
  Rust function. Update the ownership table and any affected sequence here.
  Check the [IPC type export](../apps/desktop/src-tauri/src/ipc_types.rs)
  and command, settings and parity audits.
* When moving a responsibility between crates, explain the direction of
  the new dependency. Change the [allowlist](../tools/ci/rust-edges.json)
  and its [tests](../tools/ci/rust-edges.test.mjs) together. Run
  `node tools/ci/rust-edges.mjs`.
* For a new durable state, record who may create it, who may delete it
  and what the next startup will do. Extend the migration, restart and
  [workflow](../tools/ci/workflows.json) tests before changing the map.
  Record dated results separately from these instructions.

## Provider identity and connectivity

[Provider registry generation](../tools/integration-audit/generate-provider-registry.mjs)
transforms the pinned integration baseline into a
[registry](../config/provider-registry.json). It includes credential slots
that are independent of any one listed model, retired entries and explicit
transcription upload limits. Change the generator and its inputs together.
Rust [loads the registry](../crates/provider-registry/src/lib.rs) and
the [TypeScript generator](../tools/integration-audit/generate-ts-types.mjs)
publishes the matching frontend data. The registry check, generated types
check and [IPC parity](../tools/integration-audit/verify-parity.mjs) run
together in `node tools/release/contracts.mjs`.

The [probe crate](../crates/provider-probe/src/lib.rs) checks catalogue,
chat and voice responses. It treats missing fields and empty completions
as failures. A test tone can check transport and credentials. Use the
speech fixture to assess recognition. If every probe was skipped, the
screen cannot claim a verified connection.

### Meeting providers

Use the [provider interface](../crates/meeting-core/src/lib.rs) and
[capability registry](../crates/meeting-core/src/capabilities.rs) together
with the [desktop factory](../apps/desktop/src-tauri/src/meeting/providers.rs).
The registry maps provider IDs to local windowed recognition, local
streaming, OpenAI Realtime, AssemblyAI or Deepgram. A transport module
on disk alone does not make an option selectable. The factory checks
settings, availability and credentials. Provider limits, speaker support,
partial text, reconnect behavior and keyterm support vary by client.

Use [the live timeline](../crates/meeting-core/src/language.rs) for
in-session language changes on multilingual Whisper. Provider choices
without live switching rely on retained audio for a later correction.
[Saved recognition](../apps/desktop/src-tauri/src/meeting/correction.rs)
runs from the recording with its own progress, cancellation and review.

### Network policy

[Network policy](../crates/network-policy/src/lib.rs) builds outbound
HTTP clients with a request purpose. The [Clippy configuration](../clippy.toml)
restricts direct use of client constructors. Review the
[network boundary](NETWORK_BOUNDARY.md) for exceptions and the limits of
static enforcement. The processing policy is described below.

### Overlay diagnostics

Capture exclusion has four possible results, active with evidence,
unsupported, failed and unknown. Report active only when the platform
adapter can verify it. See [platform support](PLATFORM_SUPPORT.md).

## Storage

[Storage](../crates/storage/src/lib.rs) opens SQLite, configures the pool
and applies numbered [SQLx migrations](../crates/storage/migrations).
Each released migration is immutable. Add a new numbered migration for
the next shape and extend the upgrade matrix. The notes crate, calendar
cache and local API also perform transactions as described in the
dependency map.

The [OpenWhispr importer](../crates/storage/src/import.rs) reads the foreign
database through a separate connection. It inspects available columns,
copies supported local data and populates the FTS index through triggers.
A foreign import and an application database upgrade follow separate paths.
Calendar grants must match the configured client. Imported or unbound
grants require reconnecting. The desktop reads eligible calendar snapshots
from the local cache. See [calendar setup](CALENDAR_PROVIDER_SETUP.md).

[Storage paths](../crates/storage/src/paths.rs) handle the model cache and
audio scratch directory fallback for native tools with non-ASCII path
limitations.

### Recording ownership and recovery

The [ownership module](../crates/notes-core/src/recordings/ownership.rs)
coordinates attached recordings, provisional meetings, recovery claims
and pending deletion. The database guards in
[0024](../crates/storage/migrations/0024_recording_ownership.sql)
protect the same boundaries across independent connections. Keep an
in-process read lease for work consuming a recording. A deletion request
can then wait for the reader, and cleanup can retry after an OS file lock.
Do not infer that a WAV is orphaned from a single missing attachment row.

* [Discard](../apps/desktop/src-tauri/src/meeting/discard.rs) records
  intent so an interrupted discard does not resurface as recoverable work.
  [Copy reservations](../crates/storage/migrations/0026_copy_reservations.sql)
  cover the gap between creating an imported file and linking it.
* [Drafts](../apps/desktop/src-tauri/src/meeting/draft.rs) and language
  checkpoints accompany the recording. Cleanup must account for temporary
  files and permanent sidecars. Keep the underlying audio when recognition
  is uncertain and it is still needed for recovery.
* [Activity](../crates/storage/src/activity.rs) records download attempts by asset.
  [Language correction](../crates/storage/migrations/0028_recognition.sql)
  stores work separately until approval. Preserve these states across
  upgrades or provide an explicit, recoverable transition.

Run the [upgrade matrix](../crates/notes-core/tests/upgrades.rs) and
[restart tests](../crates/notes-core/tests/restart.rs) against temporary
profiles after changing a migration, file transition or retry rule.

## Sidecars

Six sidecars are pinned in `config/sidecars.json` and downloaded when the user installs them;
none is kept in this repository.

- Three are long-lived loopback servers: `whisper` (whisper.cpp's server), `llama` (llama.cpp's
  server) and `sherpa-stream` (sherpa-onnx's streaming WebSocket server, for local streaming
  meetings).
- Two run once per job over stdio: `ffmpeg`, which converts imported media to WAV, and
  `sherpa`, sherpa-onnx's command-line tools for file transcription and speaker labels.
- `yt-dlp` is pinned for URL import, which is withdrawn, so nothing installs or starts it.

The local API is a fourth loopback server, but it runs inside the application rather than as a
child. Known voices extracts voice samples in a second copy of the application, started with
`--known-voices-worker`, so a native crash there cannot close the app. Each child is started by
Rust; the frontend cannot spawn anything.

Two upstream mechanisms are ported rather than reinvented: a **multi-candidate binary path probe**
that requires the executable bit and returns `None` for graceful fallback, and a **PID-file reaper
that verifies the process command line** before signalling. Without that verification, a stale PID
file gets an unrelated process killed after a crash.

Versions are pinned and digests verified. The pinning is deliberate: an upstream whisper.cpp bump
must not change transcription output between releases.

## Processing choices

The desktop creates one `NetworkPolicy` per profile. Its clones share a
`ProcessingPolicy`. Startup reads `processing.localOnly` before constructing
clients. An unreadable preference blocks external processing. In the desktop
`processing/report.rs` resolves the same speech and chat routes as dispatch.
Loopback endpoints stay on the device. A server elsewhere on the LAN receives
content off the device.

Only the Local only switch takes exclusive access to processing. Ordinary
dictation and summary settings use separate locks to serialize changes with
each workflow's start. A model change leaves background summaries available.
Meeting capture permits independent settings changes. The privacy report reads all
destinations from one SQLite snapshot. Background jobs wait for a privacy
transaction and recheck consent after it completes.

The Local only command updates speech destinations,
remote cleanup, automatic summaries and queue consent in one transaction,
then publishes the cleanup slot and policy. A failed commit blocks remote
processing until the user can verify the setting. Dictation takes a read
permit during Start and disallows changes outside Idle. Streaming providers
hold a permit through the socket pump and Stop. All transcription executors
and chat requests recheck the resolved route, including retries. The HTTP
builder also enforces the rule for provider requests. Model installation,
updates, calendar access and explicit sharing are independent operations.

The main renderer projects only steps used by that workflow. Manual summaries
have a separate destination even with automatic summaries off. Active meeting
provider information overrides the saved default. `processing.test.ts`,
`processing/tests.rs`, the runtime harness and the private browser fixture
`privacy-settings` cover changes, stale jobs and user-visible state.

## Security posture

See [Security](SECURITY.md) for the content security policy, window
capabilities, typed commands, OS credential storage and loopback listeners.
Keep credentials, tokens, clipboard contents, raw audio and full transcripts
out of logs and diagnostic exports.
