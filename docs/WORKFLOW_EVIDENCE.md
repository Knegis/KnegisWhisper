# Critical workflow evidence

See the [Windows candidate results](evidence/2026-12-19-release.md) for
the 18–19 December rehearsal, issue list, installer hashes, measured
outcomes and checks that still need independent verification.

KNEG-660 covers the UX and engineering roadmaps. This inventory starts from 7d56697.
Each row names the observable end condition, the copy available after a fault and
the way to challenge the implementation. A passing test that reproduces a known
bad outcome is a baseline, never a successful delivery result.

| Issue | Operation and success signal | Copy or boundary on failure | Exercise and reopen check |
|---|---|---|---|
| KNEG-648, KNEG-697 | Dictation reaches the focused editor once | A saved history row if enabled and committed, otherwise temporary recovery until dismissal or process exit | Reject paste with history enabled, disabled and failed. Reopen to check history. Test snips and copied files in external Windows apps. |
| KNEG-652 | Both capture devices stop before confirmation | The WAV and a session-bound draft while postprocessing continues | Hold a note write and race Stop with Quit. Check device release and listen for post-confirmation markers in the saved file. |
| KNEG-645 | Final text or labeled fallback is visible | Retained speech and the provisional row | Complete with whitespace, disconnect the recognizer and reopen the same note. Include a truly silent meeting. |
| KNEG-663, KNEG-649 | One recording belongs to one note | The provisional claim remains authoritative | Race attachment and recovery on independent connections. Reopen twice and count rows. |
| KNEG-647 | Purged audio cannot reappear | On failure the claim permits retry. SQL rollback cannot restore removed files. | Lock a companion, empty Trash, release and retry. Check all files, claims and scan results. |
| KNEG-646, KNEG-664 | Saved refers to the current editor revision | A newer draft survives conflicts and delayed replies | Hold Cancel, edit, release, save, reopen. Also undo before debounce and lose a reply after commit. |
| KNEG-666, KNEG-658 | Imports and background jobs reach a single result | Retained source or explicit re-selection after restart | Interrupt before and after commit and repeat recovery. Do not retry a deleted item or repeat provider consent implicitly. |
| KNEG-655 | Share package contains the selected material only | Original notes remain local | Reimport all presets and inspect excluded personal notes and recordings using synthetic sentinel data. |
| KNEG-696 | Language correction preserves timestamps and typed notes | Original transcript and retained audio until acceptance | Change language at a known audio boundary, fail the pass, repeat and reopen. |
| KNEG-657, KNEG-659 | Search, recent items and recap open the right note | Stored note and source recording when retained | Search after rename, follow evidence to playback, trash, restore and reopen. |
| KNEG-678 | Supported upgrades preserve all relationships | Documented backup or transactional rollback | Interrupt an upgrade on a temporary fixture. Compare identifiers, playback references, Trash and pending work. |

## Repeatable workflow inventory (KNEG-674 through KNEG-676)

Run `node tools/ci/workflows.mjs --layer rust` from the repository root.
Add `--offline` to use a populated Cargo cache. Run
`node tools/ci/workflows.mjs --layer browser` with the desktop dependencies
installed and Edge available. Append `--only edit`, for example, to either
command for one workflow. Use `--layer all` for both.

The [inventory](../tools/ci/workflows.json) names the individual tests and
identifies scripted dependencies for each workflow. Browser checks use
the real React UI with synthetic Tauri responses and isolated profiles.
Rust tests cross application, storage, media or IPC boundaries using
temporary files and databases. The Windows clipboard test uses an isolated
window station and a second process with a hidden Windows edit control.
The receiver uses WM_PASTE instead of global keyboard input. The system
assigns the station name through [CreateWindowStationW](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-createwindowstationw)
and the child checks the station is noninteractive. File-lock and clipboard
tests are explicitly marked as Windows-only on other systems.

