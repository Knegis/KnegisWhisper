# Desktop reliability and maintenance checks, 21 December 2026

Local Windows x64 working tree on `dev`, based on `04b97805237629f7dc0e17fe007f5b26be4575a9`.
The 127 changed files, excluding this report, have manifest SHA-256
`95e70a5b331d94749992bec0e4eef67046585fc300b4c7007eb9195446bd6097`. The UTF-8 manifest lists the LF-normalized SHA-256
of each file, two spaces, its repository-relative path and LF, in path order.
The code was tested with Rust 1.99.0 and Node 22.20.0. No release artifact
was evaluated. The [dependency advisory check](#dependency-advisories) failed on existing Rust advisories.

## What changed

**Batch 1.** Installations keep a rollback copy until the new sidecar is live
(KNEG-639). A [verified SQLite backup](../DATABASE_UPGRADES.md#automatic-backups)
precedes pending migrations. Recording and recovery wait for WAV synchronization.
The meeting indicator stays available during movement and explicit minimization
(KNEG-699, KNEG-698). A failed Dictation read leaves independent controls
available and successful retries clear stale read errors. Trace logging filters
WebSocket handshake details. Whisper health polling avoids model hashing.
Local summaries reuse an uncontended model across chunks. A failed job-status
read no longer implies cancellation. Migration 0029 skips unnecessary transcript
extraction during note edits and skips index writes on metadata-only changes.

**Batch 2.** [The command map](../../apps/desktop/src/generated/commands.ts)
covers 214 registered commands, their arguments and their reply types. All
wrappers and development handlers typecheck against it (KNEG-617). The unused
`dictation_set_route` registration is gone. [Note recovery](../ARCHITECTURE.md#recovering-a-note-operation)
uses stable error codes. Calendar storage failures record a safe operation and
cause category (KNEG-612, KNEG-615, KNEG-665). Mounted React tests exercise
the hooks and controls (KNEG-607). Job workers and native servers share queue,
lifecycle and process helpers while retaining their individual policies.
The network constructor audit, unsafe-block lint, toolchain pin and local
advisory checks cover KNEG-642, KNEG-618 and KNEG-627. Platform documentation
and the dependency list in NOTICE were corrected. Font files and credits
were left unchanged.

## Reproduction and limits

Counts below overlap between Rust runs. Explicit native and timing cases
are excluded from the default counts.

| Local command or fixture | Result |
| --- | --- |
| `cargo test --locked --workspace --no-fail-fast` | 2,738 passed, 37 ignored |
| `cargo test --locked -p knegiswhisper --lib --bin knegiswhisper-uninstall --features tauri-test,windows-uninstall --no-fail-fast` | 809 passed, 34 ignored |
| `cargo fmt --all --check` and `cargo clippy --locked --workspace --all-targets --features tauri-test,windows-uninstall -- -D warnings` | Passed |
| `npm --prefix apps/desktop test` | 743 logic tests and 11 mounted React tests passed, including typecheck and generated command verification |
| `npm --prefix apps/desktop run lint:hooks` and `npm --prefix apps/desktop run build` | Passed |
| `node tools/release/contracts.mjs` and `python tools/licenses/generate.py --check` | Passed. Four contract suites ran 250 tests in total, alongside the source checks |
| `node tools/visual-check/run-all.mjs --out target/visual-check/batches-dev-17 --timeout 900` | All 61 workflows passed in one run |

The first browser pass had six failures. Reruns covered the microphone,
speaker-label text, calendar layout, partial Dictation loading, transcript
column and topic regeneration. The column needed more than the original
210-second timeout. Topic regeneration now sends the required revision and
retry flag. The screen sweep records reachable pages without judging appearance.
The expanded `--only meetings-calendar` run subsequently passed all 81
assertions. In three passes at the 392 × 280 panel minimum, Shift+Tab
moved focus from Stop to Minimize and Enter sent one minimize command
for the current document and session. No Stop command was sent.

The database matrix reopened a clean profile and schemas 0001–0029 twice.
The storage tests restored schema 0014 with a committed WAL entry, checked
the published file's permissions and blocked migration on a damaged duplicate.
An initial Windows test reproduced excess inherited permissions. The app now
restricts and verifies the empty file before writing private pages. Other tests
inject a failed WAV sync, interrupt a sidecar swap and run a test executable
in the installation directory through an attempted replacement.

**Windows integration.** Run each named case individually with `--ignored --exact` on the desktop test binary built with `tauri-test,windows-uninstall`
and a disposable WebView2 profile. All five cases passed
using synthetic inputs, including a loopback summary provider.

```text
summary_native_test::summary_setup_generation_failure_and_cancel_cross_native_ipc
recording_state_native_test::recording_deletion_retry_crosses_native_ipc_after_reopening_the_database
meeting::native_recovery_test::recovered_provider_and_lightweight_notes_cross_native_ipc
window_ipc_native_test::window_ipc_native_commands_private_events_and_playback
meeting::runtime_harness::native_panel::movement_and_minimize_preserve_the_recording
```

The [native panel case](../../apps/desktop/src-tauri/src/meeting/runtime_harness/native_panel.rs)
uses a real window and IPC with a scripted page, recorder inputs and provider.
The old path stopped capture during 120 consecutive position changes across
watchdog checks. The final path restored the header, kept the same meeting
through two minimize cycles and a page reload, and saved the expected notes
and sample sequence. A separate injected provider exit kept the panel minimized.
A subsequent recorder failure cleared the recording title and restored the panel.
The expanded native case passed four consecutive runs. The test drives
window positions from the harness without taking control of the physical mouse.

The native Whisper cases `native_concurrent_recovery_transcribes_after_process_loss`
and `native_a_meeting_model_replaces_dictations_and_gives_it_back` passed using
copies of the installed Whisper binary, checksum-verified Base and Tiny models
and repository fixture speech. The binary had no matching installation record
available for this test. Two callers shared a replacement after process loss.
A meeting's loan returned the original model once dictation finished.

The accelerated `meeting::runtime_harness::sustained::sustained_workflows`
case checked 115,200,000 mixed samples over two simulated hours, 240 background
summaries, 120 meeting cycles and exit recovery with zero audio gaps.
It ran with `KW_SOAK_SECONDS=7200` and `KW_SOAK_REALTIME=0`. The 60-second
stop benchmark also verified a saved recording and reopened the note.

These checks do not establish physical microphone capture, the appearance
of a grouped or hidden OS taskbar, manual pointer dragging, power-loss
recovery, macOS or Linux behavior, or installed-build acceptance.

## Measurements

| Comparison | Before | After |
| --- | ---: | ---: |
| Three stopped-server status checks with one synthetic 16 MiB Whisper model | 35.43 ms | 1.4 µs |
| Three chunk boundaries with Qwen2.5 1.5B Q5 on the local Windows server | 3 starts, 3.60 s | 1 start, 1.22 s |
| Save note text with an unchanged 1,800-segment transcript | 5.066 ms | 3.851 ms |
| Search the same synthetic note | 20.401 ms | 20.124 ms |

`local_model::tests::health_poll_timings` reports only backend work. The
table gives the middle of three runs. Explicit model status and installation
still check the file. `summaries::native_summary_chunk_startup` compares
releasing the model after every step with reusing it. It measures acquisition
and restoration only. A separate local cleanup request completed with a
synthetic prompt. Both cases use a disposable copy of the model and server. CPU contention substantially affected absolute timings
in a run during linking, while the startup counts stayed the same.

`cargo test --locked -p kw-notes-core --test upgrades long_transcript_timings -- --ignored --nocapture`
compares schemas 0028 and 0029. The table gives the middle of three runs of
15 samples each. Editing transcript content still rebuilds the projection.
Full-text search still tokenizes combined fields and inspects matching rows.
The small difference in the one-hit search test does not show a general improvement.

## Review findings and disposition

Seven read-only Claude Fable 5.2 reviews used working-tree snapshots against
the base above. They covered two sections per batch, the combined change and
two follow-ups. Line numbers identify the reviewed snapshots. Later edits
moved some lines. Reviewers examined selected files. The test results above come
from local runs. The consolidated snapshot excluded the npm lockfile diff
and the unrelated local design and planning directories.
The table groups related findings and records the local follow-up.

| Severity | Snapshot location | Impact and disposition |
| --- | --- | --- |
| P1 | `apps/desktop/src-tauri/src/summaries.rs:550` | Invalidated work could stay in processing. A generation-guarded failure now settles the row and a regression test retries it without restarting. |
| P2 | `summaries.rs:590,797` | Temporary contention could fail jobs or block dictation for the entire summary. Guarded operations retry on contention, and model reuse yields between chunks to a waiting request. Provider calls are never automatically replayed. |
| P2 | `crates/storage/src/backup.rs:23` | Repeated failures could accumulate identical snapshots. Reuse now requires matching verified contents and permissions. |
| P2 | `apps/desktop/src-tauri/src/meeting/indicator.rs:148,276,362` | A second minimize or a move during a paint could interrupt recording. Session-scoped authorization and header checks at both ends of a paint address these cases. The native check verifies window state and title. Taskbar visibility still depends on the OS. |
| P2 | `apps/desktop/src/lib/useRefresh.ts:78` and `views/Dictation.tsx:352` | A successful read could hide a failed write or lose prior speech settings. Read and action errors are separate. The last coherent settings remain read-only during a partial failure. |
| P2 | `crates/notes-core/src/recording_state.rs:130` and `note_error.rs:44` | A failed read after deletion could invite replay and storage diagnostics could disappear. The result now requests read-back and preserves a safe diagnostic category. |
| P2 | `apps/desktop/package.json:12` and `tools/command-audit/generate.mjs:44` | Stale commands or hand-written payloads could pass. Desktop tests now run generation checks and TypeScript. Four in-memory changes to command names, arguments, fixture fields and replies each failed compilation as expected. |
| P2 | `tools/command-audit/network.mjs:16` | Method references could escape the scan. The rule covers explicit and qualified defaults, including references. Its [limits](../NETWORK_BOUNDARY.md#how-it-is-enforced) include type inference and cross-file aliases. |
| P3 | `crates/sidecar/src/install.rs:198,409,503,576` and `local_model.rs:1269` | Concurrent updates, interrupted promotion and partial cleanup could leave ambiguous state. A lock, startup recovery and retiring whole directories before cleanup separate these outcomes. Documentation now describes the stopped-process swap. |
| P3 | `meeting/indicator.rs:170,310`, `components/MeetingPanel.tsx:145` and `styles.css:1976` | Acknowledgments and reloads could leave incorrect taskbar state. Reload revokes the old grant. Failures are visible beside the accessible control, which has explicit spacing. |
| P3 | `views/Dictation.tsx:203,377` and `lib/devFixtures.ts:3095` | Unavailable values could look authoritative. The UI distinguishes missing reads, retains applicable languages and the fixture reports structured refusals. |
| P3 | `crates/notes-core/src/note_error.rs:9`, `summary.rs:187,1261` and `lib/ipc.ts:1174` | Read and write semantics, Trash advice and test comments were separated. Read wrappers preserve read failure information. |
| P3 | `tools/command-audit/generate.mjs:43,85`, `clippy.toml:7`, `apps/desktop/tests/react.test.mjs:52` and `NOTICE:41` | Fixed numeric mapping and literal wrapper coverage. The polling test advances a timer. Updated lint guidance and preserved existing provenance while correcting the crate list. |

**Scope and disputed findings.** The review of `crates/storage/src/lib.rs:212`
lacked the backup module. A later review included it and verified the intended
ordering by inspection. Blocking on a failed backup is deliberate for pending
upgrades. The observation about `0029_notes_index.sql:4` applies to changed
transcripts. The optimization targets edits to the surrounding note. The
`Client` name check in `network.mjs:10` deliberately errs on the side of
flagging unrelated types with that name. The high threshold for npm in
`tools/release/advisories.mjs:11` is explicit. Lower severities remain visible.
No review constitutes release acceptance.

## Dependency advisories

Later the same day 23 of the 25 Rust findings were resolved by upgrades and two
were recorded in `.cargo/audit.toml` (KNEG-627; see the
[engineering log](../ENGINEERING_LOG.md)). What follows is the state this batch
was measured in.

`node tools/release/advisories.mjs` returned exit 1. Cargo reported 25
advisories across 11 locked crates, plus 13 unmaintained, 3 unsound and
6 yanked warnings. The production npm audit reported four low-severity
entries through KaTeX, `GHSA-238p-pmpm-9mq7`, below its high threshold.
The suggested forced downgrade of the editor was not applied.

The Windows column matches the package and version against
`cargo tree --locked --offline --target x86_64-pc-windows-msvc -e normal -p knegiswhisper`.
Nineteen advisories match that dependency graph. This inventory does not
establish which code paths the published binary exercises. Resolve or
document each finding under the [release checklist](../RELEASE_CHECKLIST.md#check-the-dependency-lockfiles)
before publication. No advisory was suppressed.

| Locked crate | Windows graph | Cargo audit IDs |
| --- | --- | --- |
| `cookie 0.18.2` | Yes | RUSTSEC-2026-0594 |
| `libsqlite3-sys 0.30.1` | Yes | RUSTSEC-2026-0459 |
| `quinn-proto 0.11.17` | No | RUSTSEC-2026-0338, RUSTSEC-2026-0340, RUSTSEC-2026-0343, RUSTSEC-2026-0523, RUSTSEC-2026-0524 |
| `quinn-udp 0.5.15` | No | RUSTSEC-2026-0538 |
| `rsa 0.9.10` | Yes | RUSTSEC-2023-0071 |
| `rustls 0.23.43` | Yes | RUSTSEC-2026-0285, RUSTSEC-2026-0346, RUSTSEC-2026-0348, RUSTSEC-2026-0349 |
| `rustls-webpki 0.103.15` | Yes | RUSTSEC-2026-0382 |
| `serde_json 1.0.151` | Yes | RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659 |
| `url 2.5.8` | Yes | RUSTSEC-2026-0592 |
| `webpki-roots 1.0.9` | Yes | RUSTSEC-2026-0381 |
| `zip 2.4.2` | Yes | RUSTSEC-2026-0367, RUSTSEC-2026-0368, RUSTSEC-2026-0369, RUSTSEC-2026-0429, RUSTSEC-2026-0545, RUSTSEC-2026-0548 |
