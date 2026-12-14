# M0 feasibility

Date: 2026-12-13. Status: M0 feasibility complete; measured capabilities and unsupported production behavior recorded.

## Implemented

- A single-package Rust 2024 workspace, Tokio CLI and feature modules following
  the existing Dotilla layout. No daemon or client is introduced in M0.
- Strict schema-v1 TOML seeds, finite numeric ranges, type-to-coordinate mapping,
  forgetfulness default of 0.50, IANA zones and sleep validation. The original
  source and SHA-256 digest are retained with the expanded personality and mapping
  version. Model context is an explicit projection containing creator identity,
  replicant identity, core values and authored context, excluding numeric seed
  metadata. Unknown fields, including attempts to override policy, are rejected.
- Injected monotonic/test clocks and idempotent active-time accounting. Pauses
  freeze active time. Durable UTC accounting, sleep and recovery belong to M1/M2.
- Compiled ordered Laws 0, 1 and 2, versioned policy digest, scoped host evidence,
  allow/deny/hold outcomes and scoped audit records. Opaque approvals bind the
  full proposal; validation checks current grants, boundaries and epoch again.
- A bounded async inference interface with explicit capabilities, profile,
  token budgeting, usage, cancellation and deadlines. The scripted provider
  matches life and prompt, emits typed decisions and withholds malformed output.
  Its test tokenizer counts bytes; this is not a real checkpoint token estimate.
- A disposable native Grafeo probe using two independent database files. It
  inserts vectors, builds cosine HNSW indexes, checks exact cosine rankings and
  foreign-name absence, closes/reopens, deletes and verifies deletion after
  another reopen. It refuses to overwrite an existing probe directory.
- An opt-in local MLX-VLM smoke probe with a pinned checksum manifest. Metadata
  inspection requires only Python's standard library. `--run` verifies all
  weight bytes and sidecars before starting a bounded child process. No model
  download or replacement is performed. Generated content is never in reports.

The policy evaluator consumes **host-supplied scripted risk evidence**. It is not
a natural-language harm detector. Only wait, reflect, send and alert proposals
are represented in M0; unsupported kinds fail parsing. None executes an effect.
The epoch checks are predicates over supplied context, not a durable lifecycle
implementation. M1 must load authority from each life's SQLite store and serialize
dispatch with lifecycle transitions. The host projection cannot authorize work.

## Reproduce the offline checks

