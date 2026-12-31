# Bench check — what has been exercised on real hardware

Tests say the code does what it was written to do. A bench check says whether the thing works. The
two disagree often enough that this file exists: the check on 2026-08-25 found **five real defects
that 787 passing tests had all missed**, and the one on 2026-08-26 found three more.

Maintained in place. When something here becomes false, edit it.

## 2026-09-26 (second, latest) — KNEG-326: the meeting pass asks whisper for timings, and only the request has been pinned

Built on `worktree-frontend` from `dev` at `5e498c6`.

### Verified

- **By test:** `whisper_for_note` asks for timings (`asks_for_timings()` on the server it
  builds); the transcription crate's 153 unit tests pass with the new accessor; the meeting
  notes module's tests pass with the new one.
- **By reading the owner's database and log** on 2026-09-26: dictation on `whisper-server`
  `base`, no sherpa model selected, `local-streaming` for meetings, speaker labels on. Three
  meetings ran that afternoon with no failure logged from the whole-recording pass or the
  diarizer, and each note carried the "returned no timings" sentence. That is the state the fix
  addresses; the fixed build has not recorded a meeting yet.

### Still unchecked, and needs a person at the machine

1. **A meeting on the fixed build** with speaker labels on and whisper as the local engine: the
   note should carry `Speaker N` labels and timed rows (in the Transcript tab, speaker turns
   headed by their start time, and a line that plays when pressed) and no "no timings"
   sentence. Note how much longer *Stop and transcribe* takes.
2. **Whether the labels are right**, which is KNEG-125 and needs two people.
3. **The same meeting with speaker labels off**: no sentence, and the timed rows still there.

## 2026-09-26 (first) — KNEG-322, KNEG-324, KNEG-325: sidebar and tooltip work, measured in headless Edge and partly seen in the window

Built on `worktree-frontend` from `dev` at `b31bf0e`. Gates pass on the branch.

### Verified

- **In the running Tauri window** (WebView2, 150% scaling, over the DevTools port): the tooltip's
  arrow geometry after the clip-path change, at 8x; the owner saw the tooltips, the folder order,
  the one-line entries, the spacing and the selection colour on screen and asked for each
  adjustment in turn.
- **In headless Edge against the fixtures:** tooltip hover, press, Tab, Escape and attribute
  restore; a note opened five ways lands at the top at two window heights (KNEG-322); drag and
  drop with synthetic events (file, unfile via the strip, same-folder no-op, a file drag refused);
  every gap between sidebar rows at 0.3rem; a block-selected list row, a block-selected paragraph
  and a text selection all computing to the control grey.

### Still unchecked, and needs a person at the machine

1. **Drag a note with the mouse** onto a folder heading, onto a collapsed folder, onto the "No
   folder" strip, and onto its own folder; the outline follows the pointer and the strip only
   appears for a filed note.
2. **Open a long note** from the sidebar after scrolling another one, and from the title bar
   search: the pane starts at the top with its padding intact.
3. **Tooltips in the dark theme**, and on a button near the bottom of the window (the box should
   flip above it).

## 2026-09-25 (fourth) — KNEG-318: speakers can be named, and only the round trip has been measured

Built and merged on `dev` (`19e97f3`, `bf1566c`; merges `90a682d`, `2e6946d`).
Every gate passes on the merged tree. Nothing below has been clicked by a person.

### Verified

- **Over mock IPC** (`tauri-test`): rows show `Speaker 1` with `speakerId: "speaker_0"`; a rename
  to `Axel` shows in the rows and in a `txt` export with the placeholder gone; a second note's
  suggestions list `Axel`; an empty name restores `Speaker 1`; a missing note is refused by name.
- **In the notes core:** rename upserts, normalises whitespace and deletes on empty; a missing note
  and a blank speaker id write nothing; deleting a note cascades; suggestions order, dedupe,
  exclude and cap at 20; a mapping names playback rows and every export format; a typed name
  hides the rename.
- **The spike's measurements** are in `SPEAKER_RECOGNITION_SPIKE.md`, taken on this machine.

### Still unchecked, and needs a person at the machine

1. **Open a diarised note** (for example *DemoMeeting*, 2026-09-03) on the Transcript tab: each
   turn's `Speaker N` name is a button, a plain name underlined only on hover and focus
   (KNEG-448); pressing it opens "Name for Speaker N" under that turn's name with the input
   focused; no line is selected by that press.
2. **Type a name and Save:** every turn of that speaker shows the name; Export in each format
   shows it; the summary's Generate, run afterwards, uses it.
3. **Remove name** restores `Speaker N`; Escape and Cancel close the form without a change.
4. **Suggestions:** on a note with calendar participants their names come first among the pills;
   a name used on another note appears after them; a name already on this note does not.
5. **A meeting with no speaker labels** heads its turns with plain "You"/"Others" names and no
   rename.

## 2026-09-25 (third) — KNEG-317: the chosen meeting provider is saved, and only the round trip has been measured

### Verified

- **The setting round-trips over mock IPC** (`tauri-test`): `meeting_provider` reads `null` before
  a choice, `meeting_set_provider` refuses an unknown id and leaves the key untouched, and `local`
  reads back.
- **The selection rule:** six `node --test` cases over `lib/meetingProvider.ts`.

### Still unchecked, and needs a person at the machine

1. **Pick the local provider under Settings > Meetings, quit, start again.** The select shows the
   local provider. Then stop the model server and reopen the screen: a sentence names the local
   provider as chosen and unusable, OpenAI Realtime is selected in its place, and starting the
   server and reopening the screen brings the local provider back without anybody touching the
   select.
2. **Press Record on an offer** with a cloud provider chosen: the Status row on the Meetings screen
   names that provider, not the local one.

## 2026-09-25 (later) — KNEG-298: the meeting panel exists, and only its idle window styles have been measured

Built and merged on `dev` (`3a0d0c4`, `81d7164`; merges `9e5bd07`, `23fac71`). Every gate passes
on the merged tree (Contracts, frontend with 34 tests, fmt, workspace clippy, workspace tests,
the Tauri IPC suite with the two new window-gating tests, the workspace built with the desktop
binary excluded because the owner's instance was running). Nothing below has been typed into,
dragged or shared by a person.

### Verified

- **Idle window styles, from the running instance:** `KnegisWhisper meeting` reads `WS_THICKFRAME`
  set, `WS_MAXIMIZEBOX` clear, `WS_EX_NOACTIVATE` set, affinity `0x11`, hidden. The builder's
  `focusable(false)` holds the style on its own now; `status()` no longer re-applies it.
- **The draft round trip at the IPC boundary:** `meeting_notes_update` and `meeting_notes_get`
  refuse the main window and accept the meeting window (mock runtime); the sidecar is written
  beside the WAV and read back (tempdir).
- **Live transcript folding:** seven `node --test` cases over `lib/liveTranscript.ts`.

### Still unchecked, and needs a person at the machine

1. **Start a `local-streaming` meeting from Settings > Meetings.** Expect the box to open at
   440×560 bottom-right (or where it was last left in panel mode), header on top, editor below,
   *My notes | Transcript* at the bottom. Read `WS_EX_NOACTIVATE` on the window: it must be
   **clear** now, affinity still `0x11`, and the foreground window must not have changed when the
   panel appeared.
2. **Type.** Notes appear in the editor; after a pause the sidecar `<stamp>.notes.md` beside the
   WAV under the recording directory contains them.
3. **Reload the panel webview mid-meeting** (Ctrl+R with the panel focused, or from devtools):
   the editor re-seeds with what was typed, not empty.
4. **Switch to Transcript** while speaking: rows appear, the open partial is muted, the list stays
   at the bottom; switch back: the editor still holds the notes.
5. **Drag the block handle** in the editor: the block moves; the window does not. Drag the header:
   the window moves.
6. **Stop.** The panel shrinks to the transcribing strip, still activatable; when the note is
   saved, open it in Notes: *Your notes* holds what was typed, the transcript is the whole-file
   pass. Then read `WS_EX_NOACTIVATE` again: set.
7. **An offer while typing in Notepad** (join a real call): the caret stays in Notepad.
8. **Typing in the panel does not trigger the dictation chord**; pressing Control+Super with the
   panel focused dictates into the notes — record what happens.
9. **Share the screen from your meeting client** with the panel up: absent on the receiving side.
10. **Cancel a meeting with notes typed** (from the CLI or API): a *Meeting notes — …* note exists
    with the text and the discarded-recording sentence.

## 2026-09-25 — KNEG-315: the meeting box is resizable and movable, and only its window styles have been measured

Built and merged on `dev` (`2805b17`, `2948902`; merges `1946e4a`, `c90c953`). The Rust side was
read from the running application; nothing has been dragged, resized or shared by a person yet.

### Verified

- **The window is built resizable, not maximizable, still non-activating and still excluded from
  capture.** `target/debug/knegiswhisper-desktop.exe` at `1946e4a`, `KW_AUTOMATION_PROFILE` on a
  disposable profile, windows enumerated by process id thirty seconds after launch:
  `KnegisWhisper meeting` reads `WS_THICKFRAME` set, `WS_MAXIMIZEBOX` clear, `WS_EX_NOACTIVATE` set,
  `WS_EX_TOPMOST` set, display affinity `0x11`. The update, overlay and language windows read exactly
  as before (`WS_THICKFRAME` clear, affinity `0x11`). Table in `ENGINEERING_LOG.md` § 2026-09-25.
- **Every gate on the merged tree**, default profile, this machine: 18 Contracts scripts and their
  self-tests, `tsc`, `vite build`, 27 frontend tests, `cargo fmt`, workspace clippy with
  `-D warnings`, the workspace test suite, the workspace build, and the Tauri IPC boundary suite
  (397 passed, including the new `placement_commands_refuse_the_other_window_at_the_ipc_boundary`).
- **The capability-audit self-test is green again**; it had been red on `dev` since KNEG-257.

### Still unchecked, and needs a person at the machine

1. **Drag it.** Start a `local-streaming` meeting from Settings > Meetings, put the caret in Notepad,
   drag the panel by its text. Expect: it moves; the caret does not leave Notepad; Record/Stop still
   click. This is the `WS_EX_NOACTIVATE` + `start_dragging` question, believed and not measured.
2. **Resize from every edge and both bottom corners.** Expect the resize cursor at the edges, a
   floor of 392×102, and above about 140 px of height the caption wrapping under a header row with the
   newest words at the bottom. Check that the last few pixels of the Stop button still click.
3. **Hide and show, then restart.** Stop the meeting, start another: the panel returns where it was
   left, at the size it was left. Quit and relaunch: same.
4. **Unplug the monitor it was left on** (or change resolution so it no longer fits): expect the
   bottom-right default, not an off-screen window.
5. **Reset notification window** on Settings > Meetings, once while the panel is visible and once
   while it is hidden. Expect bottom-right at 392×102, and `meeting.notificationPlacement` absent in
   `settings_keys` afterwards in both cases.
6. **Share the screen from the client you actually use** (Teams, Zoom, a browser) with the panel
   up, both a window share and a whole-screen share, and look at the receiving side. KNEG-60
   measured the capture APIs, not any client.
7. **Both themes.** Switch Windows between light and dark with the panel up: it should follow the
   application (near-black `#181818` on dark, `#fdfdfd` on light), with the red dot and edge in both
   and the amber fault line legible in both.

## 2026-09-07 — KNEG-171: one word in an allow-list, and the panel seen for the first time

Fixed and measured on `dev` after `bf85e18`, same machine and settings as the section below.
`tauri dev` noticed the `tauri.conf.json` change, rebuilt in 50 s and relaunched the application
with the debugging port still open, so the same instrument could be pointed at the fixed build.

### Verified

- **The root cause, from two directions.** `tauri-utils 2.9.3`'s `get_capabilities` (`acl/mod.rs`,
  read in the cargo registry) treats a non-empty `security.capabilities` as an allow-list and
  includes only the identifiers it names. From inside the running application's `#meeting` webview,
  `plugin:event|listen` was refused before the change — `allowed on: main, overlay … referenced by:
  capability: default` — and accepted after it (`OK id=18`; `#update` `OK id=19`; `main` unchanged).
  The fix is the one word `"notifications"` added to that list.
- **The gate reads the list now.** `tools/capability-audit/scan.mjs` rule E fails a capability file
  the allow-list does not name, and rule A counts only enabled capabilities as coverage. Against the
  unfixed tree it reported three violations — A: `meeting`, `update`; E: `notifications` — and
  after the one-word change `OK … 2 capability file(s) read, 2 enabled by security.capabilities`.
  Self-tests 10 of 10, including a KNEG-171 regression case and the real tree's enabled flags.
- **KNEG-166 items 1, 2, 3 and 6 — the panel renders during a real recording.** Same route as
  below (`tools/visual-check/app-windows.mjs`, `local-streaming` from `Settings > Meetings` through
  the real controls, Windows TTS through the speakers):
  1. `div.notify.notify-recording` from the first sample: red inset edge, pulsing red dot,
     `RECORDING 0:00` counting every second to `1:00` (60 clock transitions), a `Stop` button.
     94 DOM samples, none empty.
  2. The caption appeared under 4 s after speech began and changed 45 times in 60 s — 36 times
     extending the current utterance, 8 times replaced at an utterance boundary: replacing, not
     accumulating, across segments. Legible at 13px in the 2× screenshots. Whether ~39 characters
     is enough is finding 2.
  3. Stop: `finishing` at 22:46:42.6, `idle` and `IsWindowVisible` false at 22:46:55.0 (12.4 s);
     "Saved as note 28 (2 min)" with the recording's path on the Meetings screen. The panel's
     *Transcribing* text during those 12 s was not sampled.
  6. `Emulation.setEmulatedMedia` does flip `matchMedia('(prefers-color-scheme: …)')` inside the
     WebView2 webview (checked both ways), and the light and dark screenshots are still identical
     because `.notify`'s colours are hard-coded and do not follow the scheme — KNEG-165's deliberate
     choice. This machine runs in light mode, so every default screenshot here is light-mode
     evidence. Nothing white anywhere.

### Findings

1. **The second line reads `starting…` for the whole recording — KNEG-172.** All 94 samples, up to
   `Recording 1:00`, while microphone and system audio were both live and `whoIsRecorded` should
   have said "you and everyone else". Read from `MeetingNotification.tsx`: `sources` is set only by
   the mount-time `getMeetingStatus()` read, which ran while idle, and the `meeting-state` event
   does not carry sources — so the panel never learns what it is recording.
2. **The caption clips its newest words — KNEG-173.** The local streaming provider's partial for one
   utterance grows to 230 characters over about 12 s; `.notify-live` is `nowrap` with an end
   ellipsis, so `app-02-caption-3.png` shows a 50-character partial as `This is a test of the
   meeting notificati…`, and by the DOM record six partials from `0:11` to `0:16` and eight from
   `0:40` to `0:47` shared their first 42 characters — the visible line cannot have changed while
   they arrived. The head is shown; the live edge is hidden. Answers KNEG-165's open question: ~39
   characters are enough for a short utterance and not for this provider's segment granularity.

