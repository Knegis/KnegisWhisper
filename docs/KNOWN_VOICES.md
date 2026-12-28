# Known voices implementation and validation

KNEG-319, updated 2026-12-21. Returning speakers are matched after local diarization.
The release policy in `crates/notes-core/src/known_voices.rs` remains `None`.
Release builds have no setting or environment override.

## Isolated Windows development preview

The pilot is available only in a Windows debug build compiled with
`KW_KNOWN_VOICES_PREVIEW=1`. The app must also validate and pin a separate
development profile before the policy becomes available. A profile path in
the environment alone cannot enable it. Bundled preview builds refuse to
open the normal database. Automatic naming remains opt-in in each new profile.
The provisional policy uses the v3 scoring rule for direct matches, a cosine floor of 0.52543074,
a 0.03 margin and at least three seconds of retained speech per speaker.
The duration is a development choice pending calibration.

From the repository root in a fresh PowerShell session, build the desktop
frontend and a debug executable with embedded assets. Use a dedicated output
folder so ordinary Cargo builds cannot replace the preview.

```powershell
npm.cmd --prefix apps/desktop run build
if ($LASTEXITCODE) { throw "Frontend build failed" }
$env:KW_KNOWN_VOICES_PREVIEW = '1'
try {
    cargo build --locked --profile ci -p knegiswhisper --features tauri/custom-protocol --bin knegiswhisper-desktop
    if ($LASTEXITCODE) { throw "Desktop build failed" }
} finally {
    Remove-Item Env:KW_KNOWN_VOICES_PREVIEW
}
$root = Join-Path $PWD '.validation/voice-stage1'
New-Item -ItemType Directory -Force -Path "$root/resources" | Out-Null
Copy-Item target/ci/knegiswhisper-desktop.exe "$root/KnegisWhisper-VoicePreview.exe"
Copy-Item target/ci/resources/ggml-silero-v5.1.2.bin "$root/resources/"
```

Launch from the same directory with the following commands. Let the app
create the private profile directory. Reuse it across restarts. It contains
the preview recordings and database, so preserve it during workspace cleanup.

```powershell
$root = Join-Path $PWD '.validation/voice-stage1'
$env:KW_AUTOMATION_PROFILE = Join-Path $root 'preview'
Start-Process -FilePath "$root/KnegisWhisper-VoicePreview.exe" -WindowStyle Hidden
```

On first setup, choose local transcription and install Whisper Base. In
Settings > Meetings install both speaker models, enable Speaker labels,
install the Known voices runtime and enable Recognise returning participants.
Keep recordings. After labels finish, name a speaker and select Remember this
voice. Restart the preview, record the same participant again and check the
automatic name. Correct the name on the second note, forget the profile and
verify the next meeting no longer receives the name. A manual correction
should survive forgetting. Close the preview using Quit in its tray menu.

The initial Windows smoke test used two ten-second excerpts from different
podcast episodes attached to test notes with placeholder transcripts. The
desktop processed queued speaker jobs, enrolled through the transcript UI,
recognized the speaker after restart, accepted a correction and stopped
matching after deletion. This does not cover live capture or ASR quality.

## Retention and enrollment

Only explicitly enrolled profiles persist voice embeddings. Per-meeting vectors
are transient worker output used for matching, then dropped. Migration 0014 deletes
**all** existing `note_speaker_embeddings`, including samples from unremembered
speakers and other meetings. A database trigger refuses new cache inserts, and the
OpenWhispr import no longer copies that table. Explicit profiles and saved note
names survive the upgrade. Incompatible legacy profiles remain visible/deletable
but cannot match.

The note may retain non-biometric speaker-turn metadata: original diarizer times
and cluster IDs, recording storage key, WAV SHA-256, duration, and extraction
pipeline identity. This is not a voice embedding or a substitute audio clip.
The existing recording-retention choice still controls the WAV.

Remember requires a confirmed name, retained original recording, and this original
turn metadata. It runs extraction on demand with all original turns so overlap
exclusion stays identical. It never substitutes transcript timestamps or reruns
clustering to guess the old speaker IDs. Missing recording/turn metadata disables
the checkbox with an explanation; old notes can still be named normally.

