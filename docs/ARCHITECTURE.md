# Architecture

KnegisWhisper is a Tauri 2 desktop application: a Rust backend that owns everything stateful or
privileged, and a React 19 frontend that renders. There is no Electron runtime anywhere in the
architecture.

## Layout

```text
apps/desktop/
  src/                     React 19 + Vite + TypeScript
  src-tauri/               desktop runtime adapters, window creation, IPC and capabilities
crates/
  app-core/                dictation orchestration, settings and application state
  calendar-core/           calendar clients and cache
  audio-core/              cpal mic, per-OS system audio, VAD, levels, mixing, WAV
  transcription-core/      route resolution + executors (local, http-batch, streaming)
  reasoning-core/          BYOK, enterprise, and local llama.cpp dispatch
  meeting-core/            session lifecycle, audio feed and meeting providers
  transcript-text/         shared transcript text operations
  sidecar/                 verified tool installation and lookup
  notes-core/              notes, folders, transcripts, dictionary, export, import
  storage/                 sqlx, migrations, the OpenWhispr importer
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

`provider-registry` and `integration-registry` are one crate rather than two: they would share
the same generated types and the same manifest, so splitting them buys nothing and risks a
dependency cycle.

## Division of responsibility

**Rust owns** application lifecycle, window management, tray, global shortcuts, audio capture,
system audio, clipboard and text insertion, database access, credential access, process
detection, the local API, sidecar lifecycle, provider dispatch, network policy, file management,
and import orchestration.

**React owns** rendering, local UI state, forms, settings, transcript display, meeting controls,
notes, model selection, and provider configuration.

They communicate only through typed Tauri commands and events. The frontend has **no**
unrestricted shell, filesystem, HTTP, process-spawning, database, or credential access — and no
`http:` capability at all.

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
| `meeting` | `detection`, `start`, `providers`, `streaming`, `finish`, `recover_session` and `transcription` follow one session from offer to saved note. `ipc` exposes the commands. Root retains the live handles and status projection so the locking order is visible. |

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

## Single source of truth for providers

`config/provider-registry.json` is derived once from the frozen upstream baseline and is
thereafter authoritative. **23 providers, 96 models, 21 credential slots, declared once.**

The slot count was 9 until the Providers screen was written, because the set was derived from the
provider lists. Six slots belong to no provider — `openrouter`, which upstream pinned no model
list for, and five per-feature custom endpoints — so `config/integration-manifest.json` declared
fifteen while the registry knew nine. A screen offering all fifteen would have had to name those
six itself, which is the duplication this section exists to rule out. They now come from the
baseline's `secretKeys`, and `every_slot_upstream_had_is_declared_here` asserts the two agree.

Both languages read that one file:

- **Rust** — `crates/provider-registry` embeds it with `include_str!` and parses it into typed
  structs, so a shape mismatch is a test failure rather than a runtime surprise.
- **TypeScript** — `tools/integration-audit/generate-ts-types.mjs` emits
  `apps/desktop/src/generated/providers.ts`: literal-union id types, interfaces, and the data.
  An invalid provider id is a compile error.

Three CI checks keep them from drifting: the registry must be current against the baseline, the
generated TypeScript must be current against the registry, and the parity gate must still pass.

This matters because upstream duplicates its provider list across four places —
`secretKeys.js`, the `BYOK_KEY_BRIDGES` array inlined in `preload.js` (sandboxing prevents it
requiring the module), `PROVIDER_REGISTRY`, and `CLOUD_CHAT_PROVIDERS` — and keeps them in sync
with a test. That was not merely untidy: Berget fell through `CLOUD_CHAT_PROVIDERS` and got
silently classified as a *local* model, which is the bug the BYOK commit had to fix.

### One normalisation applied on the way through

Upstream expresses the transcription upload cap as a magic `sizeCapBytes: null` special case for
Berget inside routing code, while OpenAI and Groq are capped at 25 MiB elsewhere. Every provider
now declares an explicit `maxUploadBytes`, with `null` meaning genuinely uncapped. Same
behaviour, no special case, and a test asserts each provider's value.

## Provider connection tests

`provider-probe` is a port of upstream's `scripts/verify-byok.mjs`, and it is what
makes "never show a provider as connected without a real connection test" a checkable
property rather than a promise. Three probes per provider — catalogue, chat, voice —
and four rules worth restating:

- **A 2xx is not a pass.** `200 OK` with an empty completion, a non-JSON body, or a
  missing `text` field is a failure. This is precisely how an integration comes to be
  displayed as working while doing nothing.
- **A tone cannot verify recognition.** A 440 Hz sine transcribes to `""` everywhere, so
  a tone-based pass proves endpoint, credential, and model id and nothing more. The
  report says which audio it used; the weaker claim is stated, not implied.
- **A run that probed nothing is not a pass.** `is_connected` is false when every probe
  was skipped for want of a credential.
- **The catalogue probe compares the live model list against the ids we pinned**, so a
  provider retiring a model is caught here rather than in a user's dictation.

Two upstream behaviours are deliberately dropped: its hardcoded provider list (ours comes
from the registry, so an unknown id is an error rather than a probe of OpenAI), and its
`gate: false` flag that downgraded some failures to warnings. `ProbeOutcome` has no
warning state.

## Network policy

`network-policy` builds the application's outbound `reqwest::Client`. `clippy.toml` makes reqwest's
client constructors a Clippy error anywhere else, apart from marked exceptions; building one
through `Default` is not caught (`NETWORK_BOUNDARY.md`, "How it is enforced"). Constructing a request
requires a `RequestPurpose`, so a call site that cannot name its purpose does not compile. See
`NETWORK_BOUNDARY.md`.

## Key interfaces

### Dictation pipeline

The first vertical slice. Each arrow is a crate boundary, so each stage is testable alone:

```text
platform::shortcut → audio-core::MicStream → audio-core::Vad
  → transcription-core::resolve_route → Executor{Local|HttpBatch|Streaming}
  → reasoning-core::cleanup (optional) → platform::TextInserter
  → notes-core::history
