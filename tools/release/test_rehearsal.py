"""Fixture-only tests. No installer is launched and no human observations are created outside a temporary directory."""
from pathlib import Path
import tempfile
import unittest

import rehearsal as r


class RehearsalTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.inputs = {}
        for index, name in enumerate(r.COHORTS):
            path = self.root / (name + ".exe")
            path.write_bytes(b"MZfixture-" + name.encode())
            self.inputs[name] = (str(index) * 40, path)
        self.out = self.root / "kit"
        self.manifest = r.prepare(self.out, self.inputs)
        self.sha = self.manifest["candidate"]["sha256"]

    def rewrite(self, name, fields, transform):
        path = self.out / name
        rows = list(r.read_sheet(path, fields))
        transform(rows)
        path.unlink()
        r.write_sheet(path, fields, rows)

    def fill_example(self):
        def checks(rows):
            for row in rows:
                row.update(result="pass", reviewer_id=row["role"], candidate_sha256=self.sha, evidence="fixture")
        self.rewrite("checks.csv", r.CHECK_FIELDS, checks)

        def observations(rows):
            for row in rows:
                row.update(outcome="completed", elapsed_s="150", download_s="30",
                           help_count="0", wrong_turns="0", rating="7")
                if row["build"] == "baseline" and row["task"] == "language":
                    row["outcome"] = "unavailable"
        self.rewrite("observations.csv", r.OBS_FIELDS, observations)

    def test_blank_worksheets_are_not_evidence_and_cannot_be_overwritten(self):
        complete, text = r.report(self.out)
        self.assertFalse(complete)
        self.assertIn("0/22", text)
        self.assertIn("0 complete sessions", text)
        with self.assertRaises(FileExistsError):
            r.prepare(self.out, self.inputs)

    def test_detects_replaced_bytes_and_same_source(self):
        (self.out / "candidate" / "setup.exe").write_bytes(b"MZfixture-changed!!")
        with self.assertRaisesRegex(ValueError, "identity mismatch"):
            r.report(self.out)
        with self.assertRaisesRegex(ValueError, "same revision"):
            r.prepare(self.root / "same", dict.fromkeys(r.COHORTS, self.inputs["baseline"]))

    def test_downloads_are_separate_and_assisted_success_is_distinct(self):
        self.fill_example()
        complete, text = r.report(self.out)
        self.assertTrue(complete)
        self.assertIn("5 of 5 attempted", text)
        self.assertIn("| language | 0 | 5 |", text)
        self.rewrite("observations.csv", r.OBS_FIELDS,
                     lambda rows: rows[0].update(help_count="1", wrong_turns="2", unexpected="example"))
        complete, text = r.report(self.out)
        self.assertTrue(complete)
        self.assertIn("4 of 5 attempted", text)
        self.assertIn("| setup | 5 | 0 | 5 | 4 | 120.0 | 30.0 | 1 | 2 | 1 | 7.0 |", text)
        self.assertNotIn("example", text)

    def test_same_reviewer_or_wrong_hash_cannot_pass(self):
        self.fill_example()
        self.rewrite("checks.csv", r.CHECK_FIELDS,
                     lambda rows: [row.update(reviewer_id="same") for row in rows])
        with self.assertRaisesRegex(ValueError, "independent"):
            r.report(self.out)
        self.rewrite("checks.csv", r.CHECK_FIELDS, lambda rows: rows[0].update(candidate_sha256="b" * 64))
        with self.assertRaisesRegex(ValueError, "installer hash"):
            r.report(self.out)

    def test_a_missing_case_or_failed_install_holds_review(self):
        self.fill_example()
        self.rewrite("checks.csv", r.CHECK_FIELDS, lambda rows: rows.pop())
        self.assertFalse(r.report(self.out)[0])
        self.rewrite("checks.csv", r.CHECK_FIELDS, lambda rows: rows[0].update(result="fail"))
        self.assertIn("Failed or blocked 1", r.report(self.out)[1])

    def test_missing_participants_and_blockers_are_visible(self):
        self.fill_example()
        self.rewrite("observations.csv", r.OBS_FIELDS, lambda rows: rows[-1].update(blocker="capture"))
        self.assertFalse(r.report(self.out)[0])
        self.rewrite("observations.csv", r.OBS_FIELDS, lambda rows: rows.pop())
        self.assertFalse(r.report(self.out)[0])
        self.assertIn("4 complete sessions", r.report(self.out)[1])

    def test_invalid_times_and_reused_participant_are_rejected(self):
        self.fill_example()
        self.rewrite("observations.csv", r.OBS_FIELDS, lambda rows: rows[-1].update(download_s="151"))
        with self.assertRaisesRegex(ValueError, "timings"):
            r.report(self.out)
        self.rewrite("observations.csv", r.OBS_FIELDS,
                     lambda rows: rows[-1].update(download_s="30", participant_id="b1"))
        with self.assertRaisesRegex(ValueError, "reuse"):
            r.report(self.out)


if __name__ == "__main__":
    unittest.main()