The worker checks recording identity before and after extraction. Enrollment
rechecks it again, then transactionally rechecks the attachment, source metadata,
note visibility, opt-in, and generation. Disable/re-enable, forgetting, and manual
name corrections invalidate results already in flight. Explicit enrollment can
create a profile or replace a selected profile. Automatic matches never update
profiles. Forget asks first (KNEG-577), then deletes the profile's embedding; there
are no retained samples in other meetings to restore it. Switching off keeps the visible profile list,
with Forget available while off. Already saved names and retained recordings are
independent of voice profiles. These operations remove live database records;
they do not erase external backups or promise forensic disk erasure.

Matching requires both a minimum cosine score and margin over the next profile.
Several clusters may match one person. Manual names and manual removal take
precedence. The note transaction reads current profiles; a savepoint isolates
recognition-write failures so the transcript still saves. No embeddings appear
in transcript JSON, shared folders, temporary files, or worker diagnostics.

## Worker isolation and recovery

Native inference runs only in a child of the packaged application executable,
started with `--known-voices-worker` before Tauri, windows, settings, or the app
DB initialize. The parent sends a versioned JSON request over stdin and reads
JSON on stdout. Each pipe has a 16 MiB bound; stderr is drained without retaining
it in application logs. Protocol/model identity, speaker IDs, vector dimensions,
finite values, norms, durations, and duplicates are checked before use.

The deadline is `min(600, 30 + 0.1 * recording_duration_seconds)` seconds. Failure,
crash, or timeout retains ordinary speaker labels and the transcript, with a note
explaining the skipped recognition. Timeout/error kills and reaps the child.
Dropping the task kills it; Windows also assigns the worker to a kill-on-close Job
Object before sending its input, so parent termination kills the child too.

Crash recovery never automatically runs native voice extraction. It may save
original turn metadata for a later explicit Remember action. Worker inference
errors still allow the normal recording disposition and note-save path.

## ResNet34 LM and overlap handling

New installations use WeSpeaker ResNet34 LM (English) for anonymous speaker
labels. Settings > Meetings offers the new file to existing users. CAM++
continues to provide anonymous labels until the upgrade. The installer
keeps the previous file and checks the new one against the registry pin.
Only turns produced with the current model qualify for Known voices.

The worker processes mono PCM16 at 16 kHz. A sweep of sample boundaries
keeps intervals covered by exactly one turn, even when another speaker
interrupts briefly. Duplicate turns also exclude their shared samples.
The final frame is clipped to the recording. The v3 worker trims 250 ms
from both ends of each exclusive interval, including the first and last.
It discards spans with less than 1.5 seconds left and divides long spans
evenly into chunks of at most 10 seconds. Each normalized 256-dimensional
embedding contributes in proportion to its duration, with half weight below
three seconds. The minimum speech check uses actual retained seconds.

For direct naming, the normalized centroid must pass the score and margin
checks. At least one chunk must independently choose the same profile.
A chunk that confidently chooses a different profile vetoes the entire
group. An undecided chunk has no vote. This changes naming only. It leaves
audio, transcript text and anonymous speaker turns intact. No laughter
classifier runs in the app.

### Within-meeting recovery in the preview

After direct matching, the two longest distinct groups for a profile can
serve as temporary references. Each must have at least six retained seconds,
pass direct matching again at 0.65 cosine and 0.08 margin, and score at
least 0.65 against the other. Already mapped and manually cleared groups
are excluded before matching. The references expire at the end of the save.

For unresolved groups with three to six retained seconds, require the best
enrolled voice to be within 0.05 of the direct floor or above it, still
winning by 0.03. Compare against the longest references for all qualifying
voices, then against their second references. The centroid and at least one
common chunk must choose that same voice in both comparisons at 0.55 cosine
and 0.03 margin. Any confident conflicting chunk against the enrolled or
temporary voices vetoes recovery. Recovered groups never become references.