### Still unchecked, and needs a person at the machine

- KNEG-166 item 4 (a real Teams call and the offer panel) and item 5 (the failure states), plus a
  person's eyes on the 2× screenshots the tool writes.
- The *Transcribing* panel during `finishing`, which the instrument does not sample.

## 2026-09-07 (later) — three instruments, two closures, one live indicator failure

Run through the Codex orchestrator against `dev` at `080b3a3` (run `20260907-kneg60-161`). The
instruments landed in `e75e860` (`tools/visual-check/`) and `19a92a2`
(`crates/platform/examples/capture_probe.rs`), merged as `cd17676` and `d94ac5b`. Windows 11 Pro
10.0.26200, one monitor at 150% scale, Edge and WebView2 152.0.4191.66. The dev build was relaunched
with `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`, which exposes all four
webviews (`main`, `#overlay`, `#meeting`, `#update`) as Chrome DevTools Protocol targets and lets
`window.__TAURI_INTERNALS__.invoke` be driven from outside — measured, not believed, and now the
route `tools/visual-check/README.md` documents.

### Verified

- **KNEG-60 — capture exclusion holds against all three recorder capture paths.**
  `cargo run -p kw-platform --example capture_probe` creates a magenta window and a green control
  window, captures both through GDI `BitBlt`, Windows.Graphics.Capture monitor capture and DXGI
  Desktop Duplication, applies `kw_platform::window::exclude_from_capture` to the magenta one, and
  captures again. Before: every path saw both windows (`match=1.000`). After: every path saw the
  desktop where the excluded window is (`ABSENT`, dominant `#fefefe` — removed from the
  composition, not blacked out) while the control stayed `VISIBLE` (`match=1.000`).
  `verdict: 3 of 3 methods EFFECTIVE`. Windows.Graphics.Capture `CreateForWindow` on the excluded
  window delivered **no frames at all** within 3 s, which is what "share this window" would see.
  The first run scored Desktop Duplication `NO ANSWER` because its first acquired frame carried no
  desktop image (black, control included) — the probe's own control caught it, and `19a92a2` skips
  frames with `LastPresentTime == 0`. `--target-title "KnegisWhisper meeting"` during a recording
  read the real window's affinity as `0x11` at (1296,954)–(1906,1105) physical pixels; its pixels
  could not be compared with anything because the panel rendered nothing (finding 1).
  What this does not prove: any recorder that uses a fourth API, any other Windows build, or that
  the panel's *content* is protected — it had none.
- **KNEG-161 — the rebuilt shell rail, measured in headless Edge against the dev fixtures**
  (`node tools/visual-check/shell-rail.mjs`, since replaced by `shell-title-bar.mjs` with the rail; the fixture banner removed for geometry, the
  `FIXTURES` title kept; the same engine and version as the WebView2 the application runs in, but
  **not the Tauri window**). The root font size is **14px**, so every pixel figure KNEG-160 quoted
  at a 16px rem is off by a factor of 1.14:
  1. rail `position: fixed` at (0, 0), 182px wide (13rem), `.shell` padding-left 182px; unchanged
     after scrolling the Providers screen 600px;
  2. `::after` content `"+"` closed and `"-"` open on both headers, ProFontWindows loaded; the
     glyphs are characters, not boxes (2× clips, looked at);
  3. headers `display: flex`, `justify-content: space-between`;
  4. child padding-left 23.8px (1.7rem) against 8.4px; exactly one filled rail item (Providers);
     the open `Settings` header carries `--text` and a transparent background;
  5. `.content` 803px wide at 1000×720 and **952px** (68rem at 14px, not 1088) at 1920×1080;
  6. `.note-workspace` one track (719px) at 1000×720, two (539px 308px) at 1400×900;
  7. from Intelligence with `Settings` collapsed, "go to Providers" opens `Settings` and marks
     Providers current, and collapsing the group you stand in keeps the screen. **Not measured:**
     the error boundary's "Go to Diagnostics", because no fixture can make a screen throw;
  8. `2px solid` outline on all eleven rail buttons a Tab reached — four top-level, both headers,
     five children; `aria-current` on the `nav-child`, never on a header.
- **KNEG-166 items 1, 2, 3 and 6 — reached by instrument; what they showed is finding 1.** A
  `local-streaming` meeting started from `Settings > Meetings` through the real controls (18 s to
  `recording`, microphone and system audio on, Windows TTS speaking through the speakers so the
  caption had words to show). The window was on screen for all 60 s (`IsWindowVisible` true in 29
  samples, affinity `0x11`), stayed on screen through 47 s of `finishing`, and hid at `idle`. Stop
  saved "note 27 (1 min)". Light and dark screenshots were both blank.

### Findings

1. **The meeting notification window renders nothing during a real recording — KNEG-171, Urgent.**
   120 DOM samples over the recording read `div.notify.notify-empty`: no `Recording m:ss`, no
   Stop, no caption, and no *Transcribing* during `finishing`. Inside that webview
   `plugin:event|listen` is refused — `event.listen not allowed on window "meeting" … allowed on:
   main, overlay … referenced by: capability: default` — because `tauri.conf.json` sets
   `security.capabilities: ["default"]`, which by Tauri's own schema makes the listed capabilities
   the only ones enabled. KNEG-168's `capabilities/notifications.json` landed and is inert, and
   `tools/capability-audit/scan.mjs` passes because it reads the files, not the allow-list. The
   indicator rule at the top of `MeetingNotification.tsx` was not met — **fixed the same evening**;
   the section above has the one-word change, the gate that now reads the list, and the first
   recording during which the panel rendered.
2. **KNEG-160's pixel claims assumed a 16px rem.** Measured: 952px of content at 1920, not 1088;
   803px at 1000, not 728. The design holds; the numbers were wrong.
3. **Desktop Duplication's first frame is not a desktop image** when nothing has been presented
   since `DuplicateOutput`; a probe that trusted it reported a black control. Fixed in the probe,
   and worth knowing for any future capture code.
4. **PowerShell binds `$null` to a .NET `string` as an empty string**, so
   `FindWindowW($null, title)` searches for an empty class name and finds nothing —
   `tools/visual-check/win32.mjs` enumerates windows instead, and says why.

### Still unchecked, and needs a person at the machine

- KNEG-166 item 4 (a real Teams call and the offer panel) and item 5 (the failure states). Items
  1, 2, 3 and 6 were re-run the same evening, after KNEG-171 — the section above.
- KNEG-161 item 7's error-boundary route, and the same eight claims in the Tauri window itself.
- KNEG-60 against a recorder that is not one of these three APIs, and on any other Windows build.

## 2026-09-07 — owner validation and delivery review

User-observed Windows results:

- KNEG-115: Control+Super toggles after full release, switching bindings without
  restarting works, and Ctrl+Win+Left/Right do not activate recording.
- KNEG-169: API start, stop (Not listening), and restart passed. The running UI
  reported read-back restricted to the owner, SYSTEM and Administrators, with
  no inherited grants. The original extra trustee's provenance remains unknown.
- KNEG-155: short-file import, matching audio from transcript rows, playback
  after application restart, and preserving the source on note deletion passed.
  A 45-minute local Whisper import completed and playback near its beginning,
  middle and end worked well. Short Parakeet import also succeeded. Separate
  manual video UI validation was not reported; native video pipeline tests pass.
- Whisper: the requested idle-and-repeat dictation session passed without errors.
  This does not establish why the earlier intermittent exits occurred.

The earlier 90-minute import used Parakeet and was manually interrupted. That
observation alone was not a failure. The subsequent isolated benchmark did
reproduce failures on longer repeated-speech fixtures; see PARAKEET_BENCHMARK.md.
KNEG-115, KNEG-169 and KNEG-155 are Done in Linear under owner authorization.

The delivery review adds app-owned import snapshots and one active import across
navigation, with real stage/elapsed time and persisted terminal results. Polling
and navigation behavior are covered by TypeScript tests; the revised UI has not
been separately exercised by the owner. Audio/video native pipeline tests also
check the stored successful snapshot. This does not claim a packaged-release or
hosted GitHub Actions run.

## 2026-09-07 — physical shortcut report and hook replacement fix

The user reported that Control+Super did not work after changing settings,
while changing back to Control+L worked. Investigation found process-wide OnceLock hook state
that could not be initialized again after a settings update dropped the hook.
Hook state now belongs to the installing thread, so accelerator and mode changes
can install a fresh watcher and callback. A native Windows regression test
installs and immediately drops three successive hooks; all 152 platform tests
passed. The injection probe now also replaces a hook before checking events.
After the fix, the user reported "It all works!" in response to this specific
physical retest:

- Control+Super in Toggle mode activates once after both keys are released.
- Switching to Control+L and back to Control+Super without restarting still works.
- Ctrl+Win+Left and Ctrl+Win+Right do not trigger recording.

These are user-observed Windows results and satisfy the requested KNEG-115
physical retest. They do not attest to the other issues in the batch, a packaged
release, or additional keyboard layouts. KNEG-115 was subsequently marked Done with this user evidence.

## 2026-09-05 — safety and import batch: automated native evidence

All destructive checks used temporary databases, recordings, discovery paths and PID records.
The existing installed binaries and base model were read; no live discovery ACL was changed.

| Check | Observed result |
| --- | --- |
| Windows keyboard hook | `keyhook_probe` injected RightControl+RightShift twice. Two Press, two Release and two Activated events; exactly one qualified activation per full release. This was synthetic input, not a physical Control+Super test. |
| Windows ACL repair | A temporary protected directory was widened with an explicit Everyone Read/Execute ACE. The classifier rejected it and the existing ACL apply removed it. Request-triggered and idle-monitor revocation, refusal before token bytes, bounded repair, and fresh-token retry passed in fixtures. |
| Audio and video import | `native_audio_video_import_pipeline` used installed ffmpeg and an isolated Whisper base server with the repository speech fixture and a generated MKV. Each retained WAV was 202,638 bytes. Notes and attachments persisted, protocol byte ranges returned 206, deletion removed copies and preserved sources. The app handle was mocked; this did not drive the Upload screen or native picker. |
| Concurrent recovery | `native_concurrent_recovery_transcribes_after_process_loss` started an isolated base server, terminated its owned child, then sent two recovery requests. Both shared one replacement (PID 13796 to 3188); fixture transcription succeeded. |
| Whisper idle probe | PID 9868, port 51405, 600.6 seconds, healthy startup, no unexpected exit. |
| Whisper repeated probe | PID 29292, port 61432, 605.4 seconds, 85 successful fixture requests, no request errors or unexpected exit. |

The probe used `ggml-base.bin`; executable SHA-256 was
`9eb6ee297215f07ba77a6d588a6a2715f2235f665528529c377b775bbab3cd2d`.
Both probe children were stopped explicitly after the observation window. These were isolated
processes on the development machine while other build/test work continued, not a pristine-machine
or meeting-load reproduction. The intermittent exit cause and the origin of the live extra ACL
trustee remain unresolved. Raw probe results and bounded stderr are under ignored
`target/whisper-investigation/`.

Still requiring user/hardware or external evidence:

1. Physical Control+Super and Ctrl+Win+Left/Right retest: passed by user report on
   2026-09-07 after the hook replacement fix; see the entry above.
2. Audio import/playback/restart/source preservation passed by user report on
   2026-09-07. Video pipeline coverage is automated; separate video UI testing was not reported.
3. Observe the first selective GitHub Actions Windows run after the workflow reaches GitHub.
   No workflow was dispatched or published as part of this batch.

## 2026-09-05 — KNEG-154 native attachment smoke

Observed through the real Windows webview and native file picker, using the
opt-in `native_recording_attachment_smoke` harness with an in-memory database,
a temporary recordings directory, and the repository's speech WAV fixture:

- Opened the unattached fixture note; the action and format explanation rendered.
- Opened the native WAV picker and cancelled; no player appeared and Attach remained available.
- Selected `original möte.wav` from a path containing spaces and a non-ASCII filename.
- The player appeared with a six-second duration; the existing Markdown stayed intact.
- Pressed the transcript-row Play button; observed Pause and row highlighting,
  followed by the playback clock advancing from 0:00 to 0:06.
- Closed and reopened the note; the recording and player were still available.
- Checked the files afterwards: exactly one app-owned WAV, and both it and the
  selected original matched the fixture's SHA-256.

This measures native dialog/IPC, WAV attachment, webview media decoding and
playback progress, and reopening within the same application session. It is not
an assessment of sound by ear, an application-restart test, a fresh meeting
recording, or a packaged-release check. Unsaved-editor navigation races are not
claimed from this run. Automatic tests separately cover cleanup, invalid WAVs,
database failures, concurrent attachment, and HTTP/desktop deletion.

The harness requires `--features tauri-test` for the Windows Common Controls
manifest and an interactive desktop. Start Vite first; see README. It registers
Notes and read-only diagnostics, so other screens are outside this harness.

## The rule this file follows

**A probe verifies the link it exercised and nothing further.** The keyboard-hook probe on
2026-08-25 reported *installed, fired exactly twice for two injected presses, uninstalled cleanly* —
all true, and it was offered as evidence that modifier-only hotkeys worked. They did not. The hook
fired and the event reached nobody, because the callback emitted and returned. "The hook fires" and
"the hotkey works" are different claims and only the first had been checked.

So each row below says which link it exercised, and the claims nobody has checked are listed as
unchecked rather than left implied.

---

## 2026-09-03 — the first opening of the note editor build, and a blank window

The merged KNEG-152 tree (`111f1e0`) was opened by hand with `npm run tauri:dev`. This is what one
opening exercised and nothing further.

### Verified

| Claim | Evidence |
| --- | --- |
| **The blank window was the dev pre-bundle, not the CSP and not production** | Reproduced in headless Edge 152 against the running dev server with `Object.freeze(Object.prototype)` inline: `TypeError: Cannot assign to read only property 'toString'` from `lodash-es/lodash.default.js` at module load. The same page with the dev CSP and no freeze rendered the shell. The production bundle has no trace of that module |
| **Milkdown's serializer cannot construct under a frozen prototype** | A second probe mounted `NoteEditor` under the freeze: `create()` rejected with the same error from `@milkdown/transformer`'s `this.toString = …`. With the one-line `patch-package` patch applied, the same probe mounted the editor — 45 `.milkdown` elements, a heading, a table, two list items, `markdownUpdated` fired — with no console error |
| **Those are the only two** | Every pre-bundled chunk grepped for assignments to inherited `Object.prototype` names; the `__proto__` writes in `rope-sequence` and `prosemirror-transform` go through an accessor and survive the freeze, and React's dev build shadows `constructor` through `Component.prototype` |

### Findings

1. **`npm run tauri:dev` opened to a white window** (KNEG-159, fixed the same morning). Root cause,
   fix and the new gate are in `ENGINEERING_LOG.md`, 2026-09-03.
