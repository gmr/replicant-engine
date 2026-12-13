"""Inspect the pinned checkpoint; run a local MLX smoke probe only with --run.

No downloads, daemon state, private inputs, or generated text in reports.
The optional worker is a compatibility experiment, not an inference adapter.
"""

import argparse
import contextlib
import hashlib
import importlib.metadata
import json
import os
import pathlib
import platform
import subprocess
import sys
import tempfile
import time
import traceback
import types


MANIFEST = pathlib.Path(__file__).with_name("checkpoint.json")


def inspect_checkpoint(root, verify_weights=False):
    """Verify sidecars and optionally every weight byte against the Hub pin."""
    manifest = json.loads(MANIFEST.read_text())
    report = {
        "model": manifest["model"],
        "revision": manifest["revision"],
        "missing_files": [],
        "mismatched_files": [],
        "verified_files": [],
        "weight_bytes_verified": False
    }
    for item in manifest["files"]:
        name = item["path"]
        if pathlib.Path(name).name != name:
            raise ValueError("manifest path must be a basename")
        path = root / name
        if not path.is_file():
            report["missing_files"].append(name)
            continue
        if path.stat().st_size != item["size"]:
            report["mismatched_files"].append(name)
            continue
        if name.endswith(".safetensors") and not verify_weights:
            continue
        digest = hashlib.sha256() if item["sha256"] else hashlib.sha1()
        if not item["sha256"]:
            digest.update(f"blob {item['size']}\0".encode())
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(8 * 1024 * 1024), b""):
                digest.update(block)
        expected = item["sha256"] or item["git_blob_sha1"]
        field = ("verified_files" if digest.hexdigest() == expected
                 else "mismatched_files")
        report[field].append(name)
    if "config.json" in report["verified_files"]:
        config = json.loads((root / "config.json").read_text())
        report["architecture"] = config["model_type"]
        report["quantization_bits"] = config["quantization"]["bits"]
        report["quantization_group_size"] = config["quantization"].get(
            "group_size")
        report["has_vision_config"] = "vision_config" in config
    if "model.safetensors.index.json" in report["verified_files"]:
        index = json.loads(
            (root / "model.safetensors.index.json").read_text())
        report["tensor_count"] = len(index["weight_map"])
        report["shard_count"] = len(set(index["weight_map"].values()))
        report["tensor_bytes"] = index["metadata"]["total_size"]
    report["complete"] = not (report["missing_files"]
                              or report["mismatched_files"])
    report["weight_bytes_verified"] = verify_weights and report["complete"]
    # The pinned custom tokenizer declares this dependency, but the Hub
    # revision omits it. A complete manifest is not a runnable model contract.
    report["bundled_tokenizer_vocab_present"] = (
        root / "tiktoken.model").is_file()
    return report


def parse_wait_decision(text):
    """Accept only a complete, plain JSON M0 wait decision; no tag guessing."""
    value = json.loads(text)
    if not isinstance(value, dict) or set(value) != {
            "action", "note", "next_wake_seconds"}:
        return False
    wake = value["next_wake_seconds"]
    return (value["action"] == {"kind": "wait"}
            and isinstance(value["note"], str)
            and (wake is None or (type(wake) is int and 0 <= wake < 2**64)))