Single-chunk groups must also reach 0.65 against at least one of the
two references because the centroid repeats that chunk. Each other
eligible group left unnamed by direct matching competes with the proposed
identity. The weaker reference score must beat every such competitor by
at least 0.03 for the centroid and for supporting chunks. For an undecided
chunk, an unidentified group scoring above 0.52 vetoes recovery. The list
of competitors stays fixed through the pass. They can block a name but
cannot supply one. Only the Windows debug preview policy opts in to recovery.

The Windows debug test `replay_preview` compares direct and final predictions
in the native matcher. Run the test executable with
`--ignored replay_preview --nocapture` and pipe a JSON pair of
`[[profile_id, embedding], ...]` and an array of worker samples to stdin.
The output contains eligible speaker IDs and both decisions. Keep inputs
private. The Python calibration tool scores direct matches only.

Development replay on 2026-12-21 recovered two additional groups in a
confirmed single-speaker meeting (four of four). VoiceTest 01–03 and 10
supplied enrollment. Across 04–09 and 11–13, decisions were unchanged.
61 of 63 known cases were correct, two were unnamed and all 50 unfamiliar
cases stayed unnamed. The 48 skipped cases are unscored. Withholding each
host in turn on 12 also produced no changes. Cases mix labeled clips and
speaker groups and can share audio. These are regression checks only.
Independent validation must exercise the complete matcher before release.

The guest regression test reproduces a near-identical guest fragment and
longer guest group that previously received different labels. Both now
stay unnamed in either input order. A separate stress test paired the two
single-speaker references with 141 podcast guest chunks, assigning each a
four-second test duration and including its parent group. None received a
name (14 from 06, 49 from 08, 39 from 09 and 39 from 13).
This combines different recording environments and reuses parent audio.

In a same-episode check on 08, both host groups qualified as references.
Splitting a guest-labeled group into 4.5-second spans yielded 91 eligible
fragments after trimming. All stayed unnamed both with and without another
guest group present. The highest score against the enrolled host was 0.172,
so none tested the near-miss boundary. The fragments inherit the group
label and were not individually verified by listening.

Chunk embeddings travel through the bounded worker pipe for matching and
are discarded. Explicit enrollment stores only the normalized centroid.
The offline voice_samples exporter includes the chunks in its private JSON.
The evaluator requires them for v3 and can still read older centroid-only
files. Never mix model versions in one evaluation.

The pipeline identity includes the model digest and extraction version.
Older profiles, including v2 profiles with the same vector width, remain
visible and deletable. They cannot match or be converted. Remember a speaker
again from a new recording once the feature is enabled. Provider-native
labels bypass this pipeline.

### V3 development replay

With the original diarization turns and pilot settings (cosine floor
0.52543075, margin 0.03), the compiled worker and offline scorer retained
28 correct returning clips out of 29 on VoiceTests 07, 08 and 11. One
returning clip and all five guest clips stayed anonymous. The three
previous wrong assignments disappeared. Of 33 skipped clips, 25 still
received names. They have no confirmed identity and remain unscored.

These recordings informed the design. The pilot pooled multiple labeled
reference groups per person and did not impose a production minimum total
duration. Re-run the release protocol on fresh material before enabling
recognition. No result here establishes laughter detection accuracy.

### Historical v2 development check

The Windows CI-profile worker ran against the six existing English podcast
recordings with the pinned ResNet34 LM model and saved Sherpa turn output.
Offline scoring of the worker output reproduced the exploratory result
with 22 correct returning windows and 33 unassigned unfamiliar windows.
Nine of 11 ambiguous windows received names. Those windows are unverified
and excluded from accuracy. The exercise reused development data and a
pilot threshold. Automatic naming stays disabled pending independent
English, Swedish and live microphone validation. The app does not import
the pilot policy.

## Separate Windows runtime

Ordinary speaker-label model installation checks only whether its existing CLI
is installed. It never repairs Known voices or redownloads sherpa because the
voice runtime is missing, regardless of whether recognition is on or off.