| Filter | Workflow | Rust checks on Windows | Browser checks |
|---|---|---:|---:|
| `setup` | First local dictation | 2 | 1 |
| `paste` | Dictation and screenshot recovery | 5 | 1 |
| `meeting` | Meeting Stop and Quit | 5 | 2 |
| `recovery` | Interrupted recording and live text | 5 | 1 |
| `edit` | Edit, search, restore and permanent deletion | 4 | 6 |
| `import` | File import and playback | 5 | 1 |
| `sharing` | Snapshot and import | 5 | 1 |
| `ownership` | Attachment, Trash and discard | 9 | 2 |
| `language` | Live language and saved correction | 7 | 2 |
| `activity` | Consent, background work and results | 7 | 5 |
| `upgrade` | Upgrade and rollback | 2 | — |

The table lists expected counts. Use the timestamped
`target/ci-evidence/workflows/*/results.json` for observed results by
workflow, including the revision, build cleanliness, platform, invocations,
omissions and first-attempt status. Retain the browser subdirectory with
the report. Pending, missing, ignored and failed rows need investigation.
A filtered run or a dirty build cannot serve as full release evidence.

On the initial December 18 development run, the Rust inventory passed
56/56. Edge passed 21/22. The live language check waited for a transient
pending label after the fixture had already confirmed English at seven
seconds. The fixture now holds each acknowledgement until the test has
checked both controls, and releases a late one explicitly after Stop.
The targeted language and correction rerun passed both checks. Preserve
both attempts and rerun the full inventory for any release candidate.

The edit test invokes production commands over a mock webview, drops both
successful replies and sends stale edits. A new SQLite connection must see
the committed versions, search the new title and body, hide Trash, restore
the summary and then find no note after permanent deletion. The meeting
race runs Quit before Stop with a held flush. Two independent database
pools compete for recovery, one recognizer runs and a third pool must see
one note and recording. The reverse order holds the notes writer while
Stop releases both devices, then calls Quit.

Physical devices, shortcut delivery to another app, live provider accounts,
the actual installer and first-time user observations are separate checks.
The browser suite has no migration test. The Rust suite runs the migration
matrix against historical databases.

## Editor acknowledgements

Only the latest edit may settle the save indicator. The title, personal notes
and summary share one status line. The live meeting panel has a session-bound
draft and a separate backup. An in-flight save, a newer queued patch, a
failed write or a paused dirty editor must never announce Saved.

The `notes_update`, `note_summary_update` and `note_recording_attach_from_dialog`
commands return structured `WriteError` failures with an opaque reference.
No note text is needed for the diagnostic. Older, plain-text clients are
handled only at the compatibility boundary in `lib/writeError.ts`.

| Code | What survived | Recovery |
|---|---|---|
| conflict | Stored revision and local draft | Review either version. Replacing it requires a specific action and a new guarded write. |
| missing | Local draft only | Copy before leaving. Never recreate the note implicitly. |
| trashed | Stored note in Trash and local draft | Restore, then save explicitly. |
| rejected | Previous commit and draft | Correct the input or storage problem before retrying. |
| unknown-commit | Draft and possibly the attempted write | Read back first. Settle a matching commit, guard an unchanged baseline, or show the conflict. |

Use the Edge checks `summary-undo`, `note-draft-navigation` and
`note-changed-elsewhere` with the Rust summary transaction tests. The
delayed Cancel regression originally left revision 1 unchanged even though
the editor still displayed new text. Both delayed action checks now require
revision 2 and the exact new Markdown after flushing.

## Capture shutdown

The recorder receives Finish before any sidecar, window or provider wait.
The panel stages edits against the recording identity and sends its last edit
on Stop. Main-window Stop and Quit use the latest staged revision. Recorder
confirmation follows both device drops. A sound output that doesn't close
within a second is left to its own thread, silent. If the reply is late the UI
warns that capture may still be active and keeps ownership until release.

The runtime harness holds the notes writer past a successful SQLite save,
races redundant Stop and exit, loses the recorder reply after a provider
failure and reopens the pending note. The browser checks are
`meeting-discard`, `meeting-window-save` and `meeting-take-notes` in
`tools/visual-check/run-all.mjs`. They use synthetic inputs. These tests
cannot establish physical hardware release or detect acoustic leakage.
An edit with neither a committed note nor a sidecar is available to copy
in the main window until dismissal or process exit.

## Restart and recovery

The following checks use closed and reopened temporary SQLite profiles with
synthetic files. Each check boots twice to catch repeat work. A database reopen
tests application interruption. Abrupt hardware failure and the installed
Windows upgrade still need separate testing.