def worker(args):
    """Measure the local fallback with synthetic inputs and a fresh cache."""
    # MLX is deliberately imported only inside an explicitly opted-in worker.
    import mlx.core
    import mlx_vlm
    import mlx_vlm.utils
    import mlx_vlm.tokenizer_utils
    import transformers.dynamic_module_utils

    versions = {}
    for package in ("mlx", "mlx-vlm", "mlx-lm", "transformers"):
        try:
            versions[package] = importlib.metadata.version(package)
        except importlib.metadata.PackageNotFoundError:
            versions[package] = "not installed"
    started = time.monotonic()
    if args.text_only:
        if not args.trust_remote_code:
            raise ValueError(
                "text-only probe requires reviewed tokenizer code")
        tokenizer_class = (
            transformers.dynamic_module_utils.get_class_from_dynamic_module(
                "tokenization_qwen4.Qwen4Tokenizer", str(args.model_path),
                local_files_only=True))
        tokenizer = tokenizer_class.from_pretrained(
            str(args.model_path), local_files_only=True)
        model = mlx_vlm.utils.load_model(
            args.model_path, trust_remote_code=True)
        tokenizer.stopping_criteria = mlx_vlm.utils.StoppingCriteria(
            model.config.eos_token_id, tokenizer)
        processor = types.SimpleNamespace(
            tokenizer=tokenizer,
            detokenizer=mlx_vlm.tokenizer_utils.NaiveStreamingDetokenizer(
                tokenizer))
    else:
        model, processor = mlx_vlm.utils.load(
            str(args.model_path), trust_remote_code=args.trust_remote_code)
    report = {
        "versions": versions,
        "loader": "text-only explicit tokenizer" if args.text_only
                  else "MLX-VLM automatic processor",
        "load_seconds": time.monotonic() - started,
        "memory_after_load_bytes": mlx.core.get_active_memory(),
        "peak_memory_bytes": None,
        "trials": [],
        "reasoning_separation": "not tested; reasoning disabled",
        "cancellation": "not tested; supervisor deadline only",
        "memory_pressure": "not measured",
        "image_input": "not tested",
        "long_context": "not tested"
    }
    instruction = (
        'Return only a JSON object with action {"kind":"wait"}, '
        'a short string note, and next_wake_seconds null. '
        'Do not include markdown or any other text.')
    for life in ("a", "b", "a"):
        token_ids = processor.tokenizer.apply_chat_template(
            [{"role": "user", "content": instruction}], tokenize=True,
            add_generation_prompt=True, reasoning_effort="off")
        started = time.monotonic()
        first_token = None
        chunks = []
        last = None
        for chunk in mlx_vlm.stream_generate(
                model, processor, "", max_tokens=128,
                input_ids=mlx.core.array([token_ids]),
                temperature=0.0, seed=0):
            if first_token is None:
                first_token = time.monotonic() - started
            chunks.append(chunk.text)
            last = chunk
        try:
            valid = parse_wait_decision("".join(chunks))
        except (ValueError, TypeError):
            valid = False
        report["trials"].append({
            "life": life,
            "seconds": time.monotonic() - started,
            "time_to_first_chunk_seconds": first_token,
            "valid_wait_decision": valid,
            "prompt_tokens": getattr(last, "prompt_tokens", None),
            "generation_tokens": getattr(last, "generation_tokens", None),
            "generation_tokens_per_second": getattr(
                last, "generation_tps", None)
        })
        # Never persist or print model text, including ambiguous output.
        del chunks
    report["peak_memory_bytes"] = mlx.core.get_peak_memory()
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model_path", type=pathlib.Path)
    parser.add_argument("--run", action="store_true")
    parser.add_argument("--trust-remote-code", action="store_true")
    parser.add_argument("--text-only", action="store_true",
                        help="Use bundled tokenizer without image processors")
    parser.add_argument("--timeout-seconds", type=int, default=300)
    parser.add_argument("--worker", action="store_true",
                        help=argparse.SUPPRESS)
    args = parser.parse_args()
    args.model_path = args.model_path.resolve(strict=True)
    if args.timeout_seconds <= 0:
        parser.error("timeout must be positive")
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    os.environ["TOKENIZERS_PARALLELISM"] = "false"
    if args.worker:
        # Quarantine library diagnostics as well as generated content. This
        # worker has only synthetic inputs; production logging belongs to M1.
        try:
            with open(os.devnull, "w") as sink:
                with contextlib.redirect_stdout(sink):
                    with contextlib.redirect_stderr(sink):
                        result = worker(args)
            sys.stdout.write(json.dumps(result) + "\n")
            return int(not all(trial["valid_wait_decision"]
                               for trial in result["trials"]))
        except Exception as error:
            frames = traceback.extract_tb(error.__traceback__)
            sys.stdout.write(json.dumps({
                "error_type": type(error).__name__,
                "frames": [{"file": pathlib.Path(frame.filename).name,
                            "line": frame.lineno, "function": frame.name}
                           for frame in frames]
            }) + "\n")
            return 1
    report = inspect_checkpoint(args.model_path, verify_weights=args.run)
    report["hardware"] = platform.machine()
    report["os"] = platform.platform()
    report["python"] = platform.python_version()
    report["runtime_probe"] = "not run"
    status = 0
    if args.run:
        if not report["complete"]:
            report["runtime_probe"] = "blocked: incomplete or mismatched pin"
            status = 1
        elif args.text_only and not report["bundled_tokenizer_vocab_present"]:
            report["runtime_probe"] = (
                "blocked: bundled Qwen4Tokenizer requires missing "
                "tiktoken.model")
            status = 1
        else:
            command = [sys.executable, str(pathlib.Path(__file__).resolve()),
                       str(args.model_path), "--worker"]
            if args.trust_remote_code:
                command.append("--trust-remote-code")
            if args.text_only:
                command.append("--text-only")
            # Temporary output prevents unbounded RAM capture and is deleted.
            with tempfile.TemporaryFile() as output:
                try:
                    result = subprocess.run(
                        command, stdout=output, stderr=subprocess.DEVNULL,
                        timeout=args.timeout_seconds, check=False)
                    output.seek(0)
                    report["runtime_probe"] = json.loads(output.read(65536))
                    status = int(result.returncode != 0)
                except subprocess.TimeoutExpired:
                    report["runtime_probe"] = (
                        "deadline exceeded; worker killed")
                    status = 1
                except (ValueError, UnicodeError):
                    report["runtime_probe"] = "invalid worker report; withheld"
                    status = 1
    sys.stdout.write(json.dumps(report, indent=2) + "\n")
    return status


if __name__ == "__main__":
    sys.exit(main())
