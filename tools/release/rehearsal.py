"""Prepare offline Windows rehearsal materials and summarize manually recorded outcomes.

The build operator supplies revision IDs. Hashing verifies the file that the
operator selected. It cannot infer provenance or human results from a binary.
"""
import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
import re
import shutil
import statistics
import sys


ROOT = Path(__file__).resolve().parents[2]
COHORTS = ("baseline", "candidate")
ROLES = ("primary", "repeat")
CASES = ("install", "startup", "dictation", "screenshot", "capture", "recovery",
         "language", "export", "upgrade", "update", "uninstall")
TASKS = ("setup", "paste", "settings", "meeting", "review", "language", "privacy", "share", "return")
CHECK_FIELDS = ("role", "case", "reviewer_id", "candidate_sha256", "result", "evidence", "blocker")
OBS_FIELDS = ("build", "participant_id", "task", "outcome", "elapsed_s", "download_s",
              "help_count", "wrong_turns", "rating", "unexpected", "blocker")
CODE = re.compile(r"[A-Za-z0-9_-]{1,32}")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_sheet(path, fields, rows):
    with path.open("x", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields)
        writer.writeheader()
        writer.writerows(rows)


def read_sheet(path, fields):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        reader = csv.DictReader(stream)
        if tuple(reader.fieldnames or ()) != fields:
            raise ValueError(f"{path.name} has unexpected headers")
        for number, row in enumerate(reader, 2):
            if None in row or None in row.values():
                raise ValueError(f"{path.name} row {number} has missing or extra fields")
            yield {key: value.strip() for key, value in row.items()}


def prepare(directory, inputs):
    manifest = {}
    for build in COHORTS:
        revision, source = inputs[build]
        if not re.fullmatch(r"[a-f0-9]{40}", revision):
            raise ValueError(f"Expected full source revision for {build}")
        if source.suffix.lower() != ".exe" or not source.is_file():
            raise ValueError(f"Expected an installer for {build}")
        with source.open("rb") as stream:
            if stream.read(2) != b"MZ":
                raise ValueError(f"{build} does not look like a Windows executable")
        manifest[build] = {"revision": revision, "sha256": digest(source), "bytes": source.stat().st_size}
    for key in ("revision", "sha256"):
        if manifest["baseline"][key] == manifest["candidate"][key]:
            raise ValueError("The two builds have the same " + key)
    directory.mkdir(parents=True, exist_ok=False)
    for build in COHORTS:
        target = directory / build / "setup.exe"
        target.parent.mkdir()
        shutil.copyfile(inputs[build][1], target)
        if digest(target) != manifest[build]["sha256"]:
            raise ValueError(f"The {build} installer changed during copying")
    (directory / "builds.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    (directory / "SHA256SUMS.txt").write_text("".join(
        f"{manifest[key]['sha256']}  {key}/setup.exe\n" for key in COHORTS), encoding="utf-8")
    for name in ("RELEASE_CHECKLIST.md", "RELEASING.md"):
        shutil.copyfile(ROOT / "docs" / name, directory / name)
    write_sheet(directory / "checks.csv", CHECK_FIELDS,
                ({"role": role, "case": case} for role in ROLES for case in CASES))
    write_sheet(directory / "observations.csv", OBS_FIELDS,
                ({"build": build, "participant_id": build[0].upper() + str(index), "task": task}
                 for build in COHORTS for index in range(1, 6) for task in TASKS))
    return manifest


def verify_files(directory):
    manifest = json.loads((directory / "builds.json").read_text(encoding="utf-8"))
    for build in COHORTS:
        entry = manifest[build]
        path = directory / build / "setup.exe"
        if (not re.fullmatch(r"[a-f0-9]{40}", entry["revision"])
                or entry["bytes"] != path.stat().st_size or entry["sha256"] != digest(path)):
            raise ValueError(f"{build} build identity mismatch")
    if any(manifest["baseline"][k] == manifest["candidate"][k] for k in ("revision", "sha256")):
        raise ValueError("The baseline and candidate must be distinct")
    return manifest


def installed_checks(directory, expected):
    seen, passed, blocked, reviewers = set(), set(), set(), {}
    for row in read_sheet(directory / "checks.csv", CHECK_FIELDS):
        key = role, case = row["role"], row["case"]
        if role not in ROLES or case not in CASES or key in seen:
            raise ValueError(f"Invalid or duplicate installed case {key}")
        seen.add(key)
        result = row["result"]
        if row["blocker"]:
            blocked.add(key)
        if not result:
            continue
        if result not in ("pass", "fail", "blocked"):
            raise ValueError(f"Unexpected result for {key}")
        if result != "pass":
            blocked.add(key)
            continue
        who = row["reviewer_id"].lower()
        if not CODE.fullmatch(who) or reviewers.setdefault(role, who) != who:
            raise ValueError(f"Use one reviewer code for {role}")
        if row["candidate_sha256"].lower() != expected or not row["evidence"]:
            raise ValueError(f"Missing evidence or wrong installer hash for {key}")
        passed.add(key)
    if len(set(reviewers.values())) < len(reviewers):
        raise ValueError("The repeat must be independent")
    required = len(ROLES) * len(CASES)
    return (len(passed) == required and not blocked,
            f"Installed cases passed {len(passed)}/{required}. Failed or blocked {len(blocked)}.")