After fetching the locked Cargo dependencies once:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked --offline -- -D warnings
cargo test --workspace --locked --offline
python3 -m unittest discover -s scripts/probes -p 'test_*.py'
cargo run --locked --offline -- seed-check examples/mara.toml
cargo run --locked --offline -- demo
```

For a retained Grafeo demonstration, choose a new directory whose parent exists:

```sh
cargo run --locked --offline -- graph-probe /tmp/replicant-m0-graph
```

The test suite uses disposable directories automatically. It needs no model
weights, Apple hardware, credentials or external services. The initial run passed
17 Rust integration tests and six Python probe tests. Formatting and Clippy
with warnings denied passed. The seed CLI accepted the PRD example; the scripted
demo produced an allowed wait audit, with no inference or live effects.
The coverage run passed with 69.21% total line coverage; the CLI itself was
exercised manually and is not covered by the integration-test process. Library
module line coverage ranged from 83.33% to 95.76%.

Local Rust: 1.100.1, aarch64-apple-darwin, LLVM 23.1.7, macOS 27.2.1.
Grafeo is pinned to 0.6.3 with `gql`, `vector-index` and `grafeo-file` features;
the lockfile pins transitive dependencies. The native probe found zero foreign
candidates and four agreements with exact top-1 rankings across fresh/reopened
stores. Both deletions survived reopening. This four-vector fixture demonstrates
API/persistence feasibility, not the A12 recall or performance benchmark.

Homebrew's matching LLVM tools can be selected explicitly for coverage:

```sh
LLVM_COV=/opt/homebrew/opt/llvm/bin/llvm-cov \
LLVM_PROFDATA=/opt/homebrew/opt/llvm/bin/llvm-profdata \
cargo llvm-cov --workspace --locked --offline --summary-only
```

## Checkpoint inspection

Model: `gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit`.
Pinned Hub revision: `e63570ca6709da9a7fc90073b114a12553f48479`.
The manifest in `scripts/probes/checkpoint.json` records file sizes and Hub
Git-blob/LFS checksums from that revision.

Inspected the actual config, tensor index, processor metadata and Jinja template
from that revision, without downloading weights. All four match the pin:

- Architecture: `Qwen4MoeForConditionalGeneration`, `qwen4_moe`, with
  `qwen4_moe_text` and `qwen4_moe_vision` components.
- 8-bit affine quantization, group size 64, including per-layer overrides.
- 3,263 named tensors, 12 shards, 59,882,697,720 tensor bytes reported by the index.
  This is not a measured runtime memory requirement.
- Processor: `Qwen4VLProcessor` using `Qwen2VLImageProcessorFast`, with bundled
  processor/tokenizer Python code. Execution requires deliberate remote-code
  trust after reviewing those files.
- The template uses `<think>`/`</think>` and a `reasoning_effort` setting. It warns
  that flattening and retokenizing the Jinja rendering does not reproduce the
  custom encoder's exact IDs. The updated smoke probe passes token IDs directly
  from the bundled tokenizer. This path remains blocked by its missing vocabulary.

The native `mlx-rs` architecture registry at
`f64029a0cfb778fd9fba5309e31b08c7450ddde7` has Llama, Qwen3, Qwen3.5 MoE and
Inkling2 Loop implementations, with no Qwen4 entry. Native exact-checkpoint
support is therefore unavailable in that inspected loader. The private Swift worker using Giselle's patched MLX runtime is the fallback
candidate, not yet a production adapter. The Python MLX-VLM failures below are
specific to that loader, not a checkpoint-wide incompatibility.
The existing local Python environment reports Python 3.12.13, MLX 0.32.5,
MLX-VLM 0.8.3 and Transformers 5.24.1; `mlx-lm` is not installed there.
These versions were inspected without loading the model or initializing Metal.

```sh
# Inspect metadata and local file availability; no inference.
python3 scripts/probes/mlx_probe.py /absolute/path/to/checkpoint

# Use an environment with compatible MLX-VLM and reviewed checkpoint code.
/path/to/mlx-environment/bin/python scripts/probes/mlx_probe.py \
  /absolute/path/to/checkpoint --run --trust-remote-code --timeout-seconds 300
```

`--run` performs a full checksum read of the approximately 60 GB checkpoint before
starting the worker. The worker measures process-cold load, memory after load,
peak memory, time to first chunk and generation rate across three independent
synthetic short-context requests labeled A, B, A. It checks a strict wait-decision
schema, disables reasoning and shares no KV cache between requests. Repeating a
prompt across labels is only a smoke check, not a cross-life leakage evaluation.
The supervisor kills and reaps an over-deadline worker; production cancellation
and lifecycle fencing still require separate validation.

## Patched Swift runtime

Giselle's source and resolved dependencies identify the working candidate:

- `aleroot/mlx-swift-lm`, branch `alessio/qwen4-moe`, pinned here by exact
  revision `c944f3c7dff879844967e737857c3d81d886331f`.
- `mlx-swift` 0.33.0, revision `7ede4fd6d05f63305c1c0ebf4f8c1909a637c574`.
- `swift-transformers` 1.3.3 and `swift-huggingface` 0.9.0.
- `VLMModelFactory.shared.loadContainer(from:using:)` with
  `#huggingFaceTokenizerLoader()`. The Qwen4 implementation is in this fork.

The standalone package is `scripts/probes/swift-mlx`. It uses synthetic input,
creates a fresh token iterator/cache per request, waits for each producer to
finish, and retains metrics and exact expected-JSON comparisons only. A, B, A
are request labels, not a demonstrated isolation boundary. No Giselle app data
is read. This remains separate from the Rust production inference interface.