| Interruption | What a restart should show | Automated check |
|---|---|---|
| Before or after paste | History on retains one text entry. An unconfirmed entry advises checking the destination. Never inject again. History off writes nothing. Clearing history takes precedence over late completion. | Desktop `interrupted_input_reopens_once_only_when_history_is_enabled` |
| Before or after provisional completion | The same note, edits, Trash state and live or final text. Keep the pending claim or the published attachment. | `restart::finalization_preserves_edits_and_trash_without_replaying_a_completed_claim` |
| Before, during or after Discard commit, after unlink, after purge | Resume only the marked operation. Unique receipts protect the saved note even if the request replays after purge. Malformed requests stay quarantined. | Desktop `meeting::discard::tests` |
| Before copy, during copy, aborted job commit, published import | Interrupted jobs need a fresh input selection. Only a reserved, unclaimed private copy can be cleaned. The chosen source and unrelated WAVs survive. | `restart::import_recovery_keeps_only_published_copies_and_never_touches_other_files` |
| Interrupted or completed speaker analysis and summaries | Never publish a stale reply. Display the interrupted job or the latest completed or edited result, with a single job per note. | `restart::interrupted_speaker_pass_never_replaces_the_transcript_or_runs_twice` and `restart::recovery_keeps_the_last_generated_or_edited_summary_and_rejects_late_replies` |

Failed paste without a committed history entry and typed notes without a
durable sidecar or note are copyable in memory until dismissal or process exit.
A dictation whose transcription failed keeps its recording in memory the same
way, for another try, until it is transcribed, discarded or the process exits.
Changes still in a renderer when it terminates cannot be recovered from SQLite.
No recovery path pastes, restarts a failed provider call or re-enables retention
on its own.

```powershell
cargo test --profile ci -p kw-notes-core --test restart
cargo test --profile ci -p knegiswhisper --lib --features tauri-test interrupted_input
cargo test --profile ci -p knegiswhisper --lib --features tauri-test meeting::discard
```

## Start, indication and Stop

The headless `kw-meeting-core::session` state machine owns the current
generation. The desktop startup task keeps the reservation even if the
caller disconnects. A device thread prepares inputs and a WAV. Activation
needs a current API grant when applicable, the recovery plan on disk, a
visible on-screen native header, and the meeting document's reply after two
animation frames. Reloading invalidates that document's challenges.

The two-second permission on both audio callbacks cannot be renewed once
expired. An unanswered heartbeat gets one bounded attempt to show the
window again. If renewal fails, Stop keeps the recording and reports why.
Native Close is suppressed while the panel is needed. The test clock and
disposable devices establish the callback and lifecycle rules. An external
camera and a device witness are still needed to compare first physical
activation with first visible paint, and to measure actual hardware release.

| Step | Time limit and outcome |
|---|---|
| Build and connect | 15 seconds each. The loopback option probe has a five-second limit and owns its child process. |
| Indicator and devices | Five seconds for each presentation check, ten to prepare devices and three to start them. Failed starts retain the slot until the thread exits. |
| Stop | Disable callbacks and request close first. Wait up to 450 ms for a final in-memory edit. Warn after three seconds without device release. A ten-second writer timeout returns control while the task retains ownership. |
| Exit | Refuse new starts, disable admission, keep the WAV, wait up to eight seconds for meeting cleanup. Never initiate a new whole-recording pass. |

Use the `runtime_harness` tests for delayed preparation, revoked API access,
failed devices, a dropped caller and an unresponsive panel. The
`meeting-window-save` browser check covers stale and hidden acknowledgements,
including the order of the draft handoff. The panel test uses a mock IPC
transport. It cannot certify native visibility or driver timing.

## Bounded live audio

The desktop writes to the mixer and WAV first. `kw_meeting_core::feed` owns
the live handoff, including the block a provider is processing. The first
eight one-second, two-source ticks reached 1,024,000 bytes. After eight
more ticks with the first send withheld, the peak stayed at 1,024,000.
The previous harness observed 2,048,000 bytes at that point. Short ticks
also have a 64-slot queue limit. Scratch peaked at 32,000 bytes for the
16 kHz fixture and 288,000 for 48 kHz resampling and encoding. These
figures exclude device buffers, the file mixer and provider-owned memory.

