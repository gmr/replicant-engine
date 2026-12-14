"""Verify every pinned checkpoint byte, then exec the private Swift worker.

No downloads, raw prompts, model output or diagnostics are printed here.
The Rust parent supervises the complete verification/load/generation deadline.
"""
import os
import pathlib
import sys
import mlx_probe


def main():
    if len(sys.argv) != 3:
        return 2
    try:
        checkpoint = pathlib.Path(sys.argv[1]).resolve(strict=True)
        binary = pathlib.Path(sys.argv[2]).resolve(strict=True)
        report = mlx_probe.inspect_checkpoint(checkpoint, verify_weights=True)
        if not report["complete"] or not report["weight_bytes_verified"]:
            return 2
        os.execv(str(binary), [str(binary), str(checkpoint),
                              report["model"], report["revision"]])
    except (OSError, ValueError, KeyError):
        return 2


if __name__ == "__main__":
    sys.exit(main())