2. **Every gate was green.** The dev pre-bundle is a different artifact from the production bundle
   and nothing measured it; a plain browser does not freeze the prototype and so could not show
   the failure. Both gaps now have a check: `tools/dev-bundle-audit/scan.mjs`, and
   `src/lib/devPrototypeFreeze.ts` in every browser dev session.

### Still unchecked, and needs a person at the machine

Everything in KNEG-158: the Tauri window with the fix (the running session predates it and must be
restarted), typing and autosave, a recorded meeting's rows and player, seeking, range playback,
delete with recording, and a pre-2026-09-02 note. The probes above ran in Edge, not in WebView2,
and mounted the editor with fixture content, not a stored note.

---

## 2026-09-01 — two protocols measured, and what that is *not*

A probe day rather than a bench run. Nothing was clicked; two mechanisms were measured against real
binaries with a control on every run. Recorded here because both settled questions the docs had
been carrying as beliefs, and because each ends with a by-hand check that the measurement does
**not** cover.

### Verified

| Claim | Evidence |
| --- | --- |
| **An audio-session listener separates Teams-in-a-call from Teams-idle** | `mic_users_probe`, three runs on one Teams install: not running (1 capture endpoint), open and idle (1 endpoint, `ms-teams.exe` **absent** from the capture list), in a real call (2 endpoints, `ms-teams.exe` **present**). Every run carried a cross-process control — a second process opened a capture stream and had to appear — so the middle row is a measured absence rather than a broken enumeration |
| **sherpa's streaming WebSocket protocol, both directions** | `sherpa_ws_probe` against the real `sherpa-onnx-online-websocket-server` and the real reference client. Samples are **`f32` little-endian**, frames are 8000 samples then a short tail, the client's end marker is `Done` and the server's is `Done!`, `text` is cumulative per segment, and the server never closes the socket |
| **That server has no error channel** | `--fault` sent an unparseable TEXT frame and a three-byte BINARY frame before the audio. The server answered neither and the transcript came back **byte-identical to the clean run** — the odd-length frame did not even break sample alignment |
| **The control ran first, both times** | The reference client against the real server reproduced the model's own `test_wavs/trans.txt`; only then did our client produce the same transcript; only then was the fault run meaningful |
| **The shipped client transcribes against the real server** | `crates/meeting-core/tests/nemotron_stream.rs`, `--ignored`, driving `LocalStreaming` — the type the application builds — against a real server on a real model. Audio fed in 4096-byte pieces, which is neither the frame size nor a divisor of it, so `Pending` and its tail are exercised rather than skipped. One event out, not one per update, and its text is the model's own reference transcript |
| **A server killed mid-session reaches the caller as an error** | The same file's second test. **The failure this provider is most exposed to**: its only fault channel is transport-level, so a wrong path here produces a quiet transcript rather than a failure |
| **A real meeting on `Local streaming model`, and the words arrive as they are spoken** | Driven by the repo owner in the application window, same day. This is what the provider exists for and what `Local windowed model` cannot do — that one is a five-second window every three seconds, arriving three seconds behind the room. Reported as *"words appear as I speak"* |

### Findings

1. **The reference client's `--help` is wrong about the sample format.** It says *"16-bit
   samples"*; the wire carries `f32`. As `i16` the same bytes are noise. A client written from that
   sentence would connect, complete a handshake, send every frame successfully and transcribe
   nothing — with no error anywhere, because this server reports none. **A defect with no symptom
   pointing at its cause**, which is the whole return on the afternoon.

2. **The parsing fixture was not what it said it was.** `nemotron.rs`'s `RECORDED` array carried
   a comment claiming it was verbatim off the wire, and it was uppercase — copied from the model's
   `test_wavs/trans.txt`. The server emits properly-cased text. **Nothing in that crate could have
   caught it**, because a parser does not care about case; it took the integration test against the
   real server, whose first run failed on the casing. Corrected to the real frames, which also
   revealed that the server repeats an unchanged update — so a revision that changes nothing has
   to still be a revision, and there is now a test saying so.

3. **A probe can pass its control and still be unreadable.** `mic_users_probe`'s first real run
   printed `nothing is capturing` and `PASS`. Both true, both useless: nothing in the output said
   whether Teams had been *open* at the time, and "Teams is running and not capturing" and "Teams
   is not installed" print the same words while meaning opposite things. Fixed by having the probe
   report what `meeting_detect::detect` itself sees running. A control proves the instrument works;
   it does not prove the sample was in the machine.

### Findings from the first real run

**Three prerequisites, and the screen only names the last one.** Getting from a fresh install to a
running streaming meeting needs a model installed, that model chosen *for meetings*, and a language
typed in — and only the third produces a message. The first two produce a provider that is
selectable and then refuses at `start`. Worth knowing before the next person tries it.

**The wrong Nemotron model is the one that looks obvious.** `nemotron-3.5-asr-streaming-0.6b` sorts
first and is unpinned, so *Install* on it answers *"has no pinned compressed size; refusing an
unauthenticated install"* — correct behaviour (KNEG-118), and an odd first impression. The
pinned one is `nemotron-speech-streaming-en-0.6b`.

**The language caveat pointed the wrong way** and was fixed in `af5e5dc`: it said *"Set one
below"* while rendering underneath the field it meant. `corti-realtime` has carried
`language_detection: false` since its client landed, so that sentence had existed for days without
anyone reaching a screen where it rendered.

### Still unchecked, and needs a person at the machine

1. **The offer window appearing during a real Teams call.** The signal is measured and the wiring
   is tested. Neither is a window on screen. Join a call and watch.

2. **~~A meeting recorded through `Local streaming model`.~~ Done, same day** — the live path
   works and the words arrive as spoken.

   **_Stop and transcribe_ was then run too, and found a defect.** The note saved, and said *"the
   whole-recording pass did not complete, so the saved transcript is the live one"*. The fallback
   working and disclosing itself is the good half; why it fired is the bad half.
   `transcribe_whole` built a `WhisperServer` directly, so it failed on any machine with a sherpa
   model selected — which is the documented one-local-engine state and the state this machine was
   in. Every meeting on such a machine had been saving partials. **Not caused by the streaming
   provider**: `meeting-stream:local` did it too, and has since `keep` was written. Fixed in
   `ebe715a` by routing through `dictation::local_engine`, the rule dictation already used.

   **Still open, and now a different check:** a note from a whole-recording pass that actually
   runs. The unit test proves the rule; it cannot prove a note.

3. **The same meeting with the streaming server killed mid-call.** Narrowed rather than open: the
   client's own behaviour is now covered by
   `a_server_that_dies_mid_session_reaches_the_caller_as_an_error`, which kills a real server
   mid-stream and requires the next `send_audio` to fail. What is unchecked is the rest of the
   chain — whether that error reaches `MeetingOutcome::Failed` and the screen rather than being
   turned back into an empty transcript somewhere above it.

4. **A streaming model installed through the screen.** `nemotron-speech-streaming-en-0.6b` was
   downloaded by `tools/model-pin/pin.mjs` on the command line, not by pressing *Install*. The
   install path is the one the Parakeet models proved; this model has never been through it.

---

## 2026-08-31 (later) — the first press of *Install*, and two things it found

Two by-hand checks run on the machine against a debug build. One passed, one failed, and the failure
is the more useful of the two.

### Verified

**A previously-uninstallable local LLM now installs.** `qwen2.5-1.5b-instruct-q5_k_m` is on disk at
**1,285,494,304 bytes**, which is the pinned length to the byte. That model was one of the eighteen
that downloaded in full and were then deleted for being 6.7–7.9% off a declared size, and it was the
worst offender of the small ones at 7.9%. So KNEG-101's arithmetic fix and KNEG-45's digest are both
proven on hardware for the first time: an exact length check and a SHA-256 both passed against real
bytes through the application, not through a test.

The `llama` sidecar installed alongside it, unattended, in the same run.

**Still unverified, and the file on disk does not show it:** what the row said. Nobody read
*checksum verified against the publisher's own* on screen, before the install or after it, and
nothing has rendered `VerifiedBy::StatedDigest` outside a dev fixture. That sentence is the whole
visible surface of KNEG-45 and it remains unseen.

### Findings

**1. No whisper model could be installed while a whisper model was in use.** Pressing *Install* on
`base` did nothing: no `ggml-base.bin`, no `.partial`, and no error the person at the machine could
act on.

`local_model_install` installed the server sidecar **unconditionally** before the model, and
`kw_sidecar::install` finishes by replacing the sidecar directory. `resume_last_used` had already
started `whisper-server.exe` out of that directory at launch — `tiny` was installed and remembered.
On Windows a directory holding a running executable cannot be removed. So the `?` returned before
the model was ever fetched.

Measured on this machine rather than assumed: `remove_dir_all` on a directory containing a running
executable fails with **`WinError 5`, Access is denied, on the `.exe` itself**. The evidence the
failed run left behind was a `sidecars/whisper.incoming` staging directory holding a complete,
verified, extracted copy of the sidecar that never got promoted.

The same run installed a GGUF successfully, which is what made the cause obvious:
`local_llm_install` has always guarded the sidecar install with `kw_sidecar::locate`, and the
whisper path never did. Fixed by giving it the same guard.

**Skipping loses nothing.** The unconditional call looked like a way to keep the sidecar current,
and never was — it can only succeed when no server is running, which is only the first install, when
there is nothing to refresh. Keeping a sidecar current after that was **KNEG-113**, a real gap and a
different one: the installed whisper sidecar dated from 2026-08-25 and the pinned archive had since
gained `bench.exe` and `command.exe`, so it was measurably behind and nothing would ever have said
so. **Closed 2026-09-01.** `install` now writes a `.kw-install.json` naming the pinned digest into
the directory it promotes, `Settings > Transcription > Local` reports whether the installed binary
is that build — `unknown` where no record exists, which is what this machine still reports — and an
**Update the server binary** button stops the server, replaces it and starts it again. See
`docs/ENGINEERING_LOG.md` § 2026-09-01 (KNEG-113). **The button itself has not been pressed on real
hardware**; see *Still unchecked* below.

**2. There is no chat, and two documents told a person to hold one.** The instruction "install a
local LLM and hold a chat" names a screen that does not exist. The application has thirteen views
and none of them is a chat; `config/ui-surfaces.json` has no such surface, and the chat agent is
phase 10 (KNEG-74).

The local LLM had one consumer then: **dictation cleanup**. To exercise a downloaded GGUF, choose
**This computer** and that model under `Settings > Cleanup & summaries`, then dictate. The dictation
starts the model (KNEG-724). If the model isn't installed, the page says that. The path was built and
only its name was wrong. Both instructions are corrected.

### Still unchecked, and needs a person at the machine

1. **The server binary refreshed from the screen (KNEG-113, added 2026-09-01).** The button exists,
   the freshness decision is tested and mutation-checked, and the Windows file-locking facts it is
   built on were re-measured on 2026-09-01 by
   `cargo run -p kw-sidecar --example running_exe_lock_probe`. The install underneath it was run
   against the real network the same day —
   `cargo test -p kw-sidecar --test real_install -- --ignored` downloads the pinned archive, and
   now also asserts the record beside the install names the pinned digest and that a junk
   `whisper.incoming` in the way is cleared rather than fatal. None of that is a press.

   This machine is the right one to press it on: `sidecars/whisper` still holds the 2026-08-25
   files and no record, so the row should read *not known whether this is the build this version
   pins*. With `tiny` resumed, press **Update the server binary** under
   `Settings > Transcription > Local` and confirm four things — the directory gains `bench.exe` and
   `command.exe`, the row turns to *the build this version of the application pins*, the week-old
   `sidecars/whisper.incoming` is gone, and a dictation still works afterwards.

   The fourth is the one that cannot be inferred: stopping and restarting the server around an
   install is exercised by nobody, because it is reachable only through an `AppHandle`.

---

## 2026-08-26 — chunks A–D, as far as one machine can go unattended

Windows 11 Pro 26200, AMD, `Speakers (Realtek(R) Audio)`, `Microphone Array (AMD Audio Device)`.
Debug build via `npm run tauri:dev`, `KNEGISWHISPER_LOG=info,knegiswhisper_lib=debug`.

### Verified

| What | Evidence |
| --- | --- |
| **A modifier-only chord starts and stops a real dictation** | `Control+Alt` injected through `SendInput`; `starting microphone capture device="Microphone Array (AMD Audio Device)" sample_rate=48000 channels=4` **66 ms** after the chord. Four presses, four alternations, two transcription attempts recorded. This is the link the hook probe had not reached |
| **Only the handled action is offered to the platform** | `keyboard hook installed accelerators=["Control+Alt"]` and `hotkeys registered live=1 total=5`. Before the fix this said `live=5`: four of them registered and dispatched nowhere |
| **The four unhandled actions are reported once, quietly** | Four `DEBUG nothing handles this action, so its hotkey was not registered` lines, one per action, and no warnings. A designed state should not shout on every launch |
| **The local model server is resumed after a restart** | `sidecar ready sidecar=whisper port=8178 pid=7788` → `resumed the local model server port=8178 model=tiny`. Commit `9f0f29d` written 2026-08-25, run for the first time here |
| **The resumed server actually transcribes** | A SAPI-synthesised WAV posted to `127.0.0.1:8178/inference` came back `{"text":" The quick brown fox jumps over the lazy dog.\n"}` |
| **Capture exclusion and non-activation, read back from the real window** | `capture_exclusion=Active { verified_by: ReadBack { api: "GetWindowDisplayAffinity", value: "WDA_EXCLUDEFROMCAPTURE" } } non_activating=Active { verified_by: "GetWindowLongPtrW(GWL_EXSTYLE) & WS_EX_NOACTIVATE" }` |
| **Both listeners are loopback-only** | `Get-NetTCPConnection`: `127.0.0.1:8201` (local API) and `127.0.0.1:8178` (whisper). `curl http://172.23.16.1:8201/v1/health` from the host's own LAN address is refused |
| **The local API refuses an unauthenticated caller, including on `/v1/health`** | 401 with no token, 401 with a well-formed wrong token. Nothing leaks a version string to an unauthenticated caller |
| **The CLI talks to the running application** | `knegiswhisper health` → `KnegisWhisper 0.1.0 is running (local API v1)`; `history list` and `notes list` both answer |
| **System audio captures real playback** | 192 000 samples, 2 ch at 48 kHz, 2.00 s, peak 1.0, mixed with a microphone track as 2 sources |
| **The keyboard hook fires once per press** | `keyhook_probe`: two injected `RightControl+RightShift` presses, two fires |
| **The real OS credential store works here** | New `credential_probe`: absent → written → `contains` agrees → read back identical → deleted → absent → a missing credential reports `NotFound` and not `NoBackend`. Every unit test uses `MemoryCredentialStore`, so `OsCredentialStore` — the only one the application uses — had never run under any check |

### Findings

**1. Sided modifiers were built and unconfigurable.** *(Fixed 2026-08-31, KNEG-35.)*
`crates/platform/src/keys.rs` handled `RightControl+Super`, `PLATFORM_SUPPORT.md` said "Built with
the same hook", and no accelerator a user could type reached it. `hotkey::MODIFIERS` had no sided
spellings, so `classify` saw `RightControl` as *the key*:

```
     RightControl+Super -> Standard { accelerator: "RightControl+Super" }
RightControl+RightShift -> Invalid { reason: "it names 2 non-modifier keys; a shortcut may have one" }
```

The first was handed to the system shortcut register, which is the one mechanism that cannot
distinguish sides. The second was refused with a message blaming the user's spelling for a missing
alias — the same shape as the `Ctrl` defect already recorded in `ENGINEERING_LOG.md`. Same class as
the four dead hotkeys: a capability that existed, was documented, and had no way in.

Both now classify as `ModifierOnly` and go to the hook. The spellings live in one table read by both
`Chord::parse` and `classify`, so the two cannot drift; `RightControl+D` is refused, because neither
mechanism can take a side *and* an ordinary key, and the refusal names both ways out. The same pass
found that both AltGr caution sentences had lost their line continuations and were shipping twenty
spaces mid-sentence — fixed, and now gated. See `docs/ENGINEERING_LOG.md` § 2026-08-31 (KNEG-35).

**2. The local API token file got no permissions of its own on Windows, and the comment saying
what it inherited was wrong on a real machine. Fixed 2026-08-31 — the measurement below is the
"before", and the "after" is at the end of this finding.** `discovery::restrict_file` was a no-op
under `cfg(not(unix))` and returned `Permissions::InheritedFromProfile`, with a comment reading
"the file inherits the profile directory's ACL, which normally grants this user and the
administrators group". `icacls` said otherwise — every entry inherited (`(I)`) and two of them
neither the user nor administrators. Measured three times on the same machine (2026-08-26,
2026-08-31, and again immediately before the fix landed), identical every time:

```
Jobbdator\CodexSandboxUsers:(I)(M,DC)
S-1-5-21-…-3839493994:(I)(M,DC)
NT AUTHORITY\SYSTEM:(I)(F)
BUILTIN\Administrators:(I)(F)
AzureAD\AxelKarlsson:(I)(F)
```

A member of that group could read the bearer token and drive the local API — notes, transcriptions,
deletions. Windows applied no DACL of its own, so the file was only ever as protected as the user
profile directory happened to be, and this measurement is real evidence that "happens to be" can
include trustees nobody chose.

**Corrected 2026-08-27 — the rest of this finding described the application hiding that fact from
the user, and that has since been fixed.** It used to read, present tense, that
`Permissions::is_as_expected` returned `true` for `InheritedFromProfile` and that
`Integrations > Local API` therefore warned only when `discoveryPermissionsAsExpected === false` and
otherwise stayed silent under a sentence naming trustees nothing had read — accurate when this
finding was written. Task 14 fixed it: the settings screen no longer carries
`discoveryPermissionsAsExpected` at all, and the desktop layer's own
`DiscoveryPermissions::is_confirmed()` replaced it. `kw_local_api::Permissions::is_as_expected()`,
which returned `true` for `InheritedFromProfile`, was deleted outright in the 2026-08-31 fix below.
Both the startup warning (`LocalApiRuntime::start`) and the two screens that render this state
(`Integrations > Local API`, `Integrations > CLI`) go through that one decision, and
`InheritedFromProfile` renders "Not independently restricted" with a caveat naming administrators
by name, on both. The line `is_confirmed()` draws is **checked versus unchecked**, not strict
versus lax — which is why the Windows state below passes it while `InheritedFromProfile`, which may
well be perfectly restrictive, does not.

**Closed 2026-08-31 (KNEG-34).** The DACL itself is now applied and read back, through
`kw_security::file_acl`, at all four call sites — the discovery file and its directory, and
`kw_sidecar::pid`'s record and directory. The grant is the process's token user,
`NT AUTHORITY\SYSTEM` and `BUILTIN\Administrators`, applied with
`PROTECTED_DACL_SECURITY_INFORMATION` so the profile's entries stop being inherited, then read back
entry by entry through `GetNamedSecurityInfoW`.

**Not owner-only**, which is a deliberate narrowing of what the fix claims: an administrator can
take ownership of any object and re-grant themselves, so excluding them is theatre, and the project
brief forbids attempting to bypass administrator controls. What was worth removing was the
*unexpected* trustees and the inheritance handing them down, and that is what "confirmed" now
means. The settings label still says an administrator can read the token.

After, from a real `discovery::write` into a directory under `%USERPROFILE%`, both paths measured
with `icacls` from outside the process:

```
C:\Users\AxelKarlsson\.knegiswhisper-acltest2
    AzureAD\AxelKarlsson:(OI)(CI)(F)
    NT AUTHORITY\SYSTEM:(OI)(CI)(F)
    BUILTIN\Administrators:(OI)(CI)(F)

C:\Users\AxelKarlsson\.knegiswhisper-acltest2\local-api.json
    AzureAD\AxelKarlsson:(F)
    NT AUTHORITY\SYSTEM:(F)
    BUILTIN\Administrators:(F)
```

Three trustees, no `(I)` on any of them, on both. `discovery::read` still succeeds afterwards, so
the application has not locked itself out. Two further facts came out of the same run:

- **The DACL survives `fs::rename` within one directory** — previously reasoned, now measured, and
  asserted by a `#[cfg(windows)]` test. The read-back in `discovery::write` was moved to *after*
  the rename regardless, because verifying the temporary described a path that no longer existed
  by the time the verdict reached the caller.
- **A file created inside an already-protected directory inherits exactly the three trustees but
  not `SE_DACL_PROTECTED`**, so it reports `StillInheriting` until the file's own DACL is applied.
  That is why both are still restricted rather than the directory being trusted to have covered
  the file.

**Two things this did not close. One has since been fixed, one is still open (KNEG-110, KNEG-111):**

1. **The verdict was a snapshot taken when the API starts — fixed the same day.** `local_api_status`
   reported what the write measured, and nothing re-read the DACL while the application ran. During
   this run a trustee was added to a protected directory by something outside the application,
   between the write's read-back and the next `icacls`, and the application would not have noticed
   until its next start. (That particular ACE was an artifact of the sandboxed harness the
   measurement ran under — it did not reproduce when `discovery::write` created the directory
   itself, which is what the application does — but the *general* fact that a protected DACL can be
   widened after the fact is real.)

   Closed by KNEG-110: `discovery::inspect` is the tail of `write` extracted, and both settings
   screens call it on every status request instead of reading a stored value.
2. **The `windows-latest` CI job is still off for every trigger but `workflow_dispatch`**, so none
   of this Win32 code is compiled by CI, let alone run. The pure classifier is, because
   `file_acl::classify` takes plain Rust facts and the measured DACL above is a fixture in its test
   module. The three Win32 calls are covered by two `#[cfg(windows)]` tests and by
   `cargo run -p kw-security --example dacl_probe`, and by nothing that runs unattended.

**3. `knegiswhisper history list` hides failures.** Fixed 2026-08-31. The table rendered
`id, when, provider, text`. A failed dictation has neither a provider nor text, so it printed as two
dashes and said nothing — while `/v1/transcriptions/list` returns `"status": "failed"` and a precise
`errorMessage`, which the dashboard does show. The information existed and the presentation layer
discarded it:

```
id  when                 provider  text
19  2026-08-26 09:51:11  -         -
```

Phase 6 is marked verified, and this was in it.

`status` is now a column, and a row with a reason gets a marked continuation line under it:

```
id  when                 status     provider  text
18  2026-08-26 09:50:02  completed  local     the quick brown fox jumps over the lazy dog
19  2026-08-26 09:51:11  failed     -         -
      ↳ provider returned 429
20  2026-08-26 09:52:40  cancelled  -         -
```

**Why the reason is not simply written where the text would go**, which is the cheaper fix and the
wrong one: `Dictation::fail` records a dictation that transcribed and *then* failed to paste with
the recovered text as well as the reason, because the words are the half worth keeping. Putting the
error in that cell would destroy exactly what the recovery exists for. `cancelled` came along free —
it had the same two dashes and was equally indistinguishable from a dictation that heard nothing.

**`history get` had the same defect, worse.** It rendered `data.text` alone, which for a failed row
is `""` — so the command exited zero and printed a blank line. It now prints the transcript when
there is one, keeping `history get 3 > note.txt` clean, and says what happened when there is not.

### Observed, worth knowing, not defects

- **`Control+Alt` is AltGr.** Warned about since 2026-08-31 (KNEG-37). On a Nordic, German or
  other AltGr layout, Windows generates left-Control + right-Alt for `@ $ € { [`, and the chord
  matches `EitherSide` on both. Injecting exactly that started a dictation. The chord fires on the
  *second modifier down*, so the documented rule that "an ordinary key held disqualifies every
  modifier-only chord" cannot save it — that rule catches a key already held, not one pressed
  afterwards. The shipped default (`Control+Super`) is unaffected by this one.

  Not fixable at the hook, so the fix is that something says so: the Shortcuts section carries a
  caution per colliding binding, and `hotkey_set` returns it the moment the hotkey is saved.
  `cargo run -p kw-platform --example altgr_probe` re-measures both halves — whether the layout has
  AltGr (`'@'` needs Control and Alt on this machine) and which chords the real matcher fires on the
  keys AltGr sends. That second half found **`Control+Shift` collides too**, which nobody predicted:
  AltGr's left Control lands while Shift is already held, so the chord completes before the Alt.
- **WASAPI loopback delivers nothing at all from an idle output device** — not silence, no
  callback. With nothing playing the probe reports `captured 0 samples … the callback never fired`,
  which is honest, but for meetings it makes "capture is broken" and "the far end was quiet"
  indistinguishable at the API. Worth handling explicitly in chunk E rather than discovering it in
  a recording.
- The speech gate refused synthesised speech played through the speakers
  (`no speech detected; nothing was sent reason=InsufficientSpeech duration_ms=4850`). The AMD
  microphone array almost certainly cancels its own speakers, which is what echo cancellation is
  for. Not evidence about the gate either way — it is why the microphone leg below still needs a
  person.

### Added by chunk E, and unchecked

Stage 1 (a meeting recorded, transcribed and saved) and stage 2 (detection and
the notification window) have both landed and **neither has been run by a
person**. The detection half already produced one measurement without a bench
check — `meeting_detect_probe` found `ms-teams.exe` on this machine, which is why
the Teams row in [PLATFORM_SUPPORT.md](PLATFORM_SUPPORT.md) is the only one that
says "seen to match". Everything else about chunk E is green tests.

1. **Record a meeting.** Play a video, start a meeting from `Settings > Meetings`,
   speak, stop. Confirm two transcript streams with the right source on each, and
   a note with the transcript and duration.

   Then, **with the speakers muted**, record a short one and read the sentence. As
   of 2026-08-31 (KNEG-38) the outcome names what each capture delivered, and the
   thing to check is that it says the right one of three: audible audio with no
   transcript (a fault), digital silence, or nothing delivered at all — which is
   what an idle output device produces and is therefore *both* "nobody else spoke"
   and "the capture did not work", stated as such rather than guessed at. All
   three branches are unit-tested against synthetic blocks; none has been read off
   a real meeting.
2. **A meeting longer than thirty minutes**, to prove the old in-memory cap is
   gone and the recording on disk is complete.
3. **Run `meeting_detect_probe` three times**: nothing open, the client open, and
   during a real call. Zoom's `CptHost.exe` and Webex's `webexmta.exe` are
   written and unverified, and the difference between the second and third run is
   the whole feature.
4. **Join a real Zoom or Webex call** and see the offer appear. Dismiss it, and
   confirm it does not come back while the call runs. Confirm nothing recorded.
5. **Screen-record the desktop while the notification window is up.** It must be
   absent from the recording and still visible on screen. That is the entire
   claim of the window role, and no test can make it.
6. **Look at where the window lands.** Bottom-right is computed from the monitor
   size and a margin, because Tauri does not expose the work area — so the
   taskbar is cleared by guess. The dictation overlay still sets no position at
   all, which is item 7 below.