```

`resolve_route` is a direct port of upstream's `transcriptionRoute.ts`: pure, secret-free, and
returning a route whose `auth.key_ref` is a *slot name*. Only `security::Credentials` can turn a
slot into a secret, and only `network-policy` can send it. Two consequences worth stating: no test
needs a real credential, and a secret cannot reach a log line by accident.

### Meeting providers

```rust
#[async_trait]
pub trait MeetingTranscriptionProvider {
    async fn connect(&mut self, config: MeetingProviderConfig) -> Result<()>;
    async fn send_audio(&mut self, chunk: AudioChunk) -> Result<()>;
    async fn pause(&mut self) -> Result<()>;
    async fn resume(&mut self) -> Result<()>;
    async fn finish(&mut self) -> Result<MeetingTranscript>;
    async fn cancel(&mut self) -> Result<()>;
    fn capabilities(&self) -> MeetingProviderCapabilities;
}
```

`MeetingProviderCapabilities` must describe what each provider *actually* does, not a uniform
shape. Keyterms, for instance:

```rust
enum KeytermSupport {
    Unsupported,
    Supported { max: Option<usize>, wire: WireShape },
}
```

because AssemblyAI caps at 100 terms, Deepgram uses repeated query parameters, and
OpenAI Realtime has no keyterm support in this client. Corti meeting transcription is
unavailable pending an opt-in workflow for provider-stored interactions. The capability model also
carries `audio_leaves_device`, `session_limit` (OpenAI: 60 minutes), `token_rotation` (Deepgram
only), `sample_rates`, `max_audio_bytes`, `speaker_labels`, `partials`, `finals`,
`language_detection`, `reconnect`, and `batch_fallback`.

The provider allowlist stays *derived* from the client registry, as upstream does deliberately: a
provider that is permitted but has no client must be a compile error, never a silent fall-through
to OpenAI.

### Overlay diagnostics

Capture exclusion returns evidence, never a boolean:

```rust
enum CaptureExclusion {
    Active { verified_by: Evidence },
    Unsupported { reason: String },
    Failed { error: String },
    Unknown { reason: String },
}
```

No code path may report `Active` by assumption. That is the specific defect found in Pluely,
and `PLATFORM_SUPPORT.md` is where the result surfaces.

## Meeting providers, and what is not built

`meeting-core` holds the contract — the trait, the capability model, and the allowlist derived
from it — and none of the five WebSocket clients. That is a deliberate stopping point: each client
needs real credentials against a live service to verify, and one that compiles without ever
having connected is worth very little. `is_allowed` returns true only for a provider with a
client, so the gap is visible in the type rather than described in a document.

## Storage

SQLite via `sqlx`, owned entirely by the `storage` crate.

Upstream has **no versioned migration runner** — the schema is rebuilt idempotently on every boot
from roughly 70 `ALTER TABLE`/catch-duplicate-column blocks, and `pragma user_version` is used
only as a one-time data-seed sentinel. The on-disk schema version is therefore unknowable from
the database itself.

We do not reproduce that. Instead:

1. **Flatten.** `0001_initial.sql` describes the final post-ALTER shape of the tables we keep.
   There is no reason to replay 70 incremental migrations for a schema no KnegisWhisper user has
   ever had.
2. **Version properly from day one.** `sqlx::migrate!` with a `_migrations` table. Every later
   change is a numbered file. No `IF NOT EXISTS` schema-drift patching, ever.
3. **Import rather than migrate.** An OpenWhispr database is a *foreign* database, so it gets a
   one-way importer: open a second read-only connection pool, introspect with `pragma table_info`
   (the source column set is unknowable up front), copy what we keep, and drop every cloud/sync
   column. Triggers fill the FTS index as notes are inserted. The import changes none of the
   source's notes or settings; SQLite may update its transient `-shm` wal-index while reading a
   WAL database. The target can be deleted to try again.
4. **Relocate secrets during import.** Upstream stores calendar refresh tokens in plaintext
   SQLite columns. The importer moves them into the OS credential store and leaves only a key
   reference behind. Google Calendar and Outlook resolve an Advanced custom client before the
   app-owned compile-time client, otherwise Missing. Grants are bound to their issuing client;
   unbound/imported grants require reconnecting. Google expanded `events.list` and Outlook Graph
   v1.0 `calendarView` fetch snapshots over [now - 24 hours, now + 30 days). Each calendar commits
   atomically with overlap pruning; failed pages keep its cache. A snapshot-version gate hides
   old caches until their first new sync purges them. Local Upcoming and candidate readers use
   that gate without network I/O. Meetings-open sync is throttled to once per 5 minutes per
   provider, alongside Sync now; never launch, focus or timer. Meetings Upcoming/event picker
   and the recording-event sidecar link are built and fixture-tested. Calendars need no database migration;
   new persisted serde fields default on read. Real accounts remain unverified; see
   [the provider runbook](CALENDAR_PROVIDER_SETUP.md).

Dropped on import because they exist only to serve OpenWhispr Cloud: the `spaces`,
`pending_vector_purges`, and `optimistic_folder_delete_rows` tables, and every `cloud_id`,
`sync_status`, `deleted_at`, `client_*_id`, `left_team`, `updated_by_user_id`, `cloud_updated_at`,
`owner_user_id`, `is_shared`, and `share_token` column, plus the triggers that populate them.
That removes roughly a third of the schema surface.

Two upstream designs to keep: the **FTS5 external-content** table mirroring `notes` through three
triggers, and the **ASCII-safe cache path fallback** — relocating the model cache and the audio
scratch directory when the user data path contains a non-ASCII character, because the native
whisper and parakeet binaries cannot open a file under such a path.

The fallback is kept; the *rule* was narrowed on 2026-08-31 after being measured for the first
time. Upstream's version also rejected spaces and also applied to the binaries' own directory, and
neither of those is real. See `kw_storage::paths` and `PLATFORM_SUPPORT.md`.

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

Detailed in `SECURITY.md`. In summary: strict CSP, least-privilege capabilities, typed command
payloads, secrets in the OS credential store, loopback-only listeners with constant-time token
comparison, and no logging of credentials, tokens, clipboard contents, raw audio, or full
transcripts.