Only the windowed model can resume at a known sample. In the runtime
fixture it resumes both sources at 16 seconds and reports a single gap.
A socket cannot safely map later samples to the saved file, so an overflow
interrupts even a stalled send and ends captions for the session. A failed
file write invalidates seek positions for either kind of provider. The
recorder tracks unwritten audio independently.

Run `cargo test --profile ci -p kw-meeting-core --test live_feed` and the
runtime harness below. Virtual time checks a 15-second stalled call and
a shared 5-second Stop drain. Final processing gets 10 seconds by default,
30 for the two local tails and 65 for local streaming. A 12-second final
utterance succeeds in the latter fixture. These are policy bounds under
synthetic load. Real model and device performance still needs measurement.

## Independent review checkpoints

The review used selected source and tests at frozen commits. It did not
exercise a desktop or a user's clipboard. Each item below was rechecked
against the calling code and tested locally.

| Snapshot and lead | Change and regression coverage |
|---|---|
| Dictation and Windows insertion after 1a00346 through 006822d | A registered image format outside the safe copy list blocked insertion. The private window station test now keeps both opaque data and DIB bytes untouched, with one simulated direct recipient call. Separate tests check the UTF-16 keyboard events. Windows CI runs the private station test explicitly. Actual target behavior and snipping tools still need native checks. |
| Dictation delivery status at 006822d | Test a rejected confirmation update. Retry the guarded history update only, read back a lost reply and preserve the unconfirmed text. Report safe cause categories. Check unsupported platforms without promising history. |
| Meeting recovery after b64b9ec through 006822d | Exit with a blocked notes backup now uses a provisional row. Recovery must preserve the newer typed edit. Work attached during Trash waits for Restore. Speaker jobs retain deletion intent. A conflicting discard marker is reported even next to healthy recoveries. |
| Deletion at 006822d | Hold a WAL reader open through Discard and keep the marker until checkpoint. Hold each Windows file open without delete sharing and ensure the complete family survives a refused purge. The filesystem cannot roll back a later I/O failure. |
| Editor changes after f1b76a7 through 851c687 | Reproduced two failures in `noteSave.test.ts`. Undo after a rename must not bring back a removed heading. Retry after a failed explicit replacement must check for another external edit. Edge fixture `note-changed-elsewhere` covers the buttons and stored title. |

## Settings and processing

The shared state extraction was compared at 1120 × 690 and 1600 × 980 using
`workflow-focus`. Keyboard order and measured control positions matched. Notes
and Replay were pixel-identical. Meetings varied with the clock, generated
appointment times and the animated tile. `workflow-races` delays reads and
replies across navigation and hidden tabs. Rerun after changing these views.

The privacy gate tests use a temporary profile, disposable credentials and
local or refused requests. They cover a fresh reopen, local or external
speech and text steps, missing credentials, a LAN endpoint, refused
mid-session changes, and manual and automatic summary consent. The
`privacy-settings` browser run uses synthetic input devices. It cannot
establish system microphone access or independent usability results.

```powershell
cargo test --profile ci --locked -p knegiswhisper -p kw-notes-core -p kw-network-policy -p kw-reasoning-core -p kw-transcription-core --lib --features tauri-test
node --test tools/settings-audit/scan.test.mjs
node tools/settings-audit/scan.mjs
node tools/visual-check/run-all.mjs --only privacy-settings,settings-return,chip-menus,shell-title-bar,summary-setup,summary-undo
```

## Meeting runtime baseline

The production runtime harness is adapted from local commits 7b62f49 and
8f54a58 (recording plan T1). It injects a temporary directory, controlled capture,
provider and desktop shell. Lifecycle, storage and recovery use the production
implementation. It does not open a real microphone or validate window paint.

```powershell
cargo test --profile ci -p knegiswhisper --lib --features tauri-test runtime_harness
```

For KNEG-695, `node tools/visual-check/run-all.mjs --only field-edges,search-controls,shell-title-bar,list-panel-focus`
checks both search surfaces in Edge. The original resting ring failed
`search-controls`. Both surfaces now follow adjacent buttons while retaining a
visible keyboard focus indicator. The header's original expansion timing,
search results, Ctrl+K and Notes filtering are covered.

