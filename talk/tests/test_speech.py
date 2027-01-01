"""Tiny offline fixtures for first-use speech downloads."""

import hashlib
import io
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
import speech


def response(body, content_range=None):
    stream = io.BytesIO(body)
    stream.status = 206 if content_range else 200
    stream.headers = {"Content-Range": content_range}
    return stream


class Downloads(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.target = self.home / "model"
        self.partial = self.home / "model.part"
        self.progress = []
        opener = patch.object(speech.urllib.request, "urlopen")
        self.open = opener.start()
        self.addCleanup(opener.stop)

    def report(self, done, total):
        self.progress.append((done, total))

    def download(self):
        speech._verified_download("https://fixture.invalid/model", self.target, 6,
                                  hashlib.sha256(b"abcdef").hexdigest(), self.report)

    def test_interrupted_archive_survives_cleanup_and_resumes(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:bz2") as bundle:
            bundle.addfile(tarfile.TarInfo(speech.KOKORO + "/model.onnx"))
        body = data.getvalue()
        size = len(body)
        self.open.side_effect = [
            response(body[:15]),
            response(body[15:], f"bytes 15-{size-1}/{size}"),
        ]
        with patch.object(speech, "MODEL_BYTES", size), \
             patch.object(speech, "MODEL_SHA256", hashlib.sha256(body).hexdigest()):
            with self.assertRaisesRegex(RuntimeError, "Incomplete"):
                speech.kokoro_model(self.home, self.report)
            model = speech.kokoro_model(self.home, self.report)
        self.assertEqual(self.open.call_args.args[0].get_header("Range"), "bytes=15-")
        self.assertTrue((model / "model.onnx").exists())
        self.assertIn((15, size), self.progress)
        self.assertEqual(self.progress[-1], (0, 0))
        self.assertFalse(list(self.home.rglob("*.part")))

    def test_range_ignored_restarts_without_appending(self):
        self.partial.write_bytes(b"abc")
        self.open.return_value = response(b"abcdef")
        self.download()
        self.assertEqual(self.target.read_bytes(), b"abcdef")

    def test_wrong_range_preserves_prefix_and_bad_digest_discards_it(self):
        self.partial.write_bytes(b"bad")
        self.open.side_effect = [response(b"ef", "bytes 4-5/6"), response(b"def", "bytes 3-5/6")]
        with self.assertRaisesRegex(ValueError, "range"):
            self.download()
        self.assertEqual(self.partial.read_bytes(), b"bad")
        with self.assertRaisesRegex(ValueError, "verification"):
            self.download()
        self.assertFalse(self.target.exists())
        self.assertFalse(self.partial.exists())

    def test_complete_partial_verified_without_network(self):
        self.partial.write_bytes(b"abcdef")
        self.download()
        self.open.assert_not_called()
        self.assertEqual(self.target.read_bytes(), b"abcdef")

    def test_unpacking_reports_progress_and_reuses_a_finished_archive(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:bz2") as bundle:
            entry = tarfile.TarInfo(speech.KOKORO + "/model.onnx")
            entry.size = 3 * 1024 * 1024
            bundle.addfile(entry, io.BytesIO(bytes(entry.size)))
        body = data.getvalue()
        digest = hashlib.sha256(body).hexdigest()
        # What a worker killed while unpacking leaves behind.
        root = self.home / "talk" / "models"
        root.mkdir(parents=True)
        (root / f".{speech.KOKORO}-{digest[:12]}.tar.bz2").write_bytes(body)
        with patch.object(speech, "MODEL_BYTES", len(body)), \
             patch.object(speech, "MODEL_SHA256", digest):
            model = speech.kokoro_model(self.home, self.report)
        self.open.assert_not_called()
        self.assertEqual((model / "model.onnx").stat().st_size, entry.size)
        self.assertEqual(self.progress, [(0, 0)] * 3)
        self.assertEqual(list(root.glob(".*.tar.bz2*")), [])


if __name__ == "__main__":
    unittest.main()
