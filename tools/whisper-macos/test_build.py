"""Offline size and integrity checks for the macOS build's model fetch."""
import hashlib
import io
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from build import download_pinned_model


class ModelDownloadTests(unittest.TestCase):
    def test_replacement_of_a_live_scratch_parent_is_prevented(self):
        import os
        from private_staging import private_directory
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp) / "destination"
            root.mkdir()
            if os.name == "nt":
                with private_directory("fixture-", root) as staged:
                    with self.assertRaises(OSError):
                        root.rename(Path(temp) / "moved")
                    with self.assertRaises(OSError):
                        staged.rename(root / "moved")
                    (staged / "fixture").write_bytes(b"temporary")
                self.assertFalse(staged.exists())
                root.rename(Path(temp) / "released")
            else:
                root.chmod(0o777)
                with self.assertRaisesRegex(ValueError, "another account"):
                    with private_directory("fixture-", root):
                        self.fail("scratch directory was created in a replaceable parent")
                self.assertEqual(list(root.iterdir()), [])
                root.chmod(0o1777)
                with private_directory("fixture-", root) as staged:
                    self.assertTrue(staged.is_dir())

    def test_only_a_complete_pinned_response_replaces_the_model(self):
        with tempfile.TemporaryDirectory() as root:
            model = Path(root) / "model.bin"
            model.write_bytes(b"prior")
            digest = hashlib.sha256(b"abc").hexdigest()
            for body, declared, expected in [
                (b"abcd", "4", digest), (b"abcd", None, digest),
                (b"ab", None, digest), (b"abc", "3", "0" * 64),
            ]:
                response = io.BytesIO(body)
                response.headers = {} if declared is None else {"Content-Length": declared}
                with self.subTest(body=body, declared=declared, expected=expected):
                    with patch("urllib.request.urlopen", return_value=response):
                        with self.assertRaises(ValueError):
                            download_pinned_model("unused", model, 3, expected)
                    self.assertEqual(model.read_bytes(), b"prior")
                    self.assertEqual(list(Path(root).iterdir()), [model])

            response = io.BytesIO(b"abc")
            response.headers = {"Content-Length": "3"}
            with patch("urllib.request.urlopen", return_value=response):
                download_pinned_model("unused", model, 3, digest)
            self.assertEqual(model.read_bytes(), b"abc")