For KNEG-653 run `node tools/visual-check/run-all.mjs --only first-dictation,local-models,ux-review-items`.
The synthetic Swedish setup case checks a 63,657,290-byte consent screen,
an interrupted installation and 55,295,450 bytes on retry. It exercises keyboard
activation, progress, microphone feedback and practice outcomes. The network
policy test `interrupted_speech_download_is_removed_and_can_be_retried` drops
a loopback connection during a real file transfer. The production URL policy
is unchanged. Desktop tests under `local_model::setup` verify consent and
transaction rollback. None of these measures first-time users' insertion time.

### Setup, privacy and sharing review

An independent Claude review of selected source and tests at
`73392b3..d6fea10` raised four findings. No recordings or user profiles
were supplied. Verification and changes are local.

- In `summaries.rs`, the worker could claim a job during a settings write
  and treat lock contention as failure. The processing policy now lets
  background work wait through a privacy transaction and checks the resulting
  policy before sending. A deterministic pending-future test covers this race.
- A meeting used to exclude unrelated configuration writes. The runtime
  harness checks that live capture still pins the privacy limit and permits
  independent dictation and summary edits. Changing Local only during ongoing
  processing is deliberately refused and the UI explains how to proceed.
- The sharing preview counted 13 bytes in each field of the new Unicode
  whitespace fixture. The corrected preview and transactional recheck agree
  that the note has no eligible content.
- The proposed keyboard fault did not reproduce. The existing tile
  `onFocus` updates the roving tab stop. The Edge `privacy-settings` check
  now verifies the tab stop and re-entry following the Advanced jump.

## Activity (KNEG-658, KNEG-700)

- `cargo test --profile ci --locked -p kw-notes-core --test activity --test upgrades`
  exercises file-backed interruption and two reopens with interrupted
  summaries, provisional meetings, downloads and imports. Competing retries
  claim one successor. A deleted success cannot be retried through its parent.
- Desktop `activity::tests` covers an aborted installation and a fresh retry
  of the same model. Downloads keep byte counters per active file in memory.
  Receipt rows contain a catalog id, operation id and outcome, never the URL.
  A completed receipt describes the download, not current installation state.
- `node tools/visual-check/run-all.mjs --only home,activity,recognition,search-controls,shell-title-bar`
  uses Edge and synthetic IPC. It exercises keyboard navigation from Home,
  Back and Forward after an import, live status updates, narrow header layout,
  recovery, failed reads, transcript review, import consent and navigation
  during finalisation. Actual screen-reader speech
  and an installed Windows interruption still require release observations.
- Activity opens under Home and lists unfinished work and the most recent 40 saved results
  from the underlying jobs and notes. Opening Activity performs no automatic
  recovery. Retry reuses the relevant setup or review screen. An import
  requires a fresh picker grant, and policy checks still run at execution.

## Correcting a saved meeting (KNEG-696)

The **Re-transcribe** action in Notes uses an installed Whisper model on
this computer. It never uses the original meeting's cloud service. The
review lives outside the searchable note until a person approves replacement.
Approval invalidates old speaker labels, note-specific voice associations
and pending summary work. Saved voice profiles, personal notes and any edited
summary remain. Older summary sources are checked against the new transcript.
A previous delete-after-transcription choice needs explicit confirmation.
If removal fails, Replay keeps the retry.

- `cargo test --profile ci --locked -p kw-notes-core --test correction`
  covers two reopens, competing retries, empty output, cancellation,
  unavailable recordings, changed speaker and transcript edits, personal
  edits, failed commit with rollback, indexed text and stale summary jobs.
- `node tools/visual-check/run-all.mjs --only recognition` uses simulated
  IPC at 720 and 1280 pixels. It includes a lost reply after commit.
- To reproduce the native recognition check on Windows, install a Swedish
  and an English speech voice, FFmpeg and the local Base model with its
  server. Run `tools/ci/meeting-speech.ps1` in Windows PowerShell, then
  `cargo test --profile ci --locked -p knegiswhisper --lib --features tauri-test installed_swedish_correction -- --ignored --nocapture`.
  It uses a fresh loopback port and temporary process records. With the local
  multilingual Base model, the English setting yielded “next month” and the
  Swedish setting yielded “nästa möte blir på fredag” on the same fictional
  recording. The native test checks the recognition result, timing bounds,
  review and explicit replacement. It does not record physical devices.