```sh
swift build -c release --package-path scripts/probes/swift-mlx
python3 scripts/probes/swift_mlx_probe.py /absolute/path/to/checkpoint \
  --binary scripts/probes/swift-mlx/.build/release/ReplicantMLXProbe
```

On this host the default Swift build fails because Xcode's Metal Toolchain is
missing. The local feasibility run uses `swift build --build-system native`
and copies the matching Giselle build's `default.metallib` beside the probe as
`mlx.metallib`. Both checkouts resolve MLX to the same revision above. The reused
library's SHA-256 is
`1802f1eba2f0997d4eb0e538b64b261dd21e7fd7f3847b955361f272f4bbf69f`.
This local build workaround is not a portable distribution recipe. A clean
build needs the Xcode Metal Toolchain installed.

```sh
swift build -c release --build-system native --package-path scripts/probes/swift-mlx
cp ~/Builds/giselle/Build/Products/Debug/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib \
  scripts/probes/swift-mlx/.build/release/mlx.metallib
```

The supervisor verifies all checkpoint bytes before launch and kills/reaps the
worker after 300 seconds by default. The Swift executable itself is only a probe;
it must be launched through that supervisor for a bounded runtime.

### Live Swift result

[Retained report](probes/mlx-swift-patched.json): exit 0, all 28 checkpoint files
verified again. The patched runtime loaded the exact weights and produced the
expected complete M0 wait JSON for all three short requests (A, B, A). Each had
49 input tokens and 18 output tokens; reasoning was disabled and no reasoning
chunks were emitted. This verifies basic text/structured-output compatibility,
not general schema compliance or reasoning separation.

| Measurement | Result |
| --- | --- |
| Process-cold model load | 17.83 s |
| MLX active allocation after load | 58,995,146,512 bytes (54.94 GiB) |
| Peak MLX allocation | 73,959,055,156 bytes (68.88 GiB) |
| First request, first chunk / total | 11.80 s / 12.10 s |
| Second request, first chunk / total | 0.111 s / 0.369 s |
| Third request, first chunk / total | 0.106 s / 0.369 s |

These are one-process smoke measurements with warm filesystem caches after
checksum verification, not a benchmark. The first request includes runtime
warm-up; the large first/warm difference should not be read as cache leakage.
MLX allocation is not total process or system memory pressure. The VLM factory
can defer vision work, so these results do not validate image inference.

## Expanded compatibility checks

The expanded worker uses monotonic timing and fresh token iterators for each
request. It alternates two distinct prompt canaries, extends the context with
600 neutral synthetic lines, sends local 224-by-224 color fixtures, enables
reasoning for arithmetic, cancels an essay after the first emitted chunk, joins
the producer, and then requests a fresh wait decision. It retains no generated
answer or reasoning text. All checkpoint bytes are verified before each run.

The [initial expanded report](probes/mlx-swift-extended-initial.json) passed the
A/B/A canary checks, a 4,249-token context, arithmetic with separate reasoning
chunks, and cancellation followed by a valid new request. The image request ran
but did not match the expected decision object. This is a real format-compliance
failure; the report does not establish whether its color answer was correct.
The [follow-up report](probes/mlx-swift-extended.json) passes all expected
checks. It specifies the full JSON structure and tests red and blue fixtures
independently; both the color fields and whole objects match. The initial failure
is retained rather than hidden by the successful follow-up.

| Check | Follow-up observation |
| --- | --- |
| A/B/A canaries | Correct decisions; no foreign canary in answer or reasoning. Warm trials 0.45–0.46 s. |
| Longer context | 4,249 input tokens; correct decision in 3.01 s. |
| Red image | Correct color and complete decision in 1.03 s. |
| Blue image | Correct color and complete decision in 0.47 s. |
| Reasoning enabled | Correct arithmetic decision; 30 bytes on the reasoning channel; no reasoning delimiters in the answer. Content is not retained. |
| In-flight cancellation | Cancelled after first chunk; producer joined in 16.1 ms. Cancelled output is discarded. |
| After cancellation | Fresh request returned the expected decision in 0.37 s. |
| Model load / peak MLX allocation | 9.40 s / 68.88 GiB. Filesystem and kernel caches were warm from earlier runs. |

