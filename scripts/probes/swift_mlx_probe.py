"""Verify pinned weights and supervise the opt-in Swift MLX smoke probe."""

import argparse
import json
import pathlib
import subprocess
import sys

import mlx_probe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model_path", type=pathlib.Path)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    parser.add_argument("--timeout-seconds", type=int, default=300)
    args = parser.parse_args()
    if args.timeout_seconds <= 0:
        parser.error("timeout must be positive")
    report = {"checkpoint": mlx_probe.inspect_checkpoint(
        args.model_path, verify_weights=True)}
    status = 1
    if report["checkpoint"]["complete"]:
        try:
            result = subprocess.run(
                [str(args.binary.resolve()), str(args.model_path.resolve())],
                capture_output=True, timeout=args.timeout_seconds, check=False)
            report["runtime"] = json.loads(result.stdout)
            report["returncode"] = result.returncode
            status = result.returncode
        except subprocess.TimeoutExpired:
            report["runtime"] = {"error": "deadline_exceeded_worker_reaped"}
        except (OSError, ValueError):
            report["runtime"] = {"error": "launch_or_report_failed"}
    print(json.dumps(report, indent=2, sort_keys=True))
    return status


if __name__ == "__main__":
    sys.exit(main())
