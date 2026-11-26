"""Exercise scratch cleanup with synthetic bytes and no speech models."""
import os
import runpy
import sys
import unittest
from pathlib import Path
from unittest.mock import Mock, patch


class ScratchTests(unittest.TestCase):
    def test_comparison_uses_unique_private_scratch_and_cleans_it_on_failure(self):
        with patch.dict(sys.modules, {"numpy": Mock(), "sherpa_onnx": Mock()}), patch.dict(
            os.environ, {"LOCALAPPDATA": "unused", "APPDATA": "unused"}
        ):
            compare = runpy.run_path(str(Path(__file__).with_name("speaker_spike.py")))["diarize_comparison"]
        paths = []

        def write(path, samples):
            self.assertEqual(path.name, "comparison.wav")
            paths.append(path)
            path.write_bytes(samples)

        def read(path):
            return path.read_bytes()

        with patch.dict(compare.__globals__, write_wav=write, run_diarize=read):
            self.assertEqual(compare(b"fixture"), b"fixture")
        with patch.dict(compare.__globals__, write_wav=write, run_diarize=Mock(side_effect=ValueError)):
            with self.assertRaises(ValueError):
                compare(b"fixture")

        self.assertNotEqual(paths[0].parent, paths[1].parent)
        self.assertTrue(all(not path.parent.exists() for path in paths))
