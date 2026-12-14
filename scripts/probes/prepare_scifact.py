"""Prepare a deterministic public retrieval fixture; never extracts archive paths.

Sources: https://github.com/allenai/scifact and
https://github.com/beir-cellar/beir/wiki/Datasets-available
Claims/annotations: CC BY 4.0; corpus database: ODC-By 1.0.
The archive and derived corpus remain local, outside version control.
"""
import csv
import hashlib
import io
import json
import pathlib
import sys
import zipfile

ARCHIVE_SHA256 = "536e14446a0ba56ed1398ab1055f39fe852686ecad24a6306c80c490fa8e0165"
SEED = "replicant-retrieval-scifact-v1"


def rank(identifier):
    return hashlib.sha256((SEED + ":" + identifier).encode()).hexdigest()


def prepare(archive):
    if archive.stat().st_size > 16 * 1024 * 1024:
        raise ValueError("archive exceeds fixture size bound")
    data = archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != ARCHIVE_SHA256:
        raise ValueError("archive identity mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as bundle:
        corpus = {r["_id"]: r for r in map(json.loads, bundle.read("scifact/corpus.jsonl").decode().splitlines())}
        queries = {r["_id"]: r for r in map(json.loads, bundle.read("scifact/queries.jsonl").decode().splitlines())}
        qrels = {}
        for row in csv.DictReader(io.StringIO(bundle.read("scifact/qrels/test.tsv").decode()), delimiter="\t"):
            if int(row["score"]) > 0:
                qrels.setdefault(row["query-id"], []).append(row["corpus-id"])
    query_ids = sorted(qrels, key=rank)[:30]
    document_ids = set(d for q in query_ids for d in qrels[q])
    for identifier in sorted(corpus, key=rank):
        if len(document_ids) >= 1000:
            break
        document_ids.add(identifier)
    return {
        "selection": SEED,
        "archive_sha256": ARCHIVE_SHA256,
        "documents": [{"id": d, "text": corpus[d]["title"] + "\n\n" + corpus[d]["text"]} for d in sorted(document_ids)],
        "queries": [{"id": q, "text": queries[q]["text"], "relevant": sorted(qrels[q])} for q in query_ids],
    }


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: prepare_scifact.py downloaded-scifact.zip output.json")
    fixture = prepare(pathlib.Path(sys.argv[1]))
    data = (json.dumps(fixture, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode()
    manifest = json.loads(pathlib.Path(__file__).with_name("scifact-fixture.json").read_text())
    if hashlib.sha256(data).hexdigest() != manifest["fixture_sha256"]:
        raise SystemExit("prepared fixture identity mismatch")
    with pathlib.Path(sys.argv[2]).open("xb") as output:
        output.write(data)
    print("Prepared 1000 documents and 30 labeled queries; fixture identity verified.")


if __name__ == "__main__":
    main()