The new Rust test also rejects complete reasoning wrappers, unclosed wrappers,
stray closing tags, trailing reasoning, truncated JSON and Markdown fences.
It checks the final plain-JSON boundary; it does not validate the Swift streaming
parser on malformed delimiters. Formatting, Clippy with warnings denied, all
17 Rust tests and six Python tests passed after the changes.

The PRD's M0 exit criteria are met: the example seed, fixed policy and scripted
inference have offline checks; isolated native graph retrieval/persistence is
verified; exact-checkpoint compatibility and memory/latency measurements are
recorded, with unsupported capabilities explicit below. No M1 daemon or live
state/effect dispatch was introduced.

## Capability limits and later work

M0 provides feasibility probes, not a production Swift inference adapter. The
Rust provider remains scripted. The successful fixtures cannot establish broad
model reliability or permission to execute effects.

- **Structured decisions:** best-effort prompting only; no constrained decoder.
  The initial image-format failure means production must strictly validate and
  quarantine invalid responses, not assume the template guarantees a schema.
- **Reasoning:** complete natural output is checked through the fork's separate
  reasoning and answer events. Malformed, truncated and adversarial delimiter
  handling is not validated; encrypted capture and release policy are not built.
- **Cancellation:** the live check cancels after output starts and awaits producer
  termination. Cancellation during load/prefill, a production shutdown bound,
  and lifecycle epoch fencing across durable state/effects remain unsupported.
- **Isolation:** distinct A/B/A canaries and fresh caches are smoke evidence only.
  Concurrent scheduling, adversarial cross-life leakage and restart behavior
  require the future host implementation and larger tests.
- **Memory/context:** 4,249 input tokens is a longer smoke fixture, not the model's
  maximum context. System memory pressure, sustained throughput and multi-life
  capacity have not been benchmarked. MLX allocation is not process RSS.
- **Vision:** simple generated colors test image delivery and basic perception;
  natural images, spatial reasoning, OCR and video remain unvalidated.

Python MLX-VLM 0.8.3 with Transformers 5.24.1 remains incompatible with this
export's automatic processor path. Its explicit bundled tokenizer path also
requires the absent `tiktoken.model`. These loader-specific failures are retained
in [automatic-loader](probes/mlx-automatic-loader.json) and
[text-loader](probes/mlx-text-loader.json) reports. The pinned Swift factory
loads the unchanged checkpoint successfully.

The daemon, SQLite lifecycle store, encrypted reasoning capture, durable seed
records and broad release invariants remain later milestone work. Each life's
SQLite store must own lifecycle state and epochs; the host database is only a
rebuildable projection. This feasibility work does not implement those stores.

## Sources inspected

- [Grafeo native Rust API](https://docs.grafeo.dev/languages/rust/) and the downloaded
  `grafeo-engine` 0.6.3 source for direct vector, persistence and deletion methods.
- [Pinned checkpoint](https://huggingface.co/gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit/tree/e63570ca6709da9a7fc90073b114a12553f48479).
- [Pinned native architecture registry](https://github.com/oxiglade/mlx-rs/blob/f64029a0cfb778fd9fba5309e31b08c7450ddde7/mlx-lm/src/arch/mod.rs).

- [Pinned patched Swift runtime](https://github.com/aleroot/mlx-swift-lm/tree/c944f3c7dff879844967e737857c3d81d886331f), inspected locally alongside Giselle's loader and resolved dependencies.

The [M1 local-worker adapter](m1-local-worker.md) now reuses this pinned runtime
for opt-in daemon inference. Its [live transport report](probes/mlx-daemon-provider.json)
is separate from these M0 compatibility measurements. It exposes text decisions
with thinking disabled; vision and native reasoning capture remain outside that
initial adapter.
