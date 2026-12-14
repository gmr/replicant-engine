import contextlib
import hashlib
import io
import json
import pathlib
import tempfile
import unittest
from unittest import mock
import launch_embedding_worker as launcher


class EmbeddingLauncherTests(unittest.TestCase):
    def fixture(self, root):
        (root / "weights").write_bytes(b"synthetic")
        files = {"weights": {"size": 9, "sha256": hashlib.sha256(b"synthetic").hexdigest()}}
        revision = "sha256:" + hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        return {"files": files, "revision": revision}

    def test_complete_identity_and_changed_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary).resolve()
            manifest = self.fixture(root)
            self.assertTrue(launcher.verify(root, manifest))
            (root / "weights").write_bytes(b"different")
            self.assertFalse(launcher.verify(root, manifest))

    def test_extra_files_and_manifest_revision_are_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary).resolve()
            manifest = self.fixture(root)
            (root / "config.json").write_text("{}")
            self.assertFalse(launcher.verify(root, manifest))
            (root / "config.json").unlink()
            manifest["revision"] = "wrong"
            self.assertFalse(launcher.verify(root, manifest))

    def test_symlink_escape_is_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            outer = pathlib.Path(temporary).resolve()
            root = outer / "checkpoint"
            root.mkdir()
            manifest = self.fixture(outer)
            (root / "weights").symlink_to(outer / "weights")
            self.assertFalse(launcher.verify(root, manifest))

    def test_errors_are_redacted_and_never_exec(self):
        output = io.StringIO()
        with mock.patch.object(launcher.sys, "argv", ["launcher", "/not-present", "/not-present"]), mock.patch.object(launcher.os, "execv") as execute, contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            self.assertEqual(launcher.main(), 2)
            execute.assert_not_called()
        self.assertEqual(output.getvalue(), "")

    def test_verified_identity_is_passed_to_exact_binary(self):
        with tempfile.TemporaryDirectory() as temporary:
            outer = pathlib.Path(temporary).resolve()
            root = outer / "checkpoint"
            root.mkdir()
            manifest = self.fixture(root)
            manifest["encoder_id"] = "test-encoder"
            manifest_path = outer / "manifest.json"
            manifest_path.write_text(json.dumps(manifest))
            binary = outer / "worker"
            binary.write_text("synthetic")
            with mock.patch.object(launcher, "MANIFEST", manifest_path), mock.patch.object(launcher.sys, "argv", ["launcher", str(root), str(binary)]), mock.patch.object(launcher.os, "execv") as execute:
                launcher.main()
                execute.assert_called_once_with(str(binary), [str(binary), str(root), "test-encoder", manifest["revision"]])
