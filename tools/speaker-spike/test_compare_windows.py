import json
import random
import tempfile
import unittest
import wave
from collections import Counter
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from compare_windows import run
from voice_windows import align, compare_all, separation


class RunnerTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.args = SimpleNamespace(manifest=root/"manifest.json")
        for i in [1, 2]:
            with wave.open(str(root/f"{i}.wav"), "wb") as w:
                w.setparams((1, 2, 16000, 0, "NONE", "NONE"))
                w.writeframes(bytes([i, 0])*16000*15)
        self.turns = root/"turns.txt"
        self.turns.write_text("0 -- 15 speaker_00")
        self.rec = dict(wav="2.wav", labels=["A"]*3, turns={"default": "turns.txt"})
        self.manifest = dict(settings=["default"], enroll=[dict(wav="1.wav", samples=[[0, "A"]])],
                             evaluate=[self.rec])

    def execute(self):
        self.args.manifest.write_text(json.dumps(self.manifest))
        return run(self.args)

    @patch("compare_windows.extract")
    def test_preflight_happens_before_any_inference(self, extract):
        for change in (dict(wav="1.wav"), dict(labels=["A"]*4), dict(labels=[""]),
                       dict(turns={}), dict(turns={"default": "missing.txt"})):
            with self.subTest(change=change):
                self.manifest["evaluate"] = [{**self.rec, **change}]
                with self.assertRaises((ValueError, FileNotFoundError)):
                    self.execute()
        self.manifest["evaluate"] = [self.rec]
        self.turns.write_text("broken")
        with self.assertRaises(ValueError):
            self.execute()
        extract.assert_not_called()

    @patch("compare_windows.BATCH", 2)
    @patch("compare_windows.extract")
    def test_batch_boundaries_preserve_window_order_and_context(self, extract):
        def fake(args, wav, starts, digest, duration):
            return "model", [[1.] + [0.]*511 for _ in starts]
        extract.side_effect = fake
        result = self.execute()
        self.assertEqual([list(c.args[2]) for c in extract.call_args_list], [[0], [0, 5], [10]])
        self.assertEqual(result["recordings"][1]["windows"], 3)
        self.assertEqual(result["results"]["default"]["recognition"]["centroid_context"]["correct"], 3)
        self.assertNotIn("embedding", json.dumps(result))

    def test_shared_scoring_does_not_repeat_dots(self):
        import voice_windows
        v = [1.] + [0.]*511
        with patch("voice_windows.dot", wraps=voice_windows.dot) as dot:
            compare_all({"A":[v, v], "B":[v]}, [v]*4, Counter())
            self.assertEqual(dot.call_count, 4*(2+3))

    def test_fast_metrics_match_brute_force(self):
        rng = random.Random(37)
        for _ in range(25):
            turns = [(a, a+rng.random()*13, rng.randrange(4)) for a in rng.sample(range(140), 30)]
            labels, clean = align(turns, 24)
            for i, label in enumerate(labels):
                covered = Counter()
                for a, b, name in turns:
                    t = min(b, i*5+5) - max(a, i*5)
                    if t > 0:
                        covered[name] += t
                winner = covered.most_common(1)[0][0] if covered else None
                self.assertEqual(label, winner)
                self.assertEqual(clean[i], winner if len(covered)==1 and covered[winner]>=4 else None)
            truth = [rng.choice([None, 1, 2, 3]) for _ in labels]
            counts = Counter()
            for i, (x, a) in enumerate(zip(labels, truth)):
                if a is None:
                    continue
                if x is None:
                    counts["missing"] += 1
                    continue
                for y, b in zip(labels[:i], truth[:i]):
                    if y is None or b is None:
                        continue
                    counts["same" if a==b else "different"] += 1
                    counts["split"] += a==b and x!=y
                    counts["merged"] += a!=b and x==y
            self.assertEqual(counts, separation(labels, truth))
