"""Offline tests: no MLX, network, Metal, or model weights required."""

import hashlib
import json
import pathlib
import tempfile
import unittest
import unittest.mock

import mlx_probe


class ProbeTest(unittest.TestCase):

    def test_strict_wait_schema_and_ambiguous_output(self):
        valid = '{"action":{"kind":"wait"},"note":"ok",' \
                '"next_wake_seconds":null}'
        self.assertTrue(mlx_probe.parse_wait_decision(valid))
        for value in (
                valid.replace('"kind":"wait"', '"kind":"shell"'),
                valid.replace('"kind":"wait"',
                              '"kind":"wait","laws":[2,1,0]'),
                valid.replace('null', 'true'),
                valid.replace('null', '-1'),
                valid.replace('null', str(2**64))):
            self.assertFalse(mlx_probe.parse_wait_decision(value))
        for value in ("<think>private</think>" + valid, valid + "trailing"):
            with self.assertRaises(ValueError):
                mlx_probe.parse_wait_decision(value)

    def test_missing_mismatched_and_verified_checkpoint_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            content = b"fixture"
            expected = hashlib.sha1(b"blob 7\0" + content).hexdigest()
            manifest = {"model": "test", "revision": "pin", "files": [{
                "path": "fixture.txt", "size": 7,
                "git_blob_sha1": expected, "sha256": None
            }]}
            pin = root / "pin.json"
            pin.write_text(json.dumps(manifest))
            with unittest.mock.patch.object(mlx_probe, "MANIFEST", pin):
                report = mlx_probe.inspect_checkpoint(root)
                self.assertFalse(report["complete"])
                (root / "fixture.txt").write_bytes(content)
                report = mlx_probe.inspect_checkpoint(root)
                self.assertTrue(report["complete"])
                self.assertEqual(report["verified_files"], ["fixture.txt"])
                (root / "fixture.txt").write_bytes(b"changed")
                report = mlx_probe.inspect_checkpoint(root)
                self.assertFalse(report["complete"])
                self.assertEqual(report["mismatched_files"], ["fixture.txt"])

    def test_weight_hash_verification_is_explicit(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            data = b"fake weights"
            pin = root / "pin.json"
            pin.write_text(json.dumps({"model": "test", "revision": "pin",
                                       "files": [{
                                           "path": "test.safetensors",
                                           "size": len(data),
                                           "git_blob_sha1": None,
                                           "sha256": hashlib.sha256(
                                               data).hexdigest()
                                       }]}))
            (root / "test.safetensors").write_bytes(b"bad! weights")
            with unittest.mock.patch.object(mlx_probe, "MANIFEST", pin):
                self.assertTrue(mlx_probe.inspect_checkpoint(root)["complete"])
                verified = mlx_probe.inspect_checkpoint(root, True)
                self.assertFalse(verified["complete"])


if __name__ == "__main__":
    unittest.main()
