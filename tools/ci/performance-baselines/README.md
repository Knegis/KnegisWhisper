# Windows performance baselines

Use a quiet Windows workstation, the pinned toolchain for the comparison,
WebView2, and the dependencies installed by `npm ci` in `apps/desktop`.
Run from the repository root on a clean revision.

```powershell
node tools/ci/performance.mjs --runner windows-ci --samples 11 --baselines tools/ci/performance-baselines
node tools/ci/performance.mjs --runner local --samples 11 --speech --baselines tools/ci/performance-baselines
node --test tools/ci/performance.test.mjs
```

Append `--offline` to use the local Cargo cache. The speech run requires
the already installed Whisper runtime and multilingual Base. The runner
rebuilds the production frontend. It starts a fresh process for each
observation, uses an isolated profile, makes no model download and runs
no real keyboard injection or microphone capture. Record download time,
actual warm and cold application launch, real destination and network
provider latency separately during installed release checks.

## Reading the results

`target/ci-evidence/performance/<timestamp>/report.json` holds the revision,
test executable hash, frontend assets, Windows and WebView2 builds, CPU,
memory size, compiler, profile, input dimensions, raw samples and summaries.
For local speech it includes SHA-256 for the fixture, model and server.
The test profile is unoptimized. Caches in the OS can survive each fresh
process. Do not apply these thresholds to an installed build.

| Field | Observation |
|---|---|
| launchUs | From the native test entry through fresh SQLite migrations, desktop initialization, WebView2 and enabled first setup action in the production interface. Excludes process loader, visible paint, global hotkey registration, persistent overlay restoration, tray and automatic updates. |
| desktopPeakBytes | Host process peak working set during that launch. Separate WebView2 child processes are excluded. |
| stopUs | Runtime Stop to successful save with a 60-second two-source WAV, typed draft and scripted speech provider. Reopen SQLite and verify the resulting attached note and final transcript after timing. |
| searchUs, searchP90Us | Within-process median and 90th percentile across 50 indexed queries on 5,000 generated notes after a warm-up. Includes the native command through a mock WebView. Ten results per query are verified. |
| modelLoadUs | Local server startup through readiness with Base and four threads. |
| deliveryUs | End of synthetic speech through the real local route, history and synthetic insertion target. |
| firstDictationUs | Cold server startup through delivery using the same fixed WAV, excluding the time a user would spend speaking. |
| modelPeakBytes | Separate Whisper server peak working set after first use. |

## Comparing and updating

Require nine or more independent observations and the same environment
object, including the scenario version. Compare the candidate median with
the higher of the baseline 90th percentile and its median plus three
robust standard deviations (1.4826 times median absolute deviation).
Allow at least one measurement unit and 5% of the median for drift
between sessions. A median equal to the limit passes. In two clean
11-observation Windows speech runs at `b83b3c5`, search p90 shifted
by 4.2% and the median Stop time shifted by 10.8%. The measured
dispersion for Stop already provided a wider allowance. The 5% floor
keeps tightly clustered metrics such as model memory from failing on
a few bytes. The local speech reference is specific to the machine and
runtime in its report. It is not a hosted CI reference.

The test doubles each metric in
turn and checks that only that regression is reported. It also checks
that a single outlier, missing sample or different machine is treated
appropriately.

Review the raw distribution, unexpected outliers, exclusions and machine
description before adding a report as `<runner>-<hardware>-<scenario>.json`.
Keep one reviewed report per environment. Changes to input, timing
boundaries or collection logic require a new scenario number. Never
replace a failing reference with the candidate to clear a comparison.
Retain first attempts and link the baseline revision in the review.

`--baseline path/to/report.json` requires an exact match. The plural
`--baselines` locates a comparable report and warns on unknown machines.
Add `--strict` to require a baseline for release approval. A run with
no comparable reference is measurement only. A matching regression fails
the command even without strict mode.
