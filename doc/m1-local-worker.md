# Local MLX provider

The daemon can use a private local worker instead of the default fixture provider.
The bundled worker uses the exact Qwen4 checkpoint and patched Swift runtime from
M0. It loads verified weights once, creates a fresh token iterator/cache per
request, and processes requests serially. No chat session or private cache is
shared between lives.

At daemon startup, the verification launcher and native worker run a synthetic
prompt before the daemon claims any life work. The native worker computes the
prefill and one token, then discards the token and prompt cache. The same loaded
worker handles subsequent requests. This moves verification, model loading and
the first forward pass ahead of the first chat turn. The daemon prints
`local model ready` on stdout when the warmup completes. The HTTP listener can accept and
queue input during startup. Warmup uses no life data, does not consume a life
reservation, and can be cancelled by stopping the daemon. If warmup fails, normal
inference may retry the local worker on demand.


The [live transport report](probes/mlx-daemon-provider.json) records a synthetic
A/B/A check through the Rust provider. All three structured actions matched and
no foreign canary appeared. The first call took 38.1 seconds including checkpoint
verification and loading; warm calls took about 1.3 seconds. Each used 1,084 input
tokens, including the system template, and 36 output tokens. These are single-run
smoke measurements, not a sustained performance or behavioral evaluation.

The [live continuity report](probes/mlx-live-continuity.json) exercises two
disposable authoritative stores. Both first-wake private drafts were allowed;
pausing took 0.78 ms and the native response completed afterward was rejected by
the epoch fence. The cold decision took 46.3 seconds and the warm decision 3.0
seconds. This used an injected clock, not an unattended wall-clock run.

The [initial report](probes/mlx-live-continuity-initial.json) retains a failed
proposal case: both drafts were held because their inspiration references did
not identify eligible encounters. Template v2 changed the creation example to an
empty inspiration list and explicitly forbids inventing source IDs. Policy
validation was unchanged. Reports retain action shapes and counts, not private
writing or raw rejected output.

Template v3 adds bounded relationship appraisal instructions and context. The
[updated continuity check](probes/mlx-relationships-continuity.json) tests that
transport and lifecycle path again; it does not evaluate attachment behavior.
The original A/B/A and first-draft reports above retain their v2 provenance.

## Build and configure

```sh
just mlx-worker
```

