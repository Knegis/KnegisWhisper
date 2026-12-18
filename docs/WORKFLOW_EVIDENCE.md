# Critical workflow evidence

KNEG-660 covers the UX and engineering roadmaps. This inventory starts from 7d56697.
Each row names the observable end condition, the copy available after a fault and
the way to challenge the implementation. A passing test that reproduces a known
bad outcome is a baseline, never a successful delivery result.

| Issue | Operation and success signal | Copy or boundary on failure | Exercise and reopen check |
|---|---|---|---|
| KNEG-648, KNEG-697 | Dictation reaches the focused editor once | A saved history row if enabled and committed, otherwise temporary recovery until dismissal or process exit | Reject paste with history enabled, disabled and failed. Reopen to check history. Test snips in external Windows apps. |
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
confirmation follows both device drops. If the reply is late the UI warns
that capture may still be active and keeps ownership until release.

The runtime harness holds the notes writer past a successful SQLite save,
races redundant Stop and exit, loses the recorder reply after a provider
failure and reopens the pending note. The browser checks are
`meeting-discard`, `meeting-window-save` and `meeting-take-notes` in
`tools/visual-check/run-all.mjs`. They use synthetic inputs. These tests
cannot establish physical hardware release or detect acoustic leakage.
An edit with neither a committed note nor a sidecar is available to copy
in the main window until dismissal or process exit.

## Meeting runtime baseline

The production runtime harness is adapted from local commits 7b62f49 and
8f54a58 (recording plan T1). It injects a temporary directory, controlled capture,
provider and desktop shell. Lifecycle, storage and recovery use the production
implementation. It does not open a real microphone or validate window paint.

```powershell
cargo test --profile ci -p knegiswhisper --lib --features tauri-test runtime_harness
```

Record the commit, OS, build, input, induced fault, first attempt and reopened
output for every release run. Separate installed-app observations from fakes.
Keep personal data and actual recordings out of evidence.
