"""Offline five-second voice matching experiments. No profile writes or release policy changes."""
from collections import Counter
import re
from math import ceil, floor, isfinite
from time import perf_counter

from evaluate import normalize


def dot(a, b):
    return sum(x*y for x, y in zip(a, b, strict=True))


def centroid(vectors):
    return normalize([sum(column) for column in zip(*vectors, strict=True)])


def compare_all(profiles, windows, timings):
    """Share normalized vectors and sample scores, keeping one vote per person."""
    started = perf_counter()
    references = {}
    for person, vectors in profiles.items():
        samples = [normalize(v) for v in vectors]
        if not samples or person is None:
            raise ValueError("missing reference")
        references[person] = (centroid(samples), samples)
    if not references:
        raise ValueError("no profiles")
    windows = [normalize(v) for v in windows]
    timings["normalization"] += perf_counter() - started
    started = perf_counter()
    centers = [{n: dot(v, center) for n, (center, _) in references.items()} for v in windows]
    timings["centroid"] += perf_counter() - started
    started = perf_counter()
    nearest, top_two = [], []
    for vector in windows:
        best, pair = {}, {}
        for person, (_, samples) in references.items():
            first = second = float("-inf")
            for sample in samples:
                value = dot(vector, sample)
                if value > first:
                    second, first = first, value
                elif value > second:
                    second = value
            best[person] = first
            pair[person] = (first + second)/2 if len(samples) > 1 else first
        nearest.append(best)
        top_two.append(pair)
    timings["nearest_and_top_two"] += perf_counter() - started
    return dict(centroid=centers, nearest=nearest, top_two=top_two)


def compare(profiles, windows, method):
    return compare_all(profiles, windows, Counter())[method]


def match(scores, threshold=.90):
    ranked = sorted(scores, key=scores.get, reverse=True)
    first = ranked[0]
    runner = scores[ranked[1]] if len(ranked) > 1 else -1
    if scores[first] >= threshold and scores[first] - runner >= .03:
        return first
    return None


def read_turns(stdout):
    turns = []
    for line in stdout.splitlines():
        m = re.fullmatch(r"([0-9.]+) -- ([0-9.]+) speaker_([0-9]+)", line.strip())
        if m:
            a, b, speaker = m.groups()
            if not float(a) < float(b) or not isfinite(float(b)):
                raise ValueError("invalid turn")
            turns.append((float(a), float(b), int(speaker)))
        elif " -- " in line:
            raise ValueError("malformed turn")
    if not turns:
        raise ValueError("no turns")
    return turns


def align(turns, count):
    """Return dominant labels for measurement and unambiguous ones for context."""
    dominant, clean = [], []
    coverage = [Counter() for _ in range(count)]
    for a, b, speaker in turns:
        for i in range(max(0, floor(a/5)), min(count, ceil(b/5))):
            seconds = min(b, i*5+5) - max(a, i*5)
            if seconds > 0:
                coverage[i][speaker] += seconds
    for covered in coverage:
        first = covered.most_common(1)[0][0] if covered else None
        dominant.append(first)
        clean.append(first if len(covered) == 1 and covered[first] >= 4 else None)
    return dominant, clean


def contextual(scores, clean, initial=None, threshold=.90):
    """One meeting only. Never propagate a recovered match into another window."""
    if len(scores) != len(clean):
        raise ValueError("window count mismatch")
    if initial is None:
        initial = [match(row, threshold) for row in scores]
    result = initial.copy()
    for i, row in enumerate(scores):
        if initial[i] is not None or clean[i] is None:
            continue
        name = max(row, key=row.get)
        support = []
        for step in (-1, 1):
            for distance in (1, 2):
                k = i + step * distance
                if not 0 <= k < len(clean) or clean[k] != clean[i]:
                    break
                if initial[k] is not None:
                    support.append(k)
        if not support or any(initial[k] != name for k in support):
            continue
        pooled = {n: (row[n] + sum(scores[k][n] for k in support))/(1+len(support))
                  for n in row}
        if match(pooled, threshold) == name:
            result[i] = name
    return result


def separation(labels, truth):
    """Count pair errors within one recording. None is unannotated or missing."""
    pairs = Counter()
    people, groups, joint = Counter(), Counter(), Counter()
    seen = 0
    for label, person in zip(labels, truth, strict=True):
        if person is None:
            continue
        if label is None:
            pairs["missing"] += 1
            continue
        # Compare with previous windows by frequency instead of enumerating pairs.
        same = people[person]
        both = joint[label, person]
        pairs["same"] += same
        pairs["different"] += seen - same
        pairs["split"] += same - both
        pairs["merged"] += groups[label] - both
        seen += 1
        people[person] += 1
        groups[label] += 1
        joint[label, person] += 1
    return pairs


def corroborate(direct, context, groups, turns):
    """Require independent direct matches. Only reunite unambiguous, non-overlapping groups."""
    votes = Counter(n for g, n in zip(groups, direct, strict=True)
                    if g is not None and n is not None)
    supported = [n if g is not None and votes[n] >= 2 else None
                 for g, n in zip(groups, context, strict=True)]
    evidence = {}
    for g, name in zip(groups, direct):
        if g is not None and name is not None:
            evidence.setdefault(g, set()).add(name)
    owners = {g: next(iter(names)) for g, names in evidence.items() if len(names) == 1}
    blocked = set()
    ends = {}
    for start, end, g in sorted(turns):
        name = owners.get(g)
        if name is None:
            continue
        if start < ends.get(name, 0):
            blocked.add(name)
        ends[name] = max(ends.get(name, 0), end)
    merged = []
    for group in groups:
        owner = owners.get(group)
        if owner is not None and votes[owner] >= 2 and owner not in blocked:
            merged.append(("matched", owner))
        else:
            merged.append(group)
    return supported, merged
