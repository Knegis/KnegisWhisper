# Windows release rehearsal

Use this checklist for KNEG-682, with separate engineering and user observations
for KNEG-661 and KNEG-650. A rehearsal checks how reliably the process works.
Only the exact release artifact with its own evidence can be recommended
for publication. Leave unobserved results empty.

## Check the dependency lockfiles

Install `cargo-audit` with `cargo install cargo-audit --locked` and use the pinned
Rust toolchain. With network access, run `node tools/release/advisories.mjs`
from the repository root before a release. The equivalent desktop script is
`npm --prefix apps/desktop run audit:dependencies`. The two checks run
independently. Cargo reports RustSec findings for the workspace lockfile.
The npm check covers production dependencies and fails at high severity.
A missing tool, interrupted check or unavailable advisory service leaves the
check incomplete. Keep the output with the candidate's evidence.
The same script runs every Monday in `.github/workflows/advisories.yml` (KNEG-627).
That run does not replace this one: it reads `main`, not the candidate.

Investigate the affected dependency chain using `cargo tree -i <crate>` or
`npm explain <package>` in the desktop directory. Prefer a compatible
targeted update or an upstream dependency fix. Review lockfile and license
changes, rerun `python tools/licenses/generate.py --check`, the affected tests
and both advisory checks. Record any unresolved Rust finding in `.cargo/audit.toml`
with the reason it stays and what would remove it, and the decision for the
candidate. Do not apply a forced dependency downgrade automatically.
For npm, use `npm update <package>` rather than `npm audit fix`, which also moves
Milkdown past the version its patch is pinned to.

## Prepare the two builds

The operator selects a baseline and a candidate, records both source commits
and keeps the build logs. For the Product Excellence comparison, start at
`7d56697ea2697c20aaff27cd9664d3214f7f9395`. For an actual upgrade test,
use a supported published installer as the old installation. A development
baseline with the same version number cannot prove that upgrade.

From the repository root with Python 3.11 or later, substitute the actual
installer paths and the full source revision used to build the candidate.

```powershell
python tools/release/rehearsal.py prepare `
  --baseline $baselineExe --baseline-revision $baselineCommit `
  --candidate $candidateExe --candidate-revision $candidateCommit `
  --out target/rehearsal