Explicit Known voices installation/repair uses the unchanged pinned sherpa
1.13.4 archive (24,378,225 bytes, SHA-256
`c312b30e55258d291067537ce4a6f90e155f1c16b6a10381a5729924e98b7879`).
It reuses a verified `known-voices-archive.tar.bz2` cache, otherwise downloads once
under the normal user-triggered network policy. It extracts exactly three DLLs
from `lib/`: `sherpa-onnx-c-api.dll`, `onnxruntime.dll`, and
`onnxruntime_providers_shared.dll`, bounded to 22,013,440 extracted bytes.
The ordinary `bin/` payload retains its original 55,574,528-byte ceiling.

The runtime lives in `sidecars/known-voices-1.13.4`, outside the shared sherpa
installation. A staging directory is verified before publication. Failed
replacement preserves/restores the previous runtime. A Windows exclusive file
lease serializes extraction and repair across processes, releases on crash, and
stays held until blocking publication finishes even if its caller is cancelled.
What an installation leaves because the process ended is removed at the next
start, unless another copy of the application is using Known voices then.
A locked streaming-server/CLI directory is never renamed or removed by repair.

The initial native spike crashed after resolving an unrelated ONNX Runtime 1.17.1
while sherpa required API 27. The worker still explicitly preloads its bundled
runtime with scoped DLL search paths and checks API 27 and sherpa version.
The model checksum is checked before inference. Isolation now contains failures
that cannot be expressed as a Rust error, including native access violations.

## Podcast evaluation protocol

The owner suggested playing podcasts through Spotify because labeled cross-day
meeting recordings are not yet available. Use normal meeting capture with system
audio on, microphone off, and speaker labels on. Known voices stays disabled.
Keep each recording, episode URL, playback timestamp range, language, capture day,
and manually confirmed speaker labels in a local evaluation folder. Do not commit
podcast audio or embeddings to Git.

Choose at least three recurring people, each in three distinct episodes. Reserve
whole episodes for enrollment, calibration, or final evaluation; do not divide
one episode among splits. Include at least three unenrolled speakers in calibration
and at least three in the final set. Include Swedish and English material. Listen
to each diarization cluster: exclude mixed/uncertain clusters and document those
exclusions. Label all remaining clusters, including unknown participants.

Podcast results test recorded voices and system-audio capture. They do not replace
a small live test with the same people on different days and a microphone or room
change. Record source-session dates where known; episode publication dates are not
proof of separate recording days. A podcast-only result does not open the release gate.

## Reproducible tools

Run the pinned diarization executable with the application model paths and tuning
(`--clustering.cluster-threshold=0.5`, `--min-duration-on=0.3`, `--min-duration-off=0.5`;
use `diarization::build_args` as the authoritative argument builder), saving stdout.
Then run the production extractor without opening or modifying the application DB:

```text
cargo run -p knegiswhisper --example voice_samples -- APP_EXE LIBRARY MODEL WAV DIARIZER_STDOUT
```

Capture its stdout as UTF-8 JSON; Windows PowerShell 5 redirection defaults to
UTF-16, so use `Out-File -Encoding utf8` or Python subprocess
capture when preparing files for the evaluator. Each output contains model identity,
embedding format, extraction duration, and a sample per usable cluster.

Create a UTF-8 manifest array. One row describes a manually labeled cluster:

```json
{"samples_file":"episode-a.json","samples_sha256":"REPLACE_WITH_FILE_SHA256","speaker_id":"speaker_0","person":"host-a","session":"episode-a","day":"2026-11-10","split":"enroll","language":"sv","condition":"spotify-system-audio"}
```

Populate `samples_sha256` with each file's lowercase SHA-256 before calibration,
including held-out files. The evaluator verifies these hashes before reading vectors.
Use one explicit enrollment sample per person. Include missing/too-short clusters
in the manifest so exclusion counts remain visible. Then:

```text
python tools/speaker-spike/evaluate.py calibrate manifest.json frozen-policy.json
python tools/speaker-spike/evaluate.py evaluate manifest.json frozen-policy.json --report held-out-report.json
python -m unittest discover -s tools/speaker-spike -p test_evaluate.py
```

