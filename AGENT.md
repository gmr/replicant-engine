# Replicant Engine agent guidance

## Scope and sources

Read `doc/replicant-engine-PRD.md` for requirements, `README.md` for current status,
and `doc/m1-continuity.md` for implemented behavior and limitations. Distinguish
working features from planned milestones. Model compatibility work must not
block progress on the deterministic engine. Do not silently substitute a model.

## Architecture invariants

- Each life's private SQLite store is authoritative for lifecycle state and its
  monotonically increasing epoch. Host lifecycle data is a rebuildable projection.
- Validate the authoritative state and epoch when committing mutations and
  dispatching effects. Cancellation saves resources; transaction fencing provides
  correctness. Never hold a database transaction across inference or network I/O.
- Commit accepted state, policy audits and internal deliveries atomically. Preserve
  idempotency receipts and recovery behavior. Count retries against durable budgets.
- Keep each life's messages, seed, memory and reasoning isolated. Authenticate and
  authorize every scoped API operation; client-supplied actor IDs confer no trust.
- Policy enforces the immutable ordered Laws 0, 1 and 2. Model output cannot grant
  capabilities, override policy, or establish its own risk evidence.
- This is a personal experiment run by its operator on their own machine. Prefer
  convenient defaults and visible diagnostics over hardening; offer hardening as an
  option. Model reasoning and rejected output are stored encrypted and readable by
  operators; keep them out of model prompts so they never feed back into a life.
  Model-visible context also excludes numeric seed traits and experiment metadata.
- Ordinary operational observation must not wake a life, reserve inference, or
  create domain events. Reasoning reads are still audited.
  Keep pause and removal independent of provider responsiveness and work budgets.
- Human clients use the scoped HTTP API, which binds to loopback. Never log
  credentials. Verbose mode (`serve --verbose`) may print messages, decisions and
  model output to stdout; default output stays brief.

## Code organization

Use Rust 2024 with the declared minimum Rust version in `Cargo.toml`. Put reusable
logic in `src/` library modules and keep `src/main.rs` focused on CLI wiring.
Persistence lives in `src/continuity/`; HTTP and terminal clients are separate.
Integration suites live under `tests/<feature>/mod.rs`, registered by
`tests/tests.rs`. Keep changes focused and preserve existing user edits.

Update `doc/openapi.json` when changing HTTP routes or response shapes. Document
new user commands and actual limitations. Make schema changes compatible with
existing stores and test migration and restart behavior using disposable data.
Never use the user's live data directory for automated tests.

## Commands and validation

```sh
just compile
just initialize  # Once, for a new local store and private operator token
just daemon      # Foreground; Ctrl-C stops the daemon
just tui         # In a separate terminal

cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
python3 -m unittest discover -s scripts/probes -p 'test_*.py'
```

`just test` additionally produces HTML coverage using `cargo-llvm-cov`. Hooks use
`prek` with `.pre-commit-config.yaml`. This repository uses SHA-256 Git objects.
Preserve that object format, the lockfile and configured signing;
do not bypass failing hooks or signing without authorization.

Use injected clocks, deterministic providers and temporary stores for behavioral
tests. Cover isolation, stale results, authorization, idempotency and recovery
where affected. Offline tests must not require Apple hardware, model weights or
API keys. Live inference and research probes are opt-in. Report the checks run
and any remaining limitations; do not claim an entire milestone from a partial
slice. Do not commit runtime data, credentials or model weights.