## Changing the spoken language while recording (KNEG-696)

The language control affects this meeting only. The recorder stamps the next
accepted block after a request. Previously queued blocks retain the old language.
The local recognizer drains both input windows, settles their text, and then
acknowledges the sample where the next language starts. Both finalisation
and restart recovery use those boundaries on the mixed recording. The local
worker checkpoints the model, initial hint, requested switch and confirmed
sample offsets in an atomically replaced `.languages.json` companion.
A failed checkpoint warns without holding either audio input. A switch
unconfirmed at Stop is identified in the outcome and the saved note. These
recordings are kept for correction. No switch leaves automatic engine
selection intact. Legacy local recordings without metadata use automatic
language detection on recovery.

If a final interval fails, or comes back blank over known speech, its earlier
captions survive alongside verified results from the other intervals. The
note marks the affected times and keeps the recording. Explicit replacement
from Notes still requires a successful candidate and approval. The review of
the frozen source and tests at `f12fe33` identified the restart, engine choice,
pending switch and interval cases. It excluded generated bindings and unrelated
UI code. Regressions cover the live checkpoint before exit, recovery in a new
runtime, refused changes, locked companions, bad metadata and partial results.

A first full run timed out waiting for the two-entry checkpoint after a
single audio block. Two interleavings were possible. The reader used by
the test could deny file replacement on Windows, and copying the history
could contend with the recorder's previous try-lock. The request revision is
now atomic, a short sharing conflict retries the synced rename, and the test
observer permits replacement. The exact race in that first run was not
identified. A deterministic test covers each interleaving. The five concurrent
Windows cases passed 25 local repetitions after the change. These repetitions
do not count as separate CI runs.

| Adapter | In-session change | Local evidence |
| --- | --- | --- |
| Windowed multilingual Whisper | Available | Scripted dual-input coverage, native Base recognition below. The other multilingual sizes share the implementation and were not individually benchmarked. |
| Swedish KB Whisper | Unavailable | Swedish specialist, capability guard covered by tests. |
| Local streaming | Unavailable | Fixed active stream. The guard prevents an unverified stream restart. |
| OpenAI Realtime, AssemblyAI and Deepgram | Unavailable | Existing adapters do not implement a gap-free change. Tested the guard for each adapter without network requests or credentials. |

Run the Windows speech fixture setup above and use
`cargo test --profile ci --locked -p knegiswhisper --lib --features tauri-test meeting::correction::tests::installed_ -- --ignored --nocapture --test-threads=1`.
The local Base check switched from Swedish to English and back at 7.550 s and
15.515 s. Both passes included “fredag”, “Monday” and “vecka” in the three
expected ranges of the 22.555 s file. No audio queue gap was counted.
One Swedish phrase was misrecognized. The timing check uses synthetic speech
with quiet tails and makes no accuracy claim for spontaneous conversation.

`node tools/visual-check/run-all.mjs --only live-language,meeting-window-save,recognition`
uses browser fixtures for pending, effective and unsupported languages,
recording retention, switching with unsaved notes and stopping mid-request.
The Rust runtime harness exercises delayed requests, stale sessions and a
refused switch with successful recording and live text fallback. Its two-switch
scenario uses real WAV output from synthetic inputs. It checks all 64,000
samples, device lifetime, the final pass timeline, one copy of each live
phrase on forced failure and the note reloaded by a new runtime. Recheck
physical capture across a spoken word boundary on the installed candidate.

## Meeting recap and immediate edits (KNEG-657, KNEG-651)

The receipt comes from Stop. The recap reads the saved summary, with source
links resolved against the same note and revision. It does not create another
copy to edit. Generated owner and deadline labels require an explicit proposal
from the model and supporting words in a cited sentence. The conservative
English and Swedish cues can omit assignments phrased differently. Review the
linked passage before sharing. Names in the participant list alone never
supply an assignment. A changed transcript invalidates the links.

- Run `cargo test --profile ci --locked -p kw-reasoning-core --lib summary`
  for explicit owners, unassigned tasks, negations, proposals and dates in
  a separate sentence. The browser fixtures use simulated provider results.
