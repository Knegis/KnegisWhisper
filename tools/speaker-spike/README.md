# Speaker-recognition spike scripts (throwaway)

The two scripts behind `docs/SPEAKER_RECOGNITION_SPIKE.md` (KNEG-319, 2026-09-25). They are
not part of the product and nothing imports them; they are kept so the measurement can be
re-run rather than trusted.

- `speaker_spike.py` — route 1 on transcription segments, and route 2 (prepend a reference clip,
  run the shipped diarisation CLI).
- `spike2.py` — route 1 on diarisation turns, with a control set of unrelated voices.

Run from a scratch directory (they write their reports beside themselves), read-only against
the application's database and recordings under `%APPDATA%\KnegisWhisper`:

```
python -m venv venv
venv\Scripts\pip install sherpa-onnx==1.13.8 numpy
copy <repo>\tools\speaker-spike\*.py .
venv\Scripts\python speaker_spike.py
venv\Scripts\python spike2.py
```

Needs Python 3.14 and the two diarisation models installed by Settings > Meetings > Speaker
labels.

## Comparing five-second windows (KNEG-319)

Run `compare_windows.py` with Python 3.11+ to compare multiple samples per
speaker, neighbouring windows and diarization settings. This is exploratory.
Use the separate frozen evaluation in [Known voices](../../docs/KNOWN_VOICES.md)
for release decisions. No settings, profiles or app databases are modified.

Supply a local JSON manifest, the trusted desktop executable, the pinned
Sherpa C API DLL and the matching CAMPPlus model. Keep the manifest, audio
and diarizer output outside version control. Paths inside the manifest are
relative to its directory. For example, from the repository root run

```text
python tools/speaker-spike/compare_windows.py manifest.json APP_EXE DLL MODEL
python -B -m unittest discover -s tools/speaker-spike
```

```json
{
  "settings": ["0.5", "0.75"],
  "enroll": [
    {"wav": "one.wav", "samples": [[5, "a"], [15, "b"], [25, "a"]]},
    {"wav": "two.wav", "samples": [[0, "b"]]}
  ],
  "evaluate": [
    {"wav": "three.wav", "labels": ["a", null, "guest1", "b"],
     "turns": {"0.5": "three-default.txt", "0.75": "three-candidate.txt"}}
  ]
}
```

Use mono 16 kHz PCM16 WAV. Each enrolment pair is the start time in
seconds and a confirmed person. Give each evaluation window a label in
order from zero in five-second steps. Use null for mixed or unclear clips.
Use distinct labels for guests. Set `"individual_labels": false` on a
recording if several strangers share one label. That excludes the recording
from pair counts and still measures false accepts. Keep episodes disjoint
and manually verify the association of each WAV with each Sherpa stdout
file. Follow the [diarizer instructions](../../docs/KNOWN_VOICES.md) once
per setting, changing only the clustering threshold.

The worker processes independent windows in memory. Compare the normalized
mean reference, closest individual reference and mean of the top two scores
per person at the same cosine floor and lead (0.03). The default floor
of 0.90 reproduces the older CAM++ experiment. Pass `--threshold` with
a separately calibrated value for the model under test. The exploratory
ResNet34 LM run used 0.52543. This is not a production policy. Context can
recover an unnamed window when its leading name agrees with nearby direct
matches within two windows on either side. Each intervening window must
have one diarizer label and at least four seconds of coverage. The pooled
scores must pass both gates. This requires lookahead and can still fail if
the diarizer misses a speaker change.

Pair counts compare dominant labels within each recording. A split means
two windows of the same person have different labels. A merge means two
different people share one label. Missing windows are counted separately.
Group totals include short turns outside the labelled windows. Pair counts
do not measure time-based diarization error. Absent counters mean zero.

The runner validates the complete manifest, audio headers, duplicate recording
hashes and turn files before inference. It requests up to 1,024 windows per
worker to leave room under the 16 MiB response cap. Each batch rechecks
recording identity. Workers still fail closed on errors and timeouts. Results
are in memory until the run finishes. No voice vectors are written to disk.

The output includes per-recording extraction times and stage timings in
seconds. Nearest and top-two share a pass. Timings for alignment and pair
counts exclude running Sherpa, since this tool consumes saved turn files.
Measure the diarizer separately using the same input and thread count.

The exploratory `corroborated` section uses the centroid method. Each proposed
name needs two directly matched five-second windows in the same recording.
Context matches cannot supply those votes. Windows can still be correlated.
The separate pair analysis groups fragments that agree on one direct identity
unless their turns overlap. It never writes those labels into a recording.
The grouping is for evaluation only and can fail when a voice is missing
from the reference set. Compare against the original `results` and repeat
with one or more people deliberately withheld from enrolment.