This needs Xcode's Metal Toolchain. On this host, the tested M0 workaround remains
necessary: build with Swift's native build system and put the matching, previously
verified `mlx.metallib` beside the executable. See the
[exact runtime and library pin](m0-feasibility.md#patched-swift-runtime). The worker
product is `ReplicantMLXWorker`, alongside the existing `ReplicantMLXProbe`:

```sh
swift build -c release --build-system native \
  --package-path scripts/probes/swift-mlx --product ReplicantMLXWorker
```

The reused library's SHA-256 must be
`1802f1eba2f0997d4eb0e538b64b261dd21e7fd7f3847b955361f272f4bbf69f`.
This is a local build workaround, not a portable distribution recipe.

Copy [the example configuration](../examples/local-worker.toml) to a separate
store's `engine.toml` and replace all `/ABSOLUTE` paths. It selects the reviewed
Python verification launcher, local weights and compiled Swift worker. The
launcher verifies every pinned checkpoint byte before `exec` replaces it with
the worker. It downloads nothing and emits no prompts, output or diagnostics.
The checkpoint remains `gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit`, revision
`e63570ca6709da9a7fc90073b114a12553f48479`.

```sh
mkdir -p data/live-test
cp examples/local-worker.toml data/live-test/engine.toml
# Edit the three absolute paths first.
just config-check data/live-test/engine.toml
just live-probe data/live-test/engine.toml
just live-continuity data/live-test/engine.toml
just initialize data/live-test data/live-test.token
just daemon data/live-test
# In another terminal:
just tui http://127.0.0.1:8080 data/live-test.token
```

The two live commands are opt-in and excluded from `just acceptance` and CI. The
transport probe uses synthetic prompts only. The continuity check uses disposable
stores and an injected clock, then deliberately allows an inference to finish
after pausing its life to test epoch rejection. Neither command opens the test
store named by the configuration file; they only read that file's provider and
limit settings. The daemon command opens the selected store normally.

Do not put credentials in worker arguments. Worker configuration is operator-owned
and cannot be changed by a model. Removing `[local_worker]` selects the fixture
again after restart. A broken configured worker never falls back to a fixture or
another model. The scripted reading demo requires fixture configuration.

## Boundaries and protocol

The Rust parent supplies private stdin/stdout pipes, clears inherited environment
variables, redirects stderr to null and creates a separate process group. Requests
and responses are bounded JSON lines: at most 1 MiB per request and 64 KiB per
response. Arguments are passed directly, with no shell. The worker is trusted
local runtime code, not an arbitrary plugin or a model-controlled process.

Each request includes protocol version 1, a fresh request ID, life ID, epoch,
prompt and inference profile. Every response must match those identities and the
configured model/revision. Unknown fields, malformed decisions, wrong identities,
reasoning delimiters in the answer, nonempty notes and excessive usage are
rejected without retaining raw worker output. Set `thinking = true` under
`[local_worker]` to request thinking on future life decisions. The Swift
runtime must expose a distinct reasoning stream for the checkpoint. The worker
keeps that stream separate from the JSON decision and retains up to 8 KiB,
marking clipped segments as truncated. The daemon encrypts the captured text
with the completed decision. Warmup and conversation compaction use ordinary
generation. Reading private reasoning requires a scoped reasoning credential
and creates an audit event.

The Swift worker counts the complete templated input before generation and rejects
requests that cannot fit the reserved context. Rust also checks returned usage.
`count_tokens` on this adapter is only a conservative byte bound; it is not the
checkpoint tokenizer. Status budget units become `checkpoint_tokens`, and decision
metadata records the configured checkpoint and current template version
(`visible-event-v25+mlx-worker-v8`). The daemon reserves the full context before dispatch. A valid local-worker
response settles that reservation to the measured prompt plus generated tokens.
Failed, interrupted, or unverified calls retain their full reservations. A
research continuation has its own reservation and settlement.

Protocol `mlx-worker-v7` adds `decode_reason` to an `invalid_decision` reply:
`not_json`, `code_fence`, `trailing_text`, `reasoning_after_answer`,
`output_limit`, `think_tag` or `empty`. The worker computes it from fixed
rules and never returns the rejected text. The engine accepts only these
values; any other value becomes a plain invalid decision. The worker also
removes one code fence that wraps the whole answer before parsing. For a
decoded object, the engine names the failing schema path, for example
`missing_field:decision.action.body`.

Protocol `mlx-worker-v8` adds `capture_rejected` to the request. The engine
sends it only when the operator sets `[reasoning] capture_rejected_decision =
true`. It is off by default, and without it the protocol is unchanged. With
it, an `invalid_decision` reply also carries `raw_output` (`text`,
`truncated`), the answer as generated and cut at 48,000 bytes, and any
reasoning segment. The engine rejects a reply that has `raw_output` without
the request. This option goes beyond the reasoning-only retention rule. The
engine encrypts the text into `reasoning_attempts` with its own nonce and AAD,
and audits every read. It is never written to a log, event, prompt or
timeline. The reasoning grant reads it through
`GET /v1/operator/replicants/{id}/decisions/{decision}/attempts/{attempt}`.
The `attempt_id` comes from the `inference_failed` event. The TUI `reasoning`
command, run on that event, shows the output in a separate section. A
validation rejection keeps the decoded decision JSON with its reason code.
A timeout or cancellation keeps nothing, because the worker is stopped before
it can reply.

Cancellation, timeout, dropped generation futures, invalid replies and provider
shutdown terminate the worker process group. A validated idle worker is reused;
a failed or interrupted one is discarded and loaded afresh on a later attempt.
The deadline includes verification, cold load, queue wait and generation. The
example allows 300 seconds; this remains a hard upper bound. Pause and removal
use the authoritative SQLite fence independently of worker cooperation.

`/v1/health` identifies the selected provider as `local-worker`; it is a liveness
endpoint, not proof that weights have loaded. Use `decisions` and `status` for
bounded failure and retry outcomes. Model execution holds no database transaction.

## Validation and limits

Offline subprocess tests cover request separation, reuse, identity mismatch,
malformed and oversized output, missing/extra reasoning fields, private error
redaction, usage bounds, cancellation, deadlines, dropped futures, shutdown,
environment isolation and configured daemon execution. Launcher tests require
complete byte verification before execution. The native worker has been compiled
against the pinned runtime and exercised with the live synthetic probe.

The local worker can send direct model-written replies to the creator. Broader
social messaging remains restricted to established paths.
[Live creator chat setup](creator-chat.md) Reading, private writing, sleep and the
other implemented typed actions still pass their existing host-side checks.
The production worker uses text input. General schema reliability, sustained operation, paired experiments
and M6 benchmarks remain unverified. A model returning valid JSON is not proof
that its choices satisfy the experimental goals.