- Run `node tools/visual-check/run-all.mjs --only meeting-recap,meeting-recordings,summary-setup,summary-undo,meeting-window-save,note-draft-navigation,note-changed-elsewhere,meeting-take-notes`.
  Fixtures cover missing audio, disabled generation, progress, source
  navigation, a changed source, a failed retry retaining edits, and a
  clipboard stub. Initially an immediate Copy returned the old name even
  though the replacement was visible. The 200 ms delay in the editor callback
  let the action flush an empty save queue. The editor now publishes the
  current document at the end of the input turn. The same test checks that
  Copy receives the exact stored edit and that the recap uses that edit.
- The meeting window and personal-note probes also act immediately after
  typing. Native WebView input, IME composition, physical capture and the
  quality of generated claims still require installed-candidate checks.

## Home (KNEG-659, KNEG-700)

The title bar opens Home without changing the Dictation landing view. Home
shows five recent note summaries and up to three events from connected,
selected calendars. It only reads cached calendars. The Activity link
prioritizes recovery and review over ongoing work, becomes **Recent activity**
when only completed work remains and disappears when the list is empty.
The link omits titles and filenames. Failed status checks offer a retry.
The dashboard honors the saved title preference in Privacy and hides titles
during a meeting, after Stop on the same visit and when privacy is uncertain.
Opening Notes or another page can expose content in a screen share.

- Run `node tools/visual-check/run-all.mjs --only home,privacy-settings,shell-title-bar,activity,search-controls,workflow-focus`.
  The Home test uses keyboard activation to reach the workflows and the
  expected saved note at 720 and 1280 pixels. It also checks the empty,
  offline and disconnected cases and changes privacy during recording.
  The first check at 801 pixels found too little space for search. The
  tighter spacing now continues to 900 pixels and the results list stays
  readable at narrow widths.
- The mock Tauri command test checks typed preferences, malformed stored
  data and dashboard-only access. Browser fixtures do not measure usability.
  Compare time, help and wrong turns for the same recording and reopening
  tasks before considering a different default.

## Sustained recording and cleanup (KNEG-680)

Run on Windows from the repository root with Rust and the desktop build
prerequisites. Use a disposable working directory with at least 1 GiB free
in addition to build dependencies. These checks never select a real
microphone, clipboard, provider account or personal database.

- `cargo test --profile ci --locked -p knegiswhisper --lib --features tauri-test sustained_smoke`
  exercises a short version during normal CI. The same runtime drives a
  real recorder, WAV writer, note store, summary queue and dictation history
  with scripted devices, text, paste target and session clock.
- `cargo test --profile ci --locked -p kw-meeting-core --lib openai_socket::tests`
  rotates both WebSockets over loopback, checks caption continuity and
  verifies teardown when the second connection fails. The endpoints use
  synthetic frames and skip TLS and the service handshake.
- `./tools/ci/sustained.ps1` runs two hours of accelerated input. Add
  `-Realtime -Seconds 3900` for 65 minutes of wall pacing. Add `-Offline`
  to use an existing Cargo cache. The test checks each mixed sample,
  expects no gaps and switches languages twice. The recorder uses a
  simulated provider clock. Its rotation count is for context only.
  A separate required test, `sustained_loopback_rotation`, sends 65 minutes
  of synthetic 24 kHz microphone and system audio through the production
  WebSocket client. It advances the session clock at minute 58, then
  verifies each lane's bytes, old and new captions, reconnection count
  and closure of all four sockets on loopback.
  The recorder workload repeats 120 start/stop, cancel and provider-failure cycles, 600
  dictations including cancelled and refused deliveries, and checks
  recovery after exit. Warm-up cycles are additional.

Keep the timestamped `target/ci-evidence/sustained/*/result.json` with
the candidate record. It contains the binary digest, source revision,
build cleanliness, OS, wall time, queue bounds, milestones and sampled
process counters. Review every growth trend. The script flags increases
above 32 MiB of private memory, 32 handles or 8 threads between the
five-minute and final recording samples or from warm-up to shutdown.
These coarse limits catch leaks in the fixture. They cannot establish
production memory use. Record actual device release and service reconnect
behavior separately during installed Windows checks.