python tools/release/rehearsal.py report target/rehearsal
```

Preparation copies the two installers, records their SHA-256 digests and
creates blank worksheets. Choose a new output directory for another attempt.
Keep the original logs and sheets. The operator must verify the association
between each build and its commit. A file hash alone cannot do this.
Record release tag or local build, CI run, signing status, calendar client
availability, update source and any local build override.

## Set up the lab

* Use a clean, disposable Windows 11 x64 machine or VM snapshot. The installed
  checks require no development tools. Never test upgrades or removal against
  a working profile. Do not copy real notes, account tokens or recordings.
* Two engineers independently repeat the **candidate** cases below. Use
  different reviewer codes. Restore a clean snapshot between independent
  installations and uninstall cases. Preserve each attempt's evidence.
* Compare `Get-FileHash .\candidate\setup.exe -Algorithm SHA256` with
  `SHA256SUMS.txt` and the operator's original digest. Record the observed
  hash, OS and WebView2 builds, CPU, RAM, display scaling, microphone,
  loopback output, paste destination, network, model and language choices.
  Use an empty local text editor and a blank screenshot canvas.
* Use fictional material. For example, say “We chose the blue cover.
  Sam will send the draft on Friday. Review the budget.” Leave the last
  task unassigned. Type “Private test note 924” during the meeting.
  For bilingual checks use “Vi väljer det blå omslaget”, “Sam will send the
  draft on Friday”, then “Nästa möte är på måndag”.
* Use only authorized test providers. Record any skipped provider or device
  and the reason. Keep logs free of credentials, participant names, recordings
  and transcript contents. Evidence references can be local test IDs.

## Installed checks

In `checks.csv` fill in `primary` or `repeat`, the reviewer code, the measured
candidate SHA-256, result (`pass`, `fail` or `blocked`) and an evidence reference
for each row. Record deviations and ticket IDs in `blocker`. Keep an environment
sheet with the observations above and record times in UTC.

| Case | Action and acceptance condition |
|---|---|
| install | Install through NSIS with the expected administrator prompt. Check the missing WebView2 path separately. Confirm app version and shortcut, launch without Node or Rust, and note the first-run state. |
| startup | Time launch to usable controls. Check the recommended local model, actual download size and processing disclosure before consent. Interrupt installation, retry and time download separately. Test the microphone and shortcut. Restart offline and confirm settings. |
| dictation | Dictate a unique sentence into another application with the shortcut. Verify one insertion. Deny insertion, check history, disable history and verify Copy on a different page before quitting. After restart check the enabled-history copy and the absence of a new disabled-history row. |
| screenshot | Take a snip of a blank canvas just before dictation. Confirm the editor gets text exactly once. Paste into an image editor and compare the picture. Repeat while making a newer copy. The newer copy must survive. Then copy a file in Explorer and dictate one sentence. The editor must get the text once, and the file must still paste into a folder. Record destination and clipboard behavior. |
| capture | Use microphone and system audio with distinct markers, then Stop with personal notes pending. Repeat with an unavailable save target on disposable storage. Check both device indicators, capture end status and audible playback. A marker spoken after confirmed Stop must be absent. Verify real device release before retrying. |
| recovery | Interrupt capture on the test VM. Reopen, recover via Activity twice and restart again. Check text, personal notes, playback and exactly one result. Repeat with an interrupted import, summary and language correction. Verify explicit consent on remote retry. Permanently deleted and discarded audio must stay gone. |
| language | Retain audio. On multilingual Whisper switch Swedish to English and back while speaking. Check both windows, boundary timestamps, final text and uninterrupted playback. Check an unsupported provider's message. Start another meeting in the wrong language. Cancel the correction once, review and approve the next. Check edits and playback after reopening. |
| export | Import fictional media, edit a note and summary, undo while saving, reopen, search, replay and follow a decision to its source. Verify omitted owners and dates. Export and inspect all three sharing presets and reimport to a clean profile. Summary only must exclude private text and audio. Confirm local exports stay readable. |
| upgrade | Seed settings, history, notes, a trashed item, pending work and a recording using each supported previous release. Run the new installer over it. Verify data, search, playback, retries and uninstall registration after two restarts. Record old and new hashes. Check the migration matrix separately. |
| update | In Settings > Advanced > Diagnostics, check that automatic update checks are on by default. Test the manual check, offline failure and recovery. Confirm Up to date for the latest public release. Confirm behavior against the actual public release list, including preview versions. Verify there is no silent replacement. A same-version development build cannot demonstrate a newer-version notice. |
| uninstall | Complete the [Windows uninstall matrix](RELEASING.md#windows-uninstall-acceptance), including both entry points, retention, cancellation, UAC, locks, reinstall and unrelated-file sentinels. Link its results. |

## Observe new users

Recruit at least five first-time users per build, with distinct cohorts and
comparable machines, connectivity and tasks. No coaching during the first
attempt. Give the same short prompts in the same order. Only the observer
sees the acceptance conditions. Record any help after a participant asks for it.
Use the same participant code for that session's later return task.

| Task | Prompt |
|---|---|
| setup | Put a short spoken sentence into this empty document. |
| paste | Take a screenshot, dictate a second sentence and use the screenshot again. |
| settings | Change the microphone, enable meeting summaries and check both settings after a restart. |
| meeting | Start a meeting, add a private note, stop and find the result. |
| review | Find the decision, replay its source and check who promised to do what. |
| language | Correct the language during the bilingual meeting. Fix a completed meeting that started in the wrong language. |
| privacy | Explain where speech and text go. Set up processing on this computer only. |
| share | Give a colleague only the recap. Explain what the recipient will get. |
| return | After a break, reopen the recent note and start another meeting using the keyboard. |

In `observations.csv` use `completed`, `failed` or `unavailable`. Reserve
`unavailable` for a missing feature. Record actual attempts even on failure.
Time from the prompt to the observed result. Include the download in
`elapsed_s` and enter its duration separately in `download_s` (zero if none).
Enter the count of interventions and wrong turns, ask for a 1–10 experience
rating and note surprises. Record any silent loss or continued capture in
`blocker`. Add one full set of rows per additional participant.

## Decide and record

Run `python tools/release/rehearsal.py report target/rehearsal --strict`
on the operator's machine. It rechecks both files, reports missing evidence,
separates help and failures and calculates medians. Its exit status describes
worksheet completeness. It cannot verify participation or authorize release.
Keep each run and the raw sheets locally. Share only redacted results.

1. Compare first dictation against 120 seconds excluding downloads. Compare
   help, wrong turns, surprises, failures, time and ratings by task and build.
   Check returning-user navigation before changing the default landing view.
   Never substitute the earlier heuristic scores for observations.
2. Review native, simulated and installed results separately. Attach the
   workflow inventory, migration results, measured performance comparisons,
   20 comparable CI links including first attempts, outstanding failures and
   any untested platforms. macOS and Linux bundles are experimental.
3. Record **Hold** for silent work loss, continued capture after confirmed
   Stop, an unresolved high-priority loss defect or incomplete release evidence.
   Name the owner, issue, affected build and next verification. Otherwise
   record an explicit recommendation for the exact artifact and the two
   reviewers' conclusions. Follow the [release process](RELEASING.md) for
   separate publication approval.
