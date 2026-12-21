import json
import tempfile
import unittest
from pathlib import Path
from evaluate import load, score, digest, consistent_match


class EvaluationTests(unittest.TestCase):
    def test_agreement_rejects_mixed_groups_and_unsupported_centroids(self):
        a, b, other = [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]
        profiles = {"a": a, "b": b}
        policy = dict(threshold=.9, margin=.1)
        self.assertIsNone(consistent_match(a, [a, b, a], profiles, policy))
        self.assertIsNone(consistent_match(a, [other], profiles, policy))
        self.assertEqual(consistent_match(a, [a, other], profiles, policy), "a")

    def test_unknown_and_ambiguous_speakers_are_rejected(self):
        a=[1.,0.]+[0.]*510
        b=[0.,1.]+[0.]*510
        rows=[dict(split="enroll",person="a",vector=a,seconds=10),
              dict(split="test",person="a",vector=a,seconds=10,session="test",speaker_id="s0"),
              dict(split="test",person="b",vector=b,seconds=10,session="test",speaker_id="s1")]
        policy=dict(threshold=.9,margin=.1,min_seconds=3)
        result=score(rows,policy,"test")
        self.assertEqual(result["correct"],1)
        self.assertEqual(result["unknown_accepted"],0)
        self.assertFalse(result["passed"])
        rows.append(dict(split="enroll",person="c",vector=a,seconds=10))
        self.assertEqual(score(rows,policy,"test")["correct"],0)

    def test_resnet_width_is_checked_against_the_declared_format(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root/"manifest.json"
            samples = root/"voice.json"
            for width in (256, 512):
                samples.write_text(json.dumps(dict(model_id="resnet", format="f32-le-normalized-256-v1",
                    samples=[dict(speaker_id="s", seconds=5, embedding=[1.] * width)])))
                manifest.write_text(json.dumps([dict(samples_file=samples.name, speaker_id="s",
                    person="a", session="one", day="one", split="enroll", samples_sha256=digest(samples))]))
                if width == 256:
                    self.assertEqual(len(load(manifest, {"enroll"})[0][0]["vector"]), 256)
                else:
                    with self.assertRaisesRegex(ValueError, "format and width"):
                        load(manifest, {"enroll"})

    def test_calibration_never_reads_test_samples(self):
        with tempfile.TemporaryDirectory() as temp:
            root=Path(temp)
            (root/"a.json").write_text(json.dumps(dict(model_id="test",format="test",samples=[dict(speaker_id="s",seconds=5,embedding=[1.]+[0.]*511)])))
            rows=[dict(samples_file="a.json",speaker_id="s",person="a",session="one",day="one",split="enroll"),
                  dict(samples_file="does-not-exist.json",speaker_id="s",person="a",session="two",day="two",split="test")]
            rows[0]["samples_sha256"]=digest(root/"a.json")
            rows[1]["samples_sha256"]="0"*64
            manifest=root/"manifest.json";manifest.write_text(json.dumps(rows))
            self.assertEqual(len(load(manifest,{"enroll","calibrate"})[0]),1)
            rows[1]["session"]="one";manifest.write_text(json.dumps(rows))
            with self.assertRaises(ValueError): load(manifest,{"enroll"})


if __name__ == "__main__": unittest.main()