def observation(row):
    outcome = row["outcome"]
    if outcome == "unavailable":
        return {"outcome": outcome}
    if outcome not in ("completed", "failed"):
        raise ValueError("Use completed, failed or unavailable")
    elapsed, download = float(row["elapsed_s"]), float(row["download_s"])
    help_count, wrong, rating = (int(row[key]) for key in ("help_count", "wrong_turns", "rating"))
    if (not math.isfinite(elapsed) or not 0 <= download <= elapsed or elapsed <= 0
            or min(help_count, wrong) < 0 or not 1 <= rating <= 10):
        raise ValueError("Check timings, counts and rating")
    return {"outcome": outcome, "time": elapsed - download, "download": download,
            "help": help_count, "wrong": wrong, "rating": rating, "unexpected": bool(row["unexpected"])}


def median(rows, key):
    return f"{statistics.median(r[key] for r in rows):.1f}" if rows else "—"


def observations(directory):
    seen, people, blocked = set(), {}, set()
    for row in read_sheet(directory / "observations.csv", OBS_FIELDS):
        build, person, task = row["build"], row["participant_id"].lower(), row["task"]
        key = build, person, task
        if build not in COHORTS or not CODE.fullmatch(person) or task not in TASKS or key in seen:
            raise ValueError(f"Invalid or duplicate observation {key}")
        seen.add(key)
        if row["blocker"]:
            blocked.add(key)
        if not row["outcome"]:
            continue
        cohort, tasks = people.setdefault(person, (build, {}))
        if cohort != build:
            raise ValueError("Do not reuse first-time participant codes across cohorts")
        try:
            tasks[task] = observation(row)
        except ValueError as exc:
            raise ValueError(f"Observation {key} needs attention. {exc}") from exc
    candidate_blocks = sum(key[0] == "candidate" for key in blocked)
    lines = [f"Observed blockers · baseline {len(blocked) - candidate_blocks}, candidate {candidate_blocks}."]
    ready = candidate_blocks == 0
    for build in COHORTS:
        sessions = [tasks for cohort, tasks in people.values() if cohort == build]
        complete = sum(len(tasks) == len(TASKS) for tasks in sessions)
        ready &= complete >= 5 and complete == len(sessions)
        lines.extend(["", f"## {build.title()} · {complete} complete sessions", "",
                      "| Task | Tried | Unavailable | Completed | Unaided | Net s | Download s | Help | Wrong turns | Unexpected | Rating |",
                      "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"])
        for task in TASKS:
            rows = [tasks[task] for tasks in sessions if task in tasks]
            tried = [r for r in rows if r["outcome"] != "unavailable"]
            done = [r for r in tried if r["outcome"] == "completed"]
            unaided = [r for r in done if not r["help"]]
            if len(tried) < 5 and (build == "candidate" or task != "language"):
                ready = False
            fields = (task, len(tried), len(rows) - len(tried), len(done), len(unaided),
                      median(done, "time"), median(tried, "download"),
                      *(sum(r[key] for r in tried) for key in ("help", "wrong", "unexpected")),
                      median(tried, "rating"))
            lines.append("| " + " | ".join(map(str, fields)) + " |")
        setup = [tasks["setup"] for tasks in sessions if "setup" in tasks and tasks["setup"]["outcome"] != "unavailable"]
        met = sum(r["outcome"] == "completed" and not r["help"] and r["time"] <= 120 for r in setup)
        lines.extend(["", f"Unaided first dictation in 120 seconds excluding downloads · {met} of {len(setup)} attempted."])
    return ready, lines


def report(directory):
    manifest = verify_files(directory)
    passed, engineering = installed_checks(directory, manifest["candidate"]["sha256"])
    observed, study = observations(directory)
    complete = passed and observed
    lines = ["# Windows rehearsal", "", "Ready for manual evidence review." if complete else
             "**Hold.** Review missing observations, failed cases and recorded blockers.", ""]
    for build in COHORTS:
        lines.append(f"* {build.title()} `{manifest[build]['revision']}` · SHA-256 `{manifest[build]['sha256']}`")
    lines.extend(["", engineering, *study, "",
                  "Timing and ratings are medians. Net time uses completed tasks only.",
                  "A complete worksheet still requires review of task failures, CI history,",
                  "platform gaps, evidence and an explicit release decision."])
    return complete, "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    init = commands.add_parser("prepare")
    for build in COHORTS:
        init.add_argument("--" + build, type=Path, required=True)
        init.add_argument("--" + build + "-revision", required=True)
    init.add_argument("--out", type=Path, required=True)
    view = commands.add_parser("report")
    view.add_argument("directory", type=Path)
    view.add_argument("--strict", action="store_true", help="Exit 1 if evidence collection is incomplete")
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(args.out, {key: (getattr(args, key + "_revision"), getattr(args, key)) for key in COHORTS})
        print(args.out / "RELEASE_CHECKLIST.md")
        return 0
    complete, summary = report(args.directory)
    print(summary)
    return int(args.strict and not complete)


if __name__ == "__main__":
    try:
        # Keep the Markdown report usable when stdout goes to a Windows file.
        sys.stdout.reconfigure(encoding="utf-8")
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError, csv.Error) as error:
        sys.exit(f"Rehearsal failed. {error}")
