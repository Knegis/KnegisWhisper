"""Run an exploratory voice-window comparison against local WAV files and Sherpa output."""
import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import subprocess
import wave
from math import isfinite
from time import perf_counter

from voice_windows import align, compare_all, contextual, corroborate, match, read_turns, separation


# Bound each JSON response (up to 512 floats per window) well below the 16 MiB worker limit.
BATCH = 1024


def validate_audio(wav, starts):
    with wave.open(str(wav)) as reader:
        if (reader.getframerate(), reader.getnchannels(), reader.getsampwidth()) != (16000, 1, 2):
            raise ValueError("expected 16 kHz mono PCM16")
        duration = reader.getnframes()/16000
    if not starts or any(not isfinite(s) or s < 0 or s+5 > duration for s in starts):
        raise ValueError("missing or out-of-range windows")
    if any(b < a+5 for a, b in zip(starts, starts[1:])):
        raise ValueError("overlapping or unordered windows")
    return duration


def extract(args, wav, starts, digest, duration):
    turns = [dict(start_seconds=s, end_seconds=s+5, speaker=i) for i, s in enumerate(starts)]
    request = dict(version=1, library=str(args.library.resolve()), model=str(args.model.resolve()),
                   wav=str(wav), sha256=digest, duration=duration, turns=turns)
    result = subprocess.run([args.app.resolve(), "--known-voices-worker"], check=True,
                            input=json.dumps(request).encode(), capture_output=True,
                            timeout=min(600, 30+duration*.1))
    response = json.loads(result.stdout)
    vectors = {s["speaker_id"]: s["embedding"] for s in response["samples"]}
    expected = [f"speaker_{i}" for i in range(len(starts))]
    if (response["version"] != 1 or len(response["samples"]) != len(expected)
            or set(vectors) != set(expected)):
        raise ValueError("incomplete voice worker result")
    return response["model_id"], [vectors[k] for k in expected]


def tally(predictions, labels, enrolled):
    counts = Counter()
    for name, actual in zip(predictions, labels, strict=True):
        if actual is None:
            counts["skipped"] += 1
            counts["named_skipped"] += name is not None
        elif actual not in enrolled:
            counts["unknown"] += 1
            counts["false_accept"] += name is not None
        elif name is None:
            counts["missed"] += 1
        else:
            counts["correct" if actual == name else "wrong"] += 1
    return counts


def preflight(path):
    manifest = json.loads(path.read_text(encoding="utf-8-sig"))
    base = path.parent
    settings = manifest["settings"]
    if not isinstance(settings, list) or not settings or len(set(settings)) != len(settings):
        raise ValueError("invalid settings")
    records = []
    for split in ("enroll", "evaluate"):
        if not manifest[split]:
            raise ValueError(f"no {split} recordings")
        for rec in manifest[split]:
            wav = (base / rec["wav"]).resolve()
            turns = {}
            if split == "enroll":
                starts, labels = zip(*rec["samples"], strict=True)
            else:
                labels = rec["labels"]
                if not isinstance(labels, list) or set(rec["turns"]) != set(settings):
                    raise ValueError("invalid labels or inconsistent diarization settings")
                starts = range(0, len(labels)*5, 5)
                for key, filename in rec["turns"].items():
                    turns[key] = read_turns((base / filename).read_text(encoding="utf-8-sig"))
            for name in labels:
                if name is None and split == "evaluate":
                    continue
                if not isinstance(name, str) or not name.strip():
                    raise ValueError("empty or invalid speaker label")
            duration = validate_audio(wav, starts)
            records.append(dict(wav=wav, starts=starts, labels=labels, turns=turns,
                                duration=duration, individual=rec.get("individual_labels", True)))
    seen = set()
    for rec in records:
        with rec["wav"].open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        if digest in seen:
            raise ValueError("repeated recording across sessions")
        seen.add(digest)
        rec["digest"] = digest
    return records


def run(args):
    threshold = getattr(args, "threshold", .90)
    if not 0 <= threshold <= 1:
        raise ValueError("threshold must be between zero and one")
    started = perf_counter()
    records = preflight(args.manifest)
    timings = Counter(preflight=perf_counter() - started)
    profiles = defaultdict(list)
    models = set()
    report, recordings, experimental = {}, [], {}
    for rec in records:
        starts, labels = rec["starts"], rec["labels"]
        vectors = []
        before = perf_counter()
        for offset in range(0, len(starts), BATCH):
            model, batch = extract(args, rec["wav"], starts[offset:offset+BATCH],
                                   rec["digest"], rec["duration"])
            models.add(model)
            if len(models) != 1:
                raise ValueError("mixed voice models")
            vectors.extend(batch)
        recordings.append(dict(audio_seconds=rec["duration"], windows=len(starts),
                               extraction_seconds=perf_counter()-before))
        if not rec["turns"]:
            for name, vector in zip(labels, vectors, strict=True):
                profiles[name].append(vector)
            continue
        methods = compare_all(profiles, vectors, timings)
        direct = {m: [match(row) for row in scores] for m, scores in methods.items()}
        for setting, turns in rec["turns"].items():
            before = perf_counter()
            dominant, clean = align(turns, len(labels))
            summary = report.setdefault(setting, dict(groups=[], pairs=Counter(),
                                                       recognition=defaultdict(Counter)))
            summary["groups"].append(len({s for _, _, s in turns}))
            if rec["individual"]:
                summary["pairs"].update(separation(dominant, labels))
            timings[f"alignment_pairs_{setting}"] += perf_counter() - before
            for method, scores in methods.items():
                before = perf_counter()
                supported = contextual(scores, clean, direct[method], threshold)
                timings[f"context_{method}"] += perf_counter() - before
                if method == "centroid":
                    # Keep exploratory counts separate so the first-pass report stays comparable.
                    before = perf_counter()
                    confirmed, reunited = corroborate(direct[method], supported, dominant, turns)
                    trial = experimental.setdefault(setting, dict(recognition=Counter(), pairs=Counter()))
                    trial["recognition"].update(tally(confirmed, labels, profiles))
                    if rec["individual"]:
                        trial["pairs"].update(separation(reunited, labels))
                    timings["corroboration"] += perf_counter() - before
                for key, predicted in [(method, direct[method]), (method+"_context", supported)]:
                    summary["recognition"][key].update(tally(predicted, labels, profiles))
    timings["total"] = perf_counter() - started
    return dict(model=models.pop(), threshold=threshold, results=report, recordings=recordings, seconds=timings,
                corroborated=experimental)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("manifest", "app", "library", "model"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--threshold", type=float, default=.90)
    print(json.dumps(run(parser.parse_args()), indent=2))
