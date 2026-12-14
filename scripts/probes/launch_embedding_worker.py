"""Verify the pinned local embedding checkpoint, then replace this process.

No network, model text, vectors, filesystem paths or diagnostics are emitted.
The revision is a digest of local file identities, not a claimed upstream commit.
"""
import hashlib
import json
import os
import pathlib
import sys

MANIFEST = pathlib.Path(__file__).with_name("embedding-checkpoint.json")


def verify(checkpoint, manifest):
    files = manifest["files"]
    identity = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if manifest["revision"] != "sha256:" + identity:
        return False
    for name, expected in files.items():
        relative = pathlib.PurePosixPath(name)
        if relative.is_absolute() or ".." in relative.parts:
            return False
        path = (checkpoint / name).resolve(strict=True)
        if checkpoint not in path.parents or path.stat().st_size != expected["size"]:
            return False
        digest = hashlib.sha256()
        with path.open("rb") as handle:
            for block in iter(lambda: handle.read(1024 * 1024), b""):
                digest.update(block)
        if digest.hexdigest() != expected["sha256"]:
            return False
    # Unknown model/tokenizer files could change native loading behavior.
    actual = {str(p.relative_to(checkpoint)) for p in checkpoint.rglob("*") if p.is_file()}
    return actual == set(files)


def main():
    if len(sys.argv) != 3:
        return 2
    try:
        checkpoint = pathlib.Path(sys.argv[1]).resolve(strict=True)
        binary = pathlib.Path(sys.argv[2]).resolve(strict=True)
        manifest = json.loads(MANIFEST.read_text())
        if not verify(checkpoint, manifest):
            return 2
        os.execv(str(binary), [str(binary), str(checkpoint), manifest["encoder_id"], manifest["revision"]])
    except (OSError, ValueError, KeyError, TypeError):
        return 2


if __name__ == "__main__":
    sys.exit(main())