Calibration searches a fixed grid of threshold, margin, and minimum duration using
only enrollment/calibration vectors. It freezes manifest and input hashes and never
reads held-out vectors. Evaluation verifies frozen inputs, rejects split overlap,
reports incorrect names, unknown acceptance, recall, and exclusions, and refuses
to overwrite reports. Preserve the first held-out result; if it fails, develop on
new recordings and reserve a new final set rather than tuning on the old test.

## Release acceptance

- Zero incorrect names and zero accepted unenrolled speakers; at least 80% of
  eligible returning speakers recognized. Inspect exclusions and per-person,
  language, and recording-condition results before accepting the aggregate.
- Finish the live cross-day/microphone check and clean-install/upgrade UI flow:
  enable, record A, explicitly enroll, restart, record B, correct, forget, disable.
- Measure additional processing on short and hour-long recordings against the
  same recordings with recognition off. Target less than 5% added real-time factor.
- Record the frozen policy, source hashes, sample counts, limitations, and packaged
  build identity. Only then set `RELEASE_POLICY`, update its gate assertion, and
  repeat the integration tests. There is no settings or environment override.

These quality, live hardware, and packaged-app gates remain pending; no recognition
accuracy or production-readiness claim is made by the automated smoke tests.

## Historical checks of the original CAM++ worker (2026-11-09)

- 176 notes-core tests and two workflow tests passed, including no per-meeting
  caches, forget/disable races, repeated manual corrections, attachment changes,
  persistence across restart, and note-save rollback.
- 77 storage tests passed, including upgrading enrolled and unremembered caches,
  preserving profiles/names, refusing cache insertion, and excluding imported caches.
- 170 sidecar unit tests plus archive fixtures passed. The real pinned archive
  test confirmed exactly three voice DLLs and the unchanged bin-only budget.
- 560 desktop tests passed with `tauri-test` (17 hardware/external tests ignored).
  The separately run pinned-archive repair test passed with a locked sherpa file,
  a locked voice DLL, a corrupted archive, and repeated successful repair.
- The worker protocol integration executable passed a valid response, native-style
  abort, malformed/oversized stdout and stderr, wrong protocol/model/speaker/vector/
  duration, duplicate samples, timeout with reap, and task-cancellation termination.
  Fault modes exist only in the test executable, never the shipped worker.
- A Windows GUI executable (PE subsystem 2), with embedded production assets,
  passed actual worker extraction on a five-second synthetic tone: one finite
  512-value vector in 0.48 s including startup on the final build. It rejected malformed and >16 MiB
  input and created no app-data files. This checks isolation/plumbing, not quality.
  Built with `cargo rustc -p knegiswhisper --bin knegiswhisper-desktop --features
  tauri/custom-protocol --offline -- -C debug-assertions=no`; this used development
  optimization and was not an installer or release-performance test. Binary SHA-256:
  `31c2b23aa7be7911fd61f7d82219c47bb1e6d59f30ece7740ff74270ec519ec3`.
- All-target Clippy with warnings denied, generated IPC types, 568 frontend tests,
  typecheck/Vite build, and 20 capability-audit tests passed.
- Isolated Edge fixture checks passed: release gate, missing recording, missing
  original turns, explicit enrollment, disable retaining profiles, Forget while off,
  and no horizontal overflow. The six existing speaker-rename visual checks also
  passed. This is UI evidence with invented data.

Reproduce the worker fault checks with
`cargo test -p knegiswhisper --test voice_worker_protocol --offline`.
Set `KW_SHERPA_ARCHIVE` to the pinned archive for the ignored
`voice_runtime::archive_tests` and `known_voices_archive` tests.
Run `node tools/visual-check/known-voices.mjs` against the worktree's fixture Vite
server on port 5197 for the UI checks.

Local evidence is in `.validation/`. Recognition-quality, live microphone,
hour-long timing, and real clean-install/upgrade acceptance remain pending.