7. ~~**Dictate while a meeting is recording** and check the tray tooltip, the
   overlay and the notification window all say something true at once.~~
   **Done, 2026-09-08.** The overlay and panel half was measured earlier that
   day; the tray tooltip was the piece left, and it is now read off the
   notification area through UI Automation: `KnegisWhisper` before any activity
   (the builder's initial value, so `set_tooltip` had not run),
   `KnegisWhisper - Recording a meeting`, then
   `KnegisWhisper - Recording a meeting and a dictation`, then back to
   `KnegisWhisper - Recording a meeting` when the dictation was cancelled. That
   last transition is the one worth having: it shows on screen what
   `the_two_recordings_do_not_overwrite_each_other` asserts in a unit test.
   Windows' own privacy indicator read `Microphone in use by: KnegisWhisper`
   over the same period, which is independent corroboration that a capture was
   open. See `docs/LINEAR_VALIDATION_2026_09_08.md`.
8. **Record a meeting through OpenAI Realtime**, with the key that exists on this
   machine. Nothing about it has touched a live service: the request shaping and
   the event grammar are fixtures, and a 401 from a malformed header would look
   exactly like a network failure until somebody tries.
9. **A meeting longer than an hour through OpenAI Realtime.** Sixty minutes is a
   hard server cap and the client rebuilds both sockets two minutes early. The
   transcript must carry `reconnects: 1` and must not have lost a sentence at the
   seam. This is the only provider where that path exists, and no fixture reaches
   it.
10. **Record a meeting through AssemblyAI Realtime**, with a real API key. The
    endpoint, the query parameters, the `Authorization` header carrying the raw
    key with no `Bearer` prefix, the `Begin`/`Turn`/`Error` message envelope, and
    above all whether a real `Turn` frame carries a `speaker` field at all, are
    all read from public documentation and unconfirmed against a live socket --
    see docs/PLATFORM_SUPPORT.md. The capability table's `speaker_labels: true`
    for this provider rests on the last one.
11. **Record a meeting through Deepgram Realtime**, with a real API key. Same
    shape of gap as AssemblyAI: the endpoint, the query parameters (including
    whether sending `detect_language=true` actually makes the server
    auto-detect, versus falling back to some undocumented default), the
    `Authorization: Token` scheme, and whether the *first* word's speaker in a
    `Results` message is a safe stand-in for the whole message, are all
    unconfirmed against a live socket.
12. **Record a meeting through Corti Realtime**, with a real tenant, environment
    and credential. This is the one call that would tell us the most: the
    OAuth2 token exchange reuses code already tested for batch Corti
    transcription, so a live call would not be its first evidence -- but the
    socket wire underneath it (the endpoint path, the message envelope, and
    most of the session-config block) was invented outright, with no vendor
    documentation anywhere to check it against. A live connection here is the
    *first* evidence of any kind for that wire, not a second opinion on a
    documented one, and the most likely single outcome is a rejected handshake
    or a response nothing in this client recognises.
13. **Start a meeting on each cloud provider and confirm that a provider-reported
    failure is visible to the person in the room, not only in a log line.**
    **The code half closed 2026-08-31 (KNEG-79); the by-hand half below has not
    been done and is why this item stays here.**

    What used to be true: all four socket clients read a provider error frame,
    logged it with `tracing::warn!("the provider reported an error")`, and
    continued -- none of `connect`, `send_audio` or `finish` ever returned an
    `Err` because of it. A server that accepted a malformed session-config
    frame, kept the socket open and never emitted a transcript let a meeting
    "complete successfully" holding an empty transcript, evidenced only by that
    one background log line. The user-visible shape was
    `MeetingOutcome::NothingTranscribed` -- the same outcome a genuinely quiet
    room produces.

    What is true now: all four record into `kw_meeting_core::fault::SessionFault`
    -- an error frame, a close frame's code and reason, a dead transport, and a
    first frame that will not parse -- and both `send_audio` and `finish`
    consult it, so a provider that says something is wrong ends the meeting as
    `MeetingOutcome::Failed` carrying the provider's own sentence and which of
    the two sockets it came from. `stop()` also no longer returns early on a
    pump failure, which used to leave the screen stuck on "Recording" with no
    working button. A provider that reports nothing and simply produces no
    transcript still reaches `NothingTranscribed`, and `labels.ts` says so.

    **What still needs a person, and it is the whole point of the item.** Three
    of the four clients have never met a real provider error, because no key for
    AssemblyAI, Deepgram or Corti exists on any machine this project has
    touched. The wiring is covered by two tests per socket module -- a fault
    recorded by hand into the session cell, then `send_audio` and `finish` asked
    what they do about it -- and that is a test of this application, not of any
    provider. Start a meeting on each cloud provider, provoke or wait for a
    refusal, and confirm the sentence on screen names what the provider said.

    Closed separately the same day (KNEG-95): the same failure is no longer
    **silent while the meeting is running**. A fourth `MeetingState` changes the
    indicator to "live transcript stopped — still recording" and puts the
    provider's sentence on `Settings > Meetings`, and the recording deliberately
    keeps going.

    **That half needs a person too, and it is the cheaper of the two, because it
    needs no key.** Start a meeting on `openai-realtime` with something wrong
    with it, wait, and watch three things: the notification window's second line
    changes to "live transcript stopped — still recording" within a second or
    so, the timer keeps counting, and `Settings > Meetings` names what the
    provider said. Then press Stop and confirm a note is still saved from the
    whole-file pass. What that proves and nothing else does: the announcement
    fires from inside the pump's own task, and `announce_transcript_ended` takes
    an `AppHandle`, so nothing outside a running application can reach it.
14. **A meeting with system audio on and nothing playing (KNEG-586).** Start a meeting with
    system audio on and nothing playing, speak for a minute, then end the application from Task
    Manager. On the next launch, **Recover** it: the minute of microphone audio must be in the
    recording, short by at most the last second. Before 2026-12-08 it came back as a 44-byte
    file. Then a second meeting: speak for a minute, start a video at a noted time, stop
    normally, and play the recording. The video's sound must start where it started, within
    about a second; before, it was placed at the beginning. Both are tested on synthetic
    blocks only (`crates/audio-core/src/meeting.rs`). A real idle loopback, and a real stall
    of a playing one, have not been recorded.
15. **Another sound output during a meeting (KNEG-733).** Start a meeting with system audio on
    while a call or a video plays through the speakers. Connect headphones, so that Windows plays
    through them instead, and go on for a minute. Disconnect them, go on for another minute, then
    stop. The recording and the note must have the others in all three parts, with at most a second
    or two missing at each change and everything after it in its right place, and the level for the
    others on Meetings must move again soon after each change. Then a second meeting, started while
    the speakers are the default in Windows and chosen by name in the call app. While it records,
    make another output the default: the call must still be recorded, also after you change the
    sample rate of the speakers in Windows. In a third, take the headphones out and put them back
    while nobody talks, and change the output's sample rate in Windows while nothing plays: the
    others must be recorded after each. In a fourth, disconnect the only output for a minute while
    it records: the meeting window must say that the sound output isn't being recorded, take it back
    afterwards, and the note must give the time. Tested with simulated devices only.
16. **A full disk during a meeting (KNEG-736).** With a test profile on a small virtual disk, fill it
    while a meeting records. The meeting window (also when it was minimised), Meetings and Home must
    say that the audio isn't being saved. Free some space: the meeting window and Meetings must say
    how much is missing, and after Stop the note must name it. Then press Record on a meeting offer
    with room for less than five minutes: the offer must stay and say why. Tested with made-up write
    errors only.
17. **A call on the output for calls (KNEG-752).** Connect a headset. In Windows' Sound control panel,
    make the speakers the default device and the headset the default communication device. Start a
    meeting with system audio on and join a call that plays on the headset, while a video plays on
    the speakers for part of it. Both must be in the recording, each once. Also listen to the headset
    before and after Start: recording it must not change how it sounds, which is not known for a
    Bluetooth headset. Then choose a third output by name in the call app and let nothing else play.
    After about two minutes, Meetings and the meeting window must say that there is no sound from the
    others. Make that output the default: both must take it back once somebody talks. Tested with
    simulated devices only.

### Still unchecked, and needs a person at the machine

Nothing here needs a developer. All of it is buttons, one sentence spoken aloud, and a restart.

1. **Speak into the microphone — done 2026-08-28, and the leg this item was written for is
   closed.** Dictation into Notepad produced correct text repeatedly, in the real application
   window, on both `whisper-tiny` and the installed Parakeet model: microphone → speech gate →
   transcription works. (Incidental, and worth keeping: on this hardware Parakeet was correct every
   take where `tiny` gave *"the lace dome"* and *"the quick plan forks"*.)

   **What is still not done, and it is the careful half.** The same dictation **in VS Code** —
   only Notepad has been used — and watching that the caret never leaves the target window. See
   KNEG-47, which carries both.
2. **Check the clipboard survives.** Copy `KEEP ME` first, dictate, then paste. You should get
   `KEEP ME` back.
3. **Store a provider key** under `Settings > Providers`, press Save, and run the connection test.
   The credential store itself is verified; what is not is the screen, the write-only input, and
   `probe_providers` against a live service. This is chunk A's whole claim and no person has
   exercised it.
4. **Switch dictation cleanup on** under `Settings > Intelligence` and dictate. Chunk B's claim is
   that the tidied text comes back; nobody has read it.
5. **Install a local LLM** under `Settings > Local models`, use it, and leave it idle for five
   minutes to see it stop. Sizes reach 5.9 GB — the smallest is the point of the check, not the
   largest. **Note, 2026-08-31:** the smallest models were never the broken ones. Eighteen of the
   thirty-five had a declared size 6.7–7.9% off the real file and were deleted after downloading in
   full; every model that matched was one of the small `lfm2*` or Gemma QAT builds. Doing this check
   with `lfm2.5-230m-q8_0` would have proved nothing about the other eighteen — see item 7 under the
   2026-08-28 round-two list.
6. **Press `Control+Super`** once with the default restored, and watch what the Start menu does to
   focus while a dictation is running. The hook deliberately does not consume the keystroke, which
   is the right choice and has a consequence nobody has looked at.
7. **Look at the overlay.** Position, size, and whether it says anything useful. Nobody has looked
   at it once.

### Added by Task 16 (the updater and its notification window), and unchecked

Deliberately not run by hand in this session: launching the actual dev build would leave a real
window and a running process on a machine other agents' Rust builds share right now, and this
checkout's own history already has one story about a stray `knegiswhisper-desktop.exe` from a
launched GUI locking the binary and breaking the next build (see the `[[bin]]` comment in
`apps/desktop/src-tauri/Cargo.toml`). Everything below is green tests and a read of the code, not a
person at the machine.

1. **Open Settings > Diagnostics in an installed v0.2.0 build.** Confirm
   "Check for updates automatically" is on by default. Press "Check for updates".
   Against the newest published release, expect "Up to date"; the repository is
   public (checked 16 November 2026). Confirm "Last check"
   shows the result and the button re-enables. No public key is needed.
2. **Exercise the automatic check by hand.** With the switch on and no previous
   automatic attempt, confirm a due check runs 15 seconds after launch. Inspect
   "Last automatic check". Restart within 24 hours and confirm no automatic request
   is sent. Leave the app running for its hourly due decisions and confirm those
   decisions send nothing until due. Turn the switch off and confirm only the
   manual button sends a request. A failed automatic check must show no window.
   The once-a-day rule is unit-tested with invented data, not exercised in an install.
3. **Check a real newer published release, including a prerelease.** The app's
   request to `GET https://api.github.com/repos/Knegis/KnegisWhisper/releases?per_page=30`
   has never run. The list response shape (`tag_name`, `draft`) is believed from
   GitHub's documentation. Confirm the newest valid semver wins, drafts are skipped,
   and the notice and Diagnostics show the same version. The repository needs to be
   public; unauthenticated repository and release requests returned 404 on 2026-11-13.
   An authenticated request to the old latest-release endpoint returned `tag_name`
   `v0.1.1` on 2026-11-10; that did not exercise the list request.
   Confirm "Open release page" opens the tag page built by Rust and "Dismiss"
   closes the notice. After either action, the automatic check must not show that
   version again in the session. A manual check must still show it. No install has
   shown the notice for a real release; URL building is unit-tested with invented data.
4. **Screen-record the desktop while the notice is up**, the same claim as item 5 for
   the meeting notification above: it must be absent from the recording and visible on the real
   screen. It reuses the identical `overlay::apply_treatments` call, so this is expected to pass, but
   nobody has looked.
5. **Inspect the release workflow's output with the unsigned override.** Confirm
   `tools/release/unsigned.json` disables `createUpdaterArtifacts` and the release
   contains the installer and `SHA256SUMS.txt`, without updater artifacts or signatures.
   A future signed download still needs the keypair procedure in `docs/SECURITY.md`,
   signature verification and a separate by-hand signed-artifact build. A build with
   artifacts enabled and no signing key remains untested; the update check needs no key.

### Added by chunk F (calendars), and unchecked

On 2026-11-13 a development build carrying the app-owned values connected a personal Google
account and a personal Outlook.com account and synced them. The rest of the calendar evidence is
unit tests and dev-fixture screenshots.
[R12 in the provider runbook](CALENDAR_PROVIDER_SETUP.md#r12-owner-real-account-checklist)
is the full owner procedure and evidence format, and records those runs. All checks below
remain unchecked, because each covers more than has been run.

- [ ] One-click Connect in Settings > Calendar with no Advanced values: Google Calendar,
  personal Outlook.com and Microsoft 365 work accounts (R12.1, 4, 7, 8). Google and personal
  Outlook.com connected in a development build on 2026-11-13. The work account stopped at its
  tenant's administrator-approval screen. Refresh, reconnect, denial and a release build are
  untested.
- [ ] Selected-calendar snapshots over [now - 24 hours, now + 30 days): Google expanded
  `events.list` and Outlook Graph v1.0 `calendarView`, including a recurring occurrence on a
  non-default calendar; interrupted paging keeps that calendar's cache (R12.2, 6).
- [ ] Meetings-open sync obeys the five-minute per-provider throttle; Sync now works;
  launch, focus and idle cause no calendar requests (R12.3).
- [ ] Upcoming and event picker: built and fixture-tested, still unverified against real accounts (R12.2).
- [ ] Recording calendar link and all save/recovery paths: built and fixture-tested, still
  unverified against real accounts (R12.5).
- [ ] Apple Calendar still reads Unsupported (R12.9).

### Added by chunk G (media import), and unchecked

1. **Import a local audio file and a local video file** through `Notes > Upload`. Confirms ffmpeg
   actually strips both to 16 kHz mono WAV on this machine, that the resulting note is transcribed
   by whatever provider is configured. The path-character half of this item is **answered as of
   2026-08-31**: `ffmpeg` handles a space and a non-ASCII character in the input path, the output
   path and its own directory, so the pipeline does not inherit whisper's constraint. What remains
   is the rest of the item — that a real file lands as a real note.
2. ~~**Paste a URL and import it.**~~ **Withdrawn on 2026-08-27, not performed.** URL import was
   disabled before anyone ran this check: `media_import_url` is no longer a registered command and
   `Notes > Upload` has no URL field, so there is nothing to paste into. Struck rather than deleted,
   because "nobody checked it" and "it cannot be checked" are different states and this file exists
   to tell them apart. If the entry point is ever re-opened, this item comes back — and it should
   then also confirm what the withdrawal was about, which the original wording did not reach: that
   a hostname resolving to a private address only at connect time is refused, and that a redirect
   into a private address is refused.  See `docs/NETWORK_BOUNDARY.md`'s "SSRF guards for URL
   import".
3. **Import an OpenWhispr `transcriptions.db`** through the same screen and confirm the source file
   is unmodified afterward, the report names what was copied and what was dropped per table, and no
   credential value appears anywhere in the report. **Run 2026-11-02 (KNEG-90), measured by
   instrument and not seen by the owner:** a debug build of `dev` at `f02829f` in a disposable
   profile, through the real button and file dialog, against a byte-identical copy of a real
   database. `transcriptions.db` and its `-wal` came through unchanged by SHA-256; the `-shm` did not
   (7 of 32,768 bytes, all in SQLite's wal-index header, and a plain `node:sqlite` read-only open
   changed the same 7). All 16 tables in the report matched the source and the screen, with nothing
   skipped. The source's two token tables were empty, so the credential half had nothing to find and
   proves nothing about real tokens. Tables outside the copy plan go unmentioned. The `-shm` change
   and the unnamed tables are KNEG-507.
4. **Kill the application mid-import** (a local file — the URL half of this item went with item 2)
   and restart it. Confirms whether an orphaned per-import scratch directory is left behind — a
   known, disclosed gap with no startup sweep.

### Added by Task 12 (`Notes > Upload`'s file pickers), decided in code and unchecked on hardware

A code-review finding: `pick_import_file` opens a real dialog and hands the chosen path *back to
the renderer*, which passes it as a plain string to `media_import_audio`, `media_import_video`, or
`import_openwhispr` on a later click. Those three commands used to read whatever path they were
called with — nothing confirmed it was the one the dialog returned.

**Decided (KNEG-80), by capability rather than by fusing.** `commands::DialogGrants` records the
exact string `pick_import_file` returns and holds its file open, and those three commands authorise
against both; a path no dialog produced is refused before anything opens the file. Fusing pick and
import into one atomic command the way `note_export_to_file` fuses pick and write was the other
direction and was not taken: it fights this screen's pick-then-review-then-confirm flow, which a
single-click save does not need. The grant lasts as long as the screen can use the file, for the
reasons in `docs/SECURITY.md`'s Webview section. This item is therefore no longer a decision to
make; only the checks below remain.

1. **Confirm the restriction with a real compromised-renderer simulation** — from the running
   application's devtools console, call the command directly (bypassing the picker) with a path
   never returned by `pick_import_file`, e.g. a credential file or another user's document, and
   confirm it is refused rather than read. A test in `apps/desktop/src-tauri/src/media/tests.rs`
   makes this call for all three import commands through a mock window. It hasn't been made in the
   real one.
2. **Confirm the picker still works end to end, and that retry does.** Pick an audio file, let the
   import run, and — separately — pick a file, cause the import to fail (an ffmpeg not yet
   installed will do), and press Import again on the same path. The second attempt must be
   accepted; a grant that did not survive a retry would break a flow that works today.
3. **Eject a USB stick after choosing a file on it**, with the application still running: after the
   import has finished, after choosing a file and leaving the page, after choosing a file and pressing
   F5, after choosing a file and then closing the window, and after choosing a file on this computer in
   its place. Windows must let the stick go each time. While its file is still selected on the page, a
   refusal is expected. Then import a large recording, delete it for good in Explorer and check that
   the drive's free space goes up. The tests show that the application drops its hold on the file, not
   that a drive lets go.

### Added by chunk H (MCP and CLI screens)

On 2026-09-07 the official Python MCP SDK 2.2.0 connected to the compiled stdio
server against an isolated Windows desktop profile. Initialization negotiated
`2024-11-05`, 23 tools were listed, and note creation/export, history search,
status/models and a local fixture transcription returned real data. Both CLI and
MCP screens were visually inspected and displayed the same permissions readback
and administrator caveat. Detailed scope is in [CLI_MCP_WORKFLOWS.md](CLI_MCP_WORKFLOWS.md).
This establishes SDK interoperability; it does not validate every editor's setup.

Still unchecked:

1. **Run `knegiswhisper` against a machine where the local API is off**, and confirm the CLI's
   error is the one the screen would predict rather than a generic connection failure.

### Added by Task 20 (the SSRF boundary fix)

The repeatable host-dependent probe is
`cargo test -p kw-network-policy --test live_boundary -- --ignored --nocapture`. It discovers the
active private IPv4 interface, drives real HTTP and a TLS ClientHello to listeners on that
non-loopback address, and verifies that every non-self-hosted purpose refuses the private targets
before a request can be built. Ordinary test runs skip it because it opens listeners on the host.

1. **Point a self-hosted transcription or inference endpoint at a plain-HTTP server on the local
   network** (not loopback) and confirm it still works — the exemption this fix was careful not to
   narrow. This is the one thing that would be a regression nobody wants: a legitimate self-hosted
   setup silently refused.
2. **Point the same self-hosted setting at `https://<a private LAN address>/`** and confirm it also
   works — the new capability this fix intentionally added (HTTPS to a private host, for the
   self-hosted purpose only).
3. **Configure a cloud provider's custom-endpoint field to a private or loopback address**
   (`http://127.0.0.1/`, `https://169.254.169.254/`, `https://localhost./` with the trailing dot)
   and confirm each is refused with a message naming the host, for every purpose that is not
   self-hosted. The unit tests exercise `is_private_host` directly; nobody has driven a real
   `reqwest` call at a real listening address on this specific machine to confirm the refusal
   happens before any byte leaves the process.
4. **Confirm CGNAT and `0.0.0.0/8` addresses behave as documented**: refused for a cloud provider,
   admitted in the clear for the self-hosted purpose. The probe checks both policy decisions. It
   does not claim network reachability unless the validation machine actually owns a route and a
   peer in those ranges; manufacturing that topology would test Windows routing, not this boundary.

### What this run changed on the machine

- `transcription.localModel` was set to `tiny`, which is exactly what pressing **Use for dictation**
  writes. Left in place: it is what makes dictation work at the next launch, and it is what let the
  resume path be checked at all.
- `hotkey.dictation` was `Control+l`, changed to `Control+Alt` to exercise the hook, and **restored
  to `Control+l`**. It must not be left as `Control+Alt` on this keyboard — see AltGr above.
- Two failed transcriptions (ids 18 and 19) are real records of these attempts and were left alone.
- The database was copied before any of it.

---

## 2026-08-28 (later) — round two: cleanup proven, Parakeet proven, two defects

Same machine and build. Four items were outstanding; all four were exercised.

### Verified

| What | Evidence |
| --- | --- |
| **A dead local server repairs itself *when the button is pressed*** | The four failing dictations were a port held for a process that had gone. After the fix, *Use for dictation* started a real server and dictation worked. The link exercised is the button, and only the button: `start_model` learnt to health-check the recorded port and nothing else did, so dictating and importing still failed against a dead port until 2026-08-31 — see KNEG-96 |
| **The chat connection test passes** | `openai/chat pass — replied "OK"`, with the same key that produced `400 Unsupported parameter: 'max_tokens'` before the probe was taught to ask `params::shape_for` |
| **Dictation cleanup genuinely changes the text** | Proven with Parakeet, below. The first attempt could not tell, and the reason is worth keeping |
| **The Parakeet selector works end to end** | Installed the CLI and `parakeet-unified-en-0.6b` through the screen, selected it, and dictated through it. The runtime had been proven by a test; the screen, the commands and the engine switch had never been used by anyone until now |
| **Parakeet transcribes better than `tiny` on this hardware** | Same sentence, four takes. `tiny`: *"the lace dome"*, *"the quick brow fox"*, *"the quick plan forks"*. Parakeet: the sentence, correctly, every time |

**How cleanup was finally settled, and why the first attempt failed.** The A/B this file
prescribed — dictate a sentence with filler words, cleanup off then on — could not work on
`whisper-tiny`, because **whisper strips fillers itself**. All four `tiny` takes came back with no
"um" and no "you know" whether cleanup was on or off, so the comparison measured nothing. The test
was designed without accounting for the transcriber, which is the same mistake as trusting a probe
that verifies less than it looks like.

Parakeet does not strip them, which turned the same experiment into a clean one:

```
spoken:   "um, so the quick brown fox, you know, jumps over the lazy dog"

Parakeet, cleanup off:  "So the quick brown fox, you know, jumps over the lazy dog."
                        "So, you know, the quick brown fox jumps over the lazy dog."
Parakeet, cleanup on:   "So the quick brown fox jumps over the lazy dog."
                        "So the quick brown fox jumps over the lazy dog."
```

The filler survives with cleanup off and is gone with it on, twice each. **Cleanup works.** The
lesson is the more useful part: an A/B is only a test of the thing you changed if nothing else in
the pipeline is doing the same job.

### Findings

**1. Install reported no progress, so a 631 MB download looked like a dead button.** Pressing
*Install* on a Parakeet model produced no visible change. The progress line existed but rendered
once, near the top of the whisper block — far above the control that started it, and off screen.
`InstallProgress::Model` already carries the model id, so the line now renders on the row whose
button was pressed, for both engines. Fixed.

**2. `keep_raw_text` was opt-in with nothing to opt in with.** Fixed 2026-08-31.
`kw_app_core::dictation` stores the pre-cleanup transcript as `Transcription.raw_text`, but only
when `keep_raw_text` is true and only when it differs from the cleaned text — which would answer
"did cleanup change anything" exactly, and permanently. It is hardcoded `false` at
`apps/desktop/src-tauri/src/dictation.rs`, under a comment calling it opt-in. There is no setting,
no command and no UI, and nothing renders `rawText`, which is already in the IPC type and in
history. Had it been reachable, this run would not have needed a second transcriber to answer the
question. Same class as the four hotkeys that registered and dispatched nowhere: a capability that
exists, is described, and has no way in.

Now reachable. Keeping the raw text moved from a `bool` fixed when `Dictation` was built to
`History::keep_raw_text`, asked of the sink per dictation — the same shape `History::enabled`
already had, and the reason a change now applies to the next thing said rather than after a
relaunch. `Settings` key `history.keepRawText`, off by default, with the toggle and the second line
on `Dictation`'s History section. The trait's default is `false`, so an implementation that does not
answer keeps one copy rather than two: a second copy of a person's speech is opted into, never out
of.

**Still unchecked:** nobody has switched it on and dictated. Turn it on, dictate a sentence with
filler words through Parakeet with cleanup on, and confirm the row shows both versions — and that a
dictation cleanup did *not* change shows only one.

**3. `history.enabled` was the same defect one row down.** Fixed 2026-08-31.
Not found by this run — found by fixing finding 2 and then reading the three controls the History
section offered. `DbHistory::enabled` is read before every row is written and defaults to on, and
there was no command, no IPC wrapper and no control anywhere: the only way to stop the application
writing down everything dictated was to edit SQLite by hand. Meanwhile the screen offered *Clear
history* and, as of finding 2, a toggle that stores **more** of it. Third instance of one pattern —
the four hotkeys that registered and dispatched nowhere, `keep_raw_text` above, this — and each time
the tests passed, because a test can set the value directly.

Surface only, and that was checked before any of it was written: `Dictation::write_history` in
`kw_app_core` gates every write on `enabled()`, `DbHistory` is the only production implementation of
`History`, and every other `transcriptions::record` call site is a test. Nothing bypasses the
switch. `history_enabled` / `history_set_enabled`, and a toggle above the keep-raw one — which is
now disabled while history is off, because with no rows being written there is nothing for a second
version to go on. Switching history off stops new rows and removes nothing; the row's detail text
says so in both states rather than leaving it to be discovered next to a button called *Clear
history*.

**Still unchecked:** nobody has switched it off and dictated. Switch it off, dictate, and confirm no
new entry appears and the entries already listed are untouched. Switch it back on and confirm the
next dictation is written without a relaunch — the sink reads the setting per row, so it should be.

**The pattern is now gated, and the gate found a fourth instance immediately (2026-08-31,
KNEG-104).** `tools/settings-audit/scan.mjs` enumerates every settings key the backend reads and
fails when one of them names no `#[tauri::command]` that writes it, when that command is
unregistered, or when the screen it claims never calls the writer. The fourth:
`meetings.detect` — the allow and deny lists deciding which applications count as a meeting — had
the command, the registration, the IPC wrapper and a dev fixture, and **no control on
`Settings > Meetings`**. Found by the gate rather than by anyone reading a screen, which is the
first time that has happened for this defect class. **Fixed on 2026-08-31 (KNEG-114)**: the two
lists are edited in the Detection section, under the running applications they act on, and the
gate's backlog is now empty. Breaking the new control on purpose is what showed the check had
been satisfied by an *import* since it was written — tightened, and the tightening in turn caught
red-handed inventing an unreachable setting, because `IntegrationsApi.tsx` calls its wrapper by
reference. See `docs/ENGINEERING_LOG.md` § 2026-08-31 (KNEG-114).

**Driven for the first time on 2026-09-08, and one sentence about it was wrong.** The control and
the command had still never been exercised by anything. Both are now: `notepad.exe` typed into
*Also count as a meeting* appeared in the detection list within one poll as
`A program you listed - notepad.exe`, `inCall: false`, `signal: "none"`; the deny list removed it
again; both persisted and read back. **No offer window appeared, and that is correct.**
`watcher::consider` filters to `Detected::in_call()`, and a user-listed program is given
`CallSignal::Microphone` only when it is actually holding a capture session. So KNEG-114's closing
note - and the checklist item taken from it - promising an offer *"within five seconds"* for any
process the user lists is wrong for a listed program that is not capturing audio. The escape hatch
is real for the case it was written for, because a Zoom in a call does hold the microphone; it is
the "any process you have running" phrasing that overstates it. Corrected here rather than left to
be rediscovered.

### Added by the live Teams meeting, same day

**Verified:** `meeting-stream:local` produces a **live** transcript during recording, not only a
final one. Detection reported Teams as open-but-not-in-a-call *during an actual call*, which is the
honest answer and also the whole capability for that client -- Teams runs the call inside
`ms-teams.exe`, so no child process appears for the process-table detector to see. Filed as
**KNEG-94** (mic listener over `IAudioSessionManager2`), with a calendar cross-check noted as the
possibly cheaper half.

**Repeated on a second real Teams call, 2026-08-31**, with the same result and no offer window. Two
independent calls is what turns "it did not fire that time" into a property of the mechanism, and it
is the reason KNEG-58's Teams row was closed as *cannot fire* rather than *unverified* -- a
distinction worth having, because the two look identical from a bench run and only one of them is
worth another attempt.

**Superseded on 2026-09-01.** *Cannot fire* was true of the process table and only of the process
table. `mic_users_probe` measured a different mechanism the same week: `ms-teams.exe` holds a
capture session during a call and holds none while the client sits idle, controlled both times.
Teams is now offered on that signal — see item 6 in the open-questions list below for the runs
and the limits. The two calls above are still the reason nobody wasted a day inventing process
names.

**`openai-realtime` cannot connect at all: the beta API shape was retired.** Its first live use
was closed on both sockets within milliseconds:

```
The Realtime Beta API is no longer supported. Please use /v1/realtime for the GA API.
invalid_request_error.beta_api_shape_disabled (code 4000)
```

The endpoint was already `/v1/realtime`, so the `OpenAI-Beta: realtime=v1` header was what selected
the retired shape. It is no longer sent. **Believed, not verified**: no live call has confirmed the
client works without it, only that it fails with it, and whether the GA shape also renames
`transcription_session.update` is unknown to this build. A further mismatch will now arrive as the
provider's own close reason.

Worth noting what this cost: the client was written against documentation, marked *written against
fixtures, no live call* in the manifest, and shipped correct-for-its-time. The failure was not a
coding mistake. It is what "unverified" means, and it took ten minutes of a real meeting to find.

**Removing the header was right, confirmed nine minutes later**: the socket opened and stayed
open. The same attempt named the next mismatch, which is the method working --

```
Invalid value: 'tra...ate'. Supported values are: 'session.update', 'session.close',
'input_audio_buffer.append', ...
```

`transcription_session.update` became `session.update`; the session events gained `session.created`
/ `session.updated`, and the client now accepts both spellings. `input_audio_buffer.append` is
still valid, so the audio frames were never the problem. **The session payload is still
unconfirmed** -- the server has objected only to type names so far, and guessing at a nested shape
is harder to read back from an error than a wrong name, so it was left alone.

Then `Missing required parameter: 'session.type'.` -- GA wants the session object to name itself
`transcription` even though the endpoint already carries `intent=transcription`. Added.

Then `Unknown parameter: 'session.input_audio_format'.` -- a different kind of answer from the
three before it. Those were names; this one says a field that had always sat at the top of
`session` is not known there at all, which means the audio family has moved and
`input_audio_transcription` and `turn_detection` are its siblings. All three were relocated under
`audio.input` in one step rather than one per round trip: relocating one and leaving two behind
would buy two more meetings' worth of attempts to learn what that message already implies. The
sample rate now comes from the session config, already checked against the capability table, rather
than a constant that could disagree with the audio being sent. **Inferred as a group and not
verified.**

**It works.** The sixth attempt transcribed a real meeting through `openai-realtime`, microphone
and system audio, live. The `audio.input` shape inferred as a group was right. This is the first
cloud meeting client in this project to meet a real server, and `meeting-stream:openai-realtime`
moves from *written against fixtures* to verified in the manifest and in
`docs/PLATFORM_SUPPORT.md`.

Five round trips, each about two minutes, each ending in the server naming the next thing. None of
it would have been possible before the close reason was kept.

**What this says about the other three.** AssemblyAI, Deepgram and Corti are in exactly the state
this client was in yesterday: written from documentation, covered by fixtures, marked *no live
call*. Every single one of the five faults here was a shape that had been correct when written and
had since changed or been misread — not one was a coding mistake, and not one was catchable by any
test in this repository. The fixtures still pass. They passed the whole way through.

**The honest-failure message works at Stop.** The fourth attempt ended with *"Nothing was
transcribed — no speech was recognised, or the provider returned nothing. The recording is at
…\meetings60828-135901.wav."* That is the right sentence: it does not claim success, it does
not blame the user, and it says where the audio is. The gap that it arrived at Stop rather than at
second zero was **KNEG-95**, and it closed on 2026-08-31 — see below.

**And the more serious defect it exposed: a meeting whose provider dies at second zero looks
exactly like one that works.** Both sockets closed immediately; the application reported
**Recording**, kept the indicator up, captured both streams for as long as it was left running, and
said nothing. One `DEBUG nothing is consuming the meeting audio` per second was the only trace.
`Incoming::Failed` was logged and never surfaced -- the cross-cutting gap `BUILD_PLAN.md` recorded
for all four cloud clients -- and `pump`'s error sat in a `JoinHandle` nobody awaited until Stop.
Filed as **KNEG-95**, High.

**Half of that is fixed as of 2026-08-31 (KNEG-79), and it is the half at the end of the meeting.**
All four clients now record a provider fault and both `send_audio` and `finish` return an `Err` for
it, so this meeting would have ended as *"The recording is at ... but the meeting could not be
transcribed: openai-realtime accepted the connection and then stopped transcribing: on the system
audio stream the provider reported: The Realtime Beta API is no longer supported."* -- five faults
in one attempt rather than five attempts. `stop()` also stopped returning early on a pump failure,
which had left the runtime idle while the screen said "Recording" with no working button on it.

**The other half closed later the same day (KNEG-95), once the decision it needed was made:** carry
on recording, and say so. A dead provider now changes the indicator to *"live transcript stopped —
still recording"* within the second it happens, and `Settings > Meetings` carries the provider's own
sentence plus what happens next — the recording continues and Stop still transcribes the whole file.
The recording is left running on purpose: the WAV is what saved this session, and stopping it to
report a dead provider would destroy the valuable half to fix the misleading half.

**Neither half has been driven by a real provider fault since.** The wiring is what the tests cover,
and a test of this application is not a test of a provider. The by-hand check that would settle both
is in item 13 above, and the cheaper half of it needs no key: start `openai-realtime` with something
wrong with it and watch the indicator change while the timer keeps counting.

### Still unchecked, and needs a person at the machine

1. **`Settings > Meetings`, re-read** — still carried over from an earlier paste. AssemblyAI and
   Corti should now name the missing key rather than reading "ready to use".
2. **Whether dictation and import now recover from a dead local server — the mechanism is
   verified, the wiring is not.** `local_dictation.rs` now stops the real server, confirms the
   health check reports it gone, starts it again on the same port, and transcribes through the
   revived one. It also probed a *busy* server 5,235 times mid-transcription with **zero** false
   negatives, which was the risk worth checking: a working server judged gone would have had a
   second one started on top of it. Both measurements are in
   [PLATFORM_SUPPORT.md](PLATFORM_SUPPORT.md#local-asr-the-health-check-and-a-busy-server), along
   with the surprise — a dead port costs the **full two-second timeout**, not a fast refusal.
   **Still needs a person:** the Tauri leg. Kill `whisper-server` from Task Manager while the app
   holds its port, then dictate, and confirm the two log lines appear and a transcript arrives. The
   remaining half of KNEG-96 — *why* the child exits unattended — is untouched by that fix, and
   is not answerable without another occurrence. What changed on 2026-08-31 is that the next one
   will explain itself: a watcher notices the child going away without being asked and logs the exit
   status, how long it ran, and the tail of its diagnostics. Between "died during startup" and "we
   killed it" there had been no observer at all.
3. **Whether a long import is transcribed in full — answered, verified end to end, and the
   diagnosis here was wrong.** The Swedish import *was* transcribed in full: 39,142 characters for
   3,401 seconds. It produced one segment at `00:00:00` because the server was started with
   `--no-timestamps` and so reported no timings at all — not because `media.rs` failed to divide
   it. Fixed by capping the segment length; the measurement is in
   [PLATFORM_SUPPORT.md](PLATFORM_SUPPORT.md#local-asr-whisper-server-timings).

   **Verified 2026-08-31** by `crates/transcription-core/tests/subtitle_export.rs`, which builds a
   78-second recording, runs it through the real server with the *shipped* `build_args`, and
   exports a real subtitle file. **20 cues from `00:00:00` to `00:01:17`**, each 3–5 seconds, text
   correct. The same test through the installed Parakeet model gives 20 cues with finer boundaries
   (`00:00:23,920` against whisper's `00:00:23,000`), non-overlapping, from per-token onsets.

   An import routed to a **cloud** provider still gets one cue, which is correct — no cloud batch
   provider on this path reports segments. **Still needs a person** only for the screen: press
   *Import* on a real file and export from the note, since nothing here has been through
   `NotesUpload`.
4. **`parakeet-tdt-0.6b-v3`** — offered on the same measured layout, still never downloaded.
5. **Whether a Parakeet import exports usable cues — verified for a long recording.** See item 3:
   `subtitle_export.rs` runs the real `sherpa-onnx-offline` against the installed
   `parakeet-unified-en-0.6b` over 78 seconds and gets 20 non-overlapping cues spanning the
   recording. Point it at a model with `KW_SHERPA_MODEL_DIR` and `KW_SHERPA_EXECUTABLE`.
   **Still uncovered:** real speech with hesitations, a recording long enough for the
   200-character backstop to fire, and any language other than English.
6. **Meeting detection firing on a real call — the ceiling was the mechanism, and the mechanism
   changed. Now fires for Teams.** Two real calls, 2026-08-28 and 2026-08-31, produced no offer
   window either time, and that was correct: new Teams runs the call inside `ms-teams.exe` and
   spawns no child process, so the process table shows exactly the same thing during a call as it
   does with the client idle in the tray. No process name would have fixed it.

   **KNEG-94 raised the ceiling on 2026-09-01.** `mic_users_probe` enumerated capture sessions
   through `IAudioSessionManager2` on this machine, three runs against one Teams install:

   | run | active capture endpoints | `ms-teams.exe` capturing |
   | --- | --- | --- |
   | Teams not running | 1 | — |
   | Teams open, idle | 1 | **no** |
   | Teams in a real call | 2 | **yes** |

   Every run carried a control: a second process opened a capture stream and had to appear, so the
   middle row is a measured absence and not a broken enumeration — the failure mode
   `native_path_probe` was caught by. The two middle rows differing is the entire basis for the
   signal, and `detect` now takes the capture list beside the process list.

   **What it is worth is bounded and the screen says so.** A held microphone is weaker evidence
   than a call-only process: Teams holds the device for its own audio test, and for a call nobody
   joined. The offer window says *"Microsoft Teams is using your microphone — that is usually a
   call, but a test call looks the same"* rather than asserting a meeting. Windows only; nothing
   equivalent is read on Linux or macOS, and `Settings > Meetings` reports which of those this
   machine is.

   **Still not driven by hand:** the offer window appearing during a real Teams call. The signal is
   measured and the wiring is tested, but nobody has yet joined a call and watched a window appear.

   **Still genuinely uncovered:** Zoom's `CptHost.exe` and Webex's `webexmta.exe`, the two in-call
   names that were *written from knowledge rather than ported* and have never been seen to match
   anything. Those two are what a real call on either client would settle, and neither has had one
   (KNEG-58).
7. **Whether a previously-uninstallable local LLM now installs through the screen — nobody has
   pressed the button.** Until 2026-08-31, eighteen of the thirty-five models in
   `Settings > Local models` downloaded in full and were then deleted, because their declared size
   was a base-10 "GB" figure multiplied by 2^30 and `download_gguf` rejects anything more than 5%
   from the declared length. All 39 objects are now measured from Hugging Face and held to **exact**
   equality; the arithmetic and the evidence are in
   [ENGINEERING_LOG.md](ENGINEERING_LOG.md) under 2026-08-31.

   All 39 also carry a **SHA-256** as of 2026-08-31, so the install now hashes what it downloaded
   before renaming it into place.

   **What is verified:** the committed sizes and digests match what Hugging Face states — `cargo
   test -p knegiswhisper local_llm -- --ignored` checks all 39 of each and passed on all 39, as
   does `node tools/model-pin/pin.mjs --verify-stated` — and seven objects, one per publishing
   organisation, were downloaded in full and hashed, agreeing exactly. Unit tests prove every model
   resolves to a real size check and a real digest check rather than to "nothing declared".

   **Done on 2026-08-31**, and it passed: `qwen2.5-1.5b-instruct-q5_k_m` — the smallest of the
   eighteen and the worst offender of them, at 7.9% — was installed through the screen and is on
   disk at **1,285,494,304 bytes**, the pinned length to the byte. The exact-length check and the
   SHA-256 both passed against real bytes fetched by the application. See the 2026-08-31 (later)
   section at the top of this file.

   **What is still not checked, and the file on disk cannot show it:** that the row then shows
   *Use this model*, and that pressing it starts a server that answers. **Two things on screen are part of the check.** The size on the button reads the
   measured figure, so *Install (1.3 GB)* where it used to say 1.4 GB is the size fix visible
   without instrumentation. And the row should read *checksum verified against the publisher's own*
   before the install and *… is installed — checksum verified against the publisher's own* after
   it, with a *Checking … against its checksum…* line in between; that phrase, rather than the
   bare *checksum verified* the whisper models get, is the digest fix visible without
   instrumentation. Nothing has rendered `VerifiedBy::StatedDigest` outside a dev fixture.

   A drafter is a second progress bar after the first, and nobody has seen that either.
   `gemma-4-e2b-it-qat-q4_0` is the cheapest way to reach it (3.3 GB plus a 59 MB drafter) — its
   size was already correct, so it exercises the drafter path and not the fix.

   **What to watch for if it fails, and it is narrower than it was.** Exact equality means a
   mismatch fails at the *end* of the download rather than passing quietly, and both Gemma models
   were already 2 240 bytes adrift from their old declared size — so a failing check is not
   hypothetical. What has changed is what can cause one. **Since KNEG-103 the URL names a commit,
   not `resolve/main`, so an upstream re-upload cannot reach these bytes at all.** A failure naming
   a length or a digest is therefore a corrupted transfer first and a rewritten repository second,
   not routine publishing. `node tools/model-pin/pin.mjs --verify-stated` separates the two in
   seconds: it reads each repository's tree *at the pinned commit*, so agreement there means the
   pin is intact and the bytes were damaged on the way down, and disagreement means the commit
   itself no longer holds what we committed beside it — a force-push or a repository gone
   private.
8. **Whether a newly digest-pinned whisper model installs through the screen — nobody has pressed
   the button on any of the five.** Until 2026-08-31 only `tiny` carried a digest; the other five
   were size-checked with a 5% tolerance. All six now carry a SHA-256 and an exact length measured
   by downloading them, so `Settings > Transcription > Local` holds every one of them to
   `kw_sidecar::integrity::verify` and the row's *Verified by* reads `digest` rather than `size`.
   See [ENGINEERING_LOG.md](ENGINEERING_LOG.md) under 2026-08-31 (whisper pins).

   **What is verified:** all six digests were reproduced from a real download by
   `tools/model-pin/pin.mjs`, and `tiny`'s round trip — download, digest match, server start, real
   transcription — is exercised end to end by `cargo test -p kw-transcription-core --test
   local_dictation -- --ignored`. **What is not:** the other five have never been installed by any
   route, through the screen or otherwise. `base` is the *recommended* model and the one a new user
   will press first.

   Press *Install* on `base` (142 MB) and confirm three things: the progress bar reaches
   `Verifying`, the row afterwards says the check was a **digest** and not a size, and the model
   then loads and transcribes. `small` (466 MB) is the cheapest second data point. `large` is 2.9 GB
   and proves nothing the others do not.

   **What to watch for if it fails, same as item 7.** The check is a digest rather than a 5%
   window, so any disagreement at all stops the install dead. It used to be sharper here than
   anywhere: these six were fetched from HuggingFace `resolve/main`, a branch pointer, so *any*
   upstream push would have broken them. **KNEG-103 closed that on 2026-08-31** — the six URLs now
   name commit `5359861c`, which is what the digests were measured against, and `ggerganov/
   whisper.cpp` has not been touched since 2024-10-29 in any case. A failure is a damaged download
   or a rewritten repository, not routine publishing. `node tools/model-pin/pin.mjs --verify`
   re-measures all eight model pins (about 8 GB) and is what to run before believing the download
   is at fault; the weekly `pin-verify.yml` job runs it unattended. See KNEG-105 for this item.

---

## 2026-08-28 — the bench run repeated in the application window

Windows 11 Pro 26200, WebView2 151.0.4129.107. Debug build via `npm run tauri:dev`,
`KNEGISWHISPER_LOG=info,knegiswhisper_lib=debug`.

**This one was real.** Every fixture tell from the day before came back correct: version `0.1.0`
rather than `0.1.0-dev`, the seven egress purposes under their real names rather than four
including `provider-catalog`, and the updater's honest refusal rather than "Up to date". The
banner added after that run did its job by being absent.

### Verified

| What | Evidence |
| --- | --- |
| **The application boots and all thirteen screens render** | Diagnostics reports the real machine: Windows Credential Manager, models under the per-user Roaming path with no fallback needed, `WASAPI loopback — Speakers (Realtek(R) Audio)`, `WH_KEYBOARD_LL hook on a dedicated thread` |
| **Capture exclusion and non-activation, read back from the real window** | `GetWindowDisplayAffinity = WDA_EXCLUDEFROMCAPTURE`; `GetWindowLongPtrW(GWL_EXSTYLE) & WS_EX_NOACTIVATE`. The screen says plainly that this confirms the flag, not that a given recorder honours it |
| **The updater refuses honestly rather than claiming to be current** | *"Update checking is not securely configured — no updater public key is set, so a downloaded update's authenticity could never be checked."* The path Task 16 wrote and nobody had pressed |
| **The egress list is the enum, not a copy of it** | All seven purposes, under the names `RequestPurpose` uses |
| **A stored OpenAI key reaches OpenAI** | `openai/catalog pass — 130 models live; all 3 pinned ids present`. Chunk A's keystone claim, unchecked since it was written, is now checked |
| **Audio import transcribes end to end** | A Swedish radio recording imported through `Notes > Upload` and came back with a transcript and a note; a second import ("Hello") also landed. Chunk G's first genuine pass |

### Findings

**1. The connection test reported a working provider as broken.**
`openai/chat` failed with
`400 Unsupported parameter: 'max_tokens' is not supported with this model. Use
'max_completion_tokens' instead.`

The provider was fine. `provider-probe::chat_probe_body` hardcoded `"max_tokens": 16`, under a
comment claiming that avoided parameters a provider might reject — it did the opposite.
`reasoning-core::params::shape_for` already exists precisely for this disagreement, reads
`token_param` per model from the registry, and its own module doc says it is *the* place that turns
registry facts into parameters. The probe was the one call site that went around it, and the
registry says OpenAI's first model, `gpt-5.6-sol`, takes `max_completion_tokens`.

Worth naming the shape of this: it is the project's usual failure mode inverted. Every other claim
defect found so far was a screen saying something worked when it did not. This one said a healthy
integration was broken. Both are false, and a false negative here would have sent someone hunting a
credential problem that did not exist. Fixed, with a test that walks every reasoning provider in the
registry and asserts the probe body carries that provider's parameter and not the other one.

**2. The test suite only passed on a machine where nobody had used the application.** Installing
ffmpeg through `Notes > Upload` — step 5 of this very run — broke two tests in `media.rs` that
asserted "nothing was downloaded in this test" while reading the real sidecar directory. They were
tests about the machine, not about the code. `MediaImportRuntime::rooted` now takes the sidecar
directory as a parameter, for the same reason `binary_locator::locate` takes its search inputs as
parameters, and the tests point it at an empty temporary directory.

**3. Dictation cleanup is still not verified.** Reported as "Works", but the A/B was not run and the
screen cannot show the difference: it displays the final transcript only, so a cleanup that did
nothing is indistinguishable from one that worked. Finding 1 makes this worth repeating rather than
assuming — until the probe was fixed there was no way to tell whether the reasoning path was
reachable at all.

### Still unchecked, and needs a person at the machine

1. **The cleanup A/B.** Dictate one sentence with a filler word, cleanup off; dictate it again with
   cleanup on; compare. Nothing else distinguishes the two states from the UI as it stands.
2. **`Test connections` re-run after finding 1.** The chat probe should now pass with the same key.
3. **Whether a long import is transcribed in full.** The Swedish import produced a single segment
   at `00:00:00`. If the source was a full radio programme rather than a clip, that is a truncation
   defect and not a transcription-quality one — `media.rs` hands the whole WAV to the executor in
   one call and chunks nothing.
4. **The Parakeet selector.** Built on 2026-08-27, never opened. Install a model, confirm the button
   turns blue, dictate through it, and confirm the whisper row above then says dictation is going
   elsewhere.
5. **`Settings > Meetings`, re-read.** The screen text quoted in this run's notes was copied from
   the day before: it still shows AssemblyAI and Corti as "ready to use" and Deepgram as needing a
   mid-session refresh, both of which were corrected in `be22bd0` after that text was captured.
6. **Meeting detection firing on a real call.** Teams was open but not in a call again.

---

## 2026-08-27 — first bench run of chunks E–J, partial

Windows 11 Pro 26200, `Headphones (Bose QC45)` as the default output. Debug build via
`npm run tauri:dev`, `KNEGISWHISPER_LOG=info,knegiswhisper_lib=debug`.

**Partial by design and partial by accident.** Two of the five planned steps were performed
against a browser tab at `127.0.0.1:5183` rather than the application window, so they measured
dev fixtures and are recorded below as not run rather than as passes. See finding 2.

### Verified

| What | Evidence |
| --- | --- |
| **The application starts and reaches a usable window** | Only after finding 1 was fixed. Before that it panicked in `setup` every time |
| **`meeting-stream:local` records, transcribes and saves, end to end** | Started from `Settings > Meetings` with the local provider and system audio on; stopped with *Stop and transcribe*; **saved as note 1 (1 min)** with the recording at `…\Roaming\KnegisWhisper\meetings\20260827-140423.wav`. The first genuine end-to-end pass anywhere in chunk E, and the highest-value item on the run's list |
| **System audio resolves the real default output** | `WASAPI loopback on the default output device — Headphones (Bose QC45)`, a device that appears in no fixture |
| **Meeting detection distinguishes running from in-a-call** | Microsoft Teams reported as *"open, but not detectably in a call, so recording is not offered for it — detected as ms-teams.exe"*. The distinction the five process-based detectors exist to make, holding on real hardware. **That wording is gone as of 2026-09-01**: Teams is now separated by the microphone it holds, and an idle client reads *"open, and not using a microphone, so nothing here says a call is in progress"* |
| **The recording window is capture-excluded** | `verified via GetWindowDisplayAffinity = WDA_EXCLUDEFROMCAPTURE`, read back from the real window |

### Findings

**1. The application panicked at startup, every time, and no test could see it.**
`apps/desktop/src-tauri/src/meeting.rs:799` started the meeting-detection timer with bare
`tokio::spawn`. That runs from Tauri's `setup` hook, which is on the main thread with no Tokio
runtime entered, so it panicked and took the process down just after the two overlay windows were
created — `there is no reactor running, must be called from the context of a Tokio 1.x runtime`,
exit code 101.

It was the odd one out: `dictation.rs:885`, `local_llm.rs:324`, `local_model.rs:440` and
`reasoning.rs:593` all use `tauri::async_runtime::spawn`, which needs no entered context. Only this
one did not. Introduced in `3089442` (chunk E2), which predates the whole chunk E–J run.

**1296 tests passed and the application did not start.** No unit test could have caught it: the
panic needs a real Tauri app to happen in, and a test in this workspace may not even hold a
reference to Tauri-dependent code without dying at load (`STATUS_ENTRYPOINT_NOT_FOUND`). This is
the clearest example yet of what this file is for.

**2. Dev fixtures were invisible on screen, and got recorded as passes.**
`main.tsx` installs `devFixtures.ts` when `import.meta.env.DEV && !("__TAURI_INTERNALS__" in
window)` — that is, whenever the Vite URL is opened in an ordinary browser. The fixtures then
answer every command with invented data, including outcomes that read as passes:
`openai/voice pass — transcribed the tone clip as "one two three"` and
`deepgram/voice fail — 401 Unauthorized` are both string literals in that file, as are
`0.1.0-dev`, `webview 121.0.2277.128`, and a four-item egress-purpose list containing
`provider-catalog`, which is not one of the seven purposes at all.

Two steps of this run were written down as **verified** on that basis. Nothing on the page
contradicted them; the only notice was a `console.info` nobody reads while testing. For a project
whose brief says *do not fake integration success*, a mode that is visually indistinguishable from
reality is the defect, not the tester's mistake.

Fixed by installing a fixed red banner and a `FIXTURES — ` title prefix from inside
`installDevFixtures()` itself, so there is no arrangement of that module which mocks the IPC
without also marking the screen.

**3. `Settings > Meetings` said "ready to use" for a provider with no stored credential.** Fixed.
`kw_meeting_core::capabilities::availability()` asks only whether a *client* exists for the wire
shape; it never consults the credential store. So AssemblyAI Realtime and Corti Realtime both read
`ready to use` with no key stored for either, while `start` would refuse them by design — Task 1
made it refuse with a message naming `Settings > Providers`. The screen and the command disagree,
and the screen is the optimistic one. The data needed to fix it already exists
(`credential_slot()`, and the `credentialSlots` command the Providers screen uses); what is missing
was for anything to ask the question.

`ClientAvailability` gained a fourth state, `NeedsCredential { slot }`, and
`listing_with_credentials` narrows `Available` to it for any provider whose slot the caller says is
empty. The caller is the `meeting_providers` command, which asks `CredentialStore::contains` -- the
same question `start` asks, now asked before the provider is offered rather than after the click.
`contains`, never `get`: knowing a key is there does not require reading it. The listing stays pure
and the rule is testable without a credential store, which is how three new tests cover it,
including one asserting no slot is looked up for a provider that could not be offered anyway.

**4. The Deepgram row described a refresh this application does not perform.** It read *"its token
has to be refreshed mid-session"*, which describes an application that mints short-lived tokens.
Task 4 decided deliberately not to: the header carries the key the user stored, nothing is
scheduled, and implementing a refresh loop over an unchanging key would be ceremony that looks like
a safeguard. `token_rotation` is kept because it is true of the provider; the sentence now says
what it means here. Fixed.

### Still unchecked, and needs a person at the machine

1. **Steps 1, 2 and 3 of the run, repeated in the application window.** Everything recorded for
   them came from the browser tab. Specifically still unproven: that thirteen screens render, that
   a stored key passes a real connection test, and that dictation types at the caret.
2. **That the updater reports its honest refusal.** The real path returns
   `NoPublicKeyConfigured` → *"Update checking is not securely configured"*; the fixture said
   *"Up to date"*. Which of those appears is now the check.
3. **Whether dictation cleanup actually changed the text.** Reported as working, but the screen
   shows only the final transcript, so a cleanup that silently did nothing is indistinguishable
   from one that worked. Dictating the same sentence with cleanup off and on is the only way to
   tell from the UI as it stands.
4. **`Notes > Upload`** — step 5, not attempted.
5. **The Parakeet selector, added 2026-08-27 after this run.** `Settings > Transcription > Local`
   can now install the sherpa-onnx CLI and a Parakeet model and select it for dictation. Nothing
   about the *screen* has been exercised: install one model, confirm the button turns blue, dictate
   through it, and confirm the whisper row then says dictation is going elsewhere. Only
   `parakeet-unified-en-0.6b` has ever been run at all, by `tests/sherpa_dictation.rs`;
   `parakeet-tdt-0.6b-v3` is offered on the same measured layout and has never been downloaded.
5. **Meeting detection firing on a real call.** Teams was open but not in a call, so the
   offer-to-record window has still never appeared.

---

## 2026-08-27 — sherpa/Parakeet local ASR (chunk B4)

**Added by the whole-branch review's fix wave, retroactively.** This file describes itself as the
record of what has been exercised on real hardware, maintained in place — and until this section
was added, it had none at all for sherpa, while the sherpa probe and the ignored
`sherpa_dictation` integration test are the only hardware-verified events in the entire twenty-task
run. Nothing below is new measurement; `docs/PLATFORM_SUPPORT.md`'s "Local ASR: sherpa-onnx" section
and `docs/BUILD_PLAN.md`'s chunk B4 already recorded it, so nothing was falsely claimed — but a
reader of this file alone had no way to know any of it happened.

### Verified

| What | Evidence |
| --- | --- |
| **The pinned `sherpa-onnx-offline` CLI installs and runs on Windows** | `cargo run -p kw-transcription-core --example sherpa_probe` (Task 18) downloaded the real pinned CLI archive (24,378,225 bytes) and both pinned Parakeet model archives, extracted them, and drove a real transcription with each |
| **The extracted model layout is flat and identical between the two Parakeet models** | `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt` directly in the model directory, plus a `test_wavs/` sample folder |
| **Both Parakeet models transcribe correctly** | `tests/fixtures/speech-16k-mono.wav` came back "The quick brown fox jumps over the lazy dog. This is a test of local transcription." from both — identical words to whisper's pinned `tiny` model on the same fixture, differing only in mid-sentence capitalisation |
| **The production `SherpaOffline` type reproduces this, not just the probe** | `crates/transcription-core/tests/sherpa_dictation.rs`, a real `--ignored` integration test against `kw_transcription_core::sherpa::SherpaOffline` — the type dictation actually calls, not a standalone example. Task 18 ran it once after fixing the `sizeMb` bug below. The whole-branch reviewer independently re-ran it cold (`cargo test -p kw-transcription-core --test sherpa_dictation -- --ignored`): 501,350,460 bytes downloaded, the same correct transcript, exit code 0, 58 s |
| **A real bug this measurement caught** | `config/provider-registry.json`'s `sizeMb` for a sherpa model is the extracted footprint (~663 MB), not the compressed download (501,350,460 real bytes, ~478 MB). An early `sherpa_models::install` checked the *download* against `sizeMb` with the 5% tolerance `models.rs` uses for whisper and failed every install. Fixed by dropping that check and relying on `discover_transducer_files` finding the real files after extraction instead — a stronger check than a byte count, since a truncated archive fails to produce a complete file set either way |
| **Installing the CLI extracts the whole `bin/` directory, not just the one binary** | Confirmed on Windows: 23 files — `onnxruntime.dll`, `onnxruntime_providers_shared.dll`, `sherpa-onnx-offline.exe`, and 20 other `sherpa-onnx-*.exe` tools this application never calls (keyword spotting, audio tagging, denoising, TTS, the online and offline WebSocket servers, and more) |

### Still unchecked, and needs a person at the machine

1. **The two Nemotron models** (`nemotron-3.5-asr-streaming-0.6b`, `nemotron-speech-streaming-en-0.6b`).
   Both are streaming, over `sherpa-onnx-online-websocket-server`'s own bespoke protocol — confirmed
   present in the CLI sidecar's `bin/` directory, but nobody has written or tested a client for it.
   The offline-CLI measurement above says nothing about whether that protocol works; both stay
   `reachable: false` in `config/integration-manifest.json` for exactly this reason.
2. **The install footprint on Linux and macOS.** Windows was measured file-by-file (23 files,
   above). Linux and macOS ship the larger "static" `sherpa` build instead (230-385 MB against
   Windows' 24 MB, per `config/sidecars.json`'s `sherpa` entry, because `onnxruntime` is statically
   linked into each executable rather than shared from one `.dll`) — nobody has extracted either and
   counted what actually lands on disk the way Windows was.
3. **A non-ASCII model path — measured 2026-08-31, and the claim was three-quarters wrong.**
   `docs/PLATFORM_SUPPORT.md` had recorded that a non-ASCII *or space* character in the user data
   path crashes the native whisper *and* parakeet binaries. Measured against both real binaries: a
   space is fine everywhere, the binaries' own directory is fine with either character, and only a
   file they open by path — the model, and the audio — fails on non-ASCII. Both exit 127.
   `cargo run -p kw-storage --example native_path_probe` re-runs it.

   **What still needs a person, and it is now the only part left:** a real Windows account whose
   *own name* is non-ASCII. Everything above was measured with awkward directory names under an
   ASCII profile, which exercises the binaries but not the relocation the profile name triggers.
   Somebody with a `Håkan` account should confirm that a Whisper, a text, a search and a Parakeet
   model can be installed and used, that a recorded meeting gets speaker labels, that the models
   land in `%ProgramData%` and the screen says so, that **Install** after an upgrade from 0.2.0
   copies the old Whisper or text model instead of downloading it, and that the application opens
   and says why when its folder in `%ProgramData%` can't be used.

## 2026-08-25 — phases 2 and 6

Seven local transcriptions in three minutes with the network off, text landing at the caret in
Notepad and VS Code, the clipboard given back, focus never moving, and the compiled CLI reading
history out of the running application. The procedure is in
[PHASES_0_6_COMPLETION_PLAN.md](PHASES_0_6_COMPLETION_PLAN.md) and the five defects it found are in
[ENGINEERING_LOG.md](ENGINEERING_LOG.md).

One thing from that run is still unexplained: `id=8`, a connection refused to `127.0.0.1:8178`
while the application believed a server was live. The resume path makes it less likely and has not
been proven to have removed it. On 2026-08-26 that port answered `HTTP 200` after a resume, which is
evidence against the symptom recurring and not an explanation of it.