## Diagnosing a failed operation (KNEG-679)

Open Settings, expand Advanced and open Diagnostics. Refresh reports to
see up to eight recent failures in this app session. The first ten characters
of each reference match the immediate message. The full ID ties the fixed
code to the local tracing event and, for downloads and edits, to the
existing operation or write reference. A retry gets a new reference.
Reports can refer to problems that have since been resolved.

| Code | What to check |
|---|---|
| KW-MIC-01/02 | Dictation could not start or finish capture. Check system access and the selected input before recording again. |
| KW-ASR-01/02 | The selected route could not start or no transcription was returned. Verify local model readiness or the configured service. |
| KW-INS-01/02 | Check the destination for partial text. Use history for 01 or the temporary recovery panel for 02 before quitting. |
| KW-MDL-01 | Inspect Activity, free space and connectivity before retrying setup. |
| KW-MTG-01/02/03 | Check the provider, recording devices or retained work after an unconfirmed final save, respectively. |
| KW-REC-01/02 | Refresh the interrupted list or check Notes and Activity before retrying recovery. Keep the source in place. |
| KW-SAV-01 through 05 | Conflict, missing, trashed, rejected and unconfirmed writes use the editor recovery contract above. |

Use Preview support details before copying. The copy includes only the
version, platform, codes and generated IDs. Other on-screen details and
local log files can include paths, device or application names. Keep them
private. No report is sent. The clipboard changes only on explicit Copy.

Run `cargo test --profile ci --locked -p knegiswhisper --lib --features tauri-test`,
`npm --prefix apps/desktop test` and
`node tools/visual-check/run-all.mjs --only support-details`. The tests
include failed and retried installations, microphone and recovery failures,
private sentinel text, failed report reads and a denied clipboard.

Record the commit, OS, build, input, induced fault, first attempt and reopened
output for every release run. Separate installed-app observations from fakes.
Keep personal data and actual recordings out of evidence.

## Native Windows workflow checks (KNEG-673)

From a Windows checkout with the Rust toolchain, WebView2, Node and `npm ci`
in `apps/desktop`, run `node tools/ci/native-windows.mjs`. Attach the
`target/ci-evidence/native/<timestamp>/results.json` report. It records
the OS build, executable hash, revision, dirty state and each result. A
failed run stays separate. A failed native or performance sample retains
its phase and controlled diagnostic metadata including a Rust source
location when available. Raw process output stays out of these reports.
Use `--only summaries` (or any row name below)
to investigate, and `--offline` with a populated Cargo cache.

| Check | Exercised on Windows | Synthetic inputs or exclusions |
|---|---|---|
| shortcut | React recorder, WebView2, native pause and resume | DOM key events in a non-activating offscreen window. No system shortcuts bound. |
| windows | Five WebView2 labels, settings permission, private events and recording metadata playback | Generated silent WAV. No listening test. |
| recovery | Native recovery and saved meeting contents | Injected provider and temporary data. |
| progress | Real TypeScript progress listener, settings round trip and typed recovery | Loopback bundle. No microphone. |
| deletion | Delete retry after closing and reopening the database | Temporary library. |
| summaries | Setup refusal, generation, source links, failed replacement and cancellation | Prior consent for one ephemeral loopback origin in memory. |
| restart | Two callers recover a stopped Base server and transcribe a fixture | Separate process records. No default app database. |
| correction, switching | Local Base transcribes speech again, then switches languages twice during a meeting and on final transcription | Generated speech. No physical input or network service. |

The last three checks require `--speech`, an already installed local
Whisper runtime and multilingual Base, Windows voices for Swedish and
English, and ffmpeg on PATH. First run
`powershell -NoProfile -File tools/ci/meeting-speech.ps1`. The speech
checks read the local runtime and model and start their own servers.
Run `node tools/ci/workflows.mjs --layer rust` as well for the separate
native Edit receiver, SQLite relaunch checks, synthetic first dictation,
and full meeting controller with scripted devices. Each check runs
independently, without the development server.

These tests use the desktop test executable. The release rehearsal must
still record the exact installed build, first-run downloads, global
shortcut, real insertion destination, physical devices, audible playback,
interrupted recording and relaunch on a disposable Windows account.
