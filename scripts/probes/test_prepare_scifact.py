import hashlib
import io
import json
import pathlib
import tempfile
import unittest
from unittest import mock
import zipfile
import prepare_scifact as fixture


class FixtureTests(unittest.TestCase):
    def test_wrong_archive_is_rejected_before_parsing(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = pathlib.Path(temporary) / "archive"
            path.write_bytes(b"not a zip")
            with self.assertRaisesRegex(ValueError, "identity mismatch"):
                fixture.prepare(path)

    def test_selection_is_deterministic_and_contains_all_positive_documents(self):
        documents = [{"_id": str(i), "title": "Synthetic", "text": "Test source"} for i in range(1005)]
        queries = [{"_id": str(i), "text": "Test query"} for i in range(35)]
        results = []
        with tempfile.TemporaryDirectory() as temporary:
            for reverse in [False, True]:
                data = io.BytesIO()
                with zipfile.ZipFile(data, "w") as archive:
                    archive.writestr("scifact/corpus.jsonl", "\n".join(map(json.dumps, reversed(documents) if reverse else documents)))
                    archive.writestr("scifact/queries.jsonl", "\n".join(map(json.dumps, queries)))
                    archive.writestr("scifact/qrels/test.tsv", "query-id\tcorpus-id\tscore\n" + "\n".join(f"{i}\t{i}\t1" for i in range(35)))
                path = pathlib.Path(temporary) / "archive.zip"
                path.write_bytes(data.getvalue())
                with mock.patch.object(fixture, "ARCHIVE_SHA256", hashlib.sha256(data.getvalue()).hexdigest()):
                    prepared = fixture.prepare(path)
                    prepared.pop("archive_sha256")
                    results.append(prepared)
        self.assertEqual(results[0], results[1])
        self.assertEqual(len(results[0]["documents"]), 1000)
        self.assertEqual(len(results[0]["queries"]), 30)
        present = {d["id"] for d in results[0]["documents"]}
        self.assertTrue(all(set(q["relevant"]).issubset(present) for q in results[0]["queries"]))
