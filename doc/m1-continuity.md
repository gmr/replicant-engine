# M1: scripted continuity slice

This slice makes lifecycle and durable delivery runnable without a model. It is
not the complete M1 milestone. The daemon uses one fixed reply fixture with a
configurable delay; it never treats participant text as instructions to execute.
The standalone MLX probe is unchanged and is not a daemon dependency.

## Run

```sh
just compile
just initialize
just daemon
```

In another terminal:

```sh
just tui
```

TUI commands:

```text
create examples/mara.toml
list
host
select <life-id>
say Hello Mara
timeline
status
decisions
more
pause
resume
```

The selected role and actor appear in the header. Page Up/Down scroll the
response. `timeline` and F5 open the live timeline. End follows new entries after
scrolling back. Use `timeline all` to start at the beginning and `more` to fetch
the next bounded history or decision page. `remove` tombstones the selected life immediately;
it cannot be resumed.
Escape or `quit` closes the client without stopping the daemon. Ctrl-C stops the
daemon and interrupts its current operation; `shutdown` lets it finish first. The data directory lock prevents a second writer process.

Every fixture reply says `Scripted provider: I received your message.` This is a
transport/continuity demonstration, not deliberation. There are no external
effects, tools or live model requests. The scheduler extension supports
self-scheduled follow-ups; the default fixture chooses silence when they fire.

## Persistence and fencing

Each `lives/<uuid>/life.sqlite` owns immutable creation identity and the original
and expanded seed, lifecycle status/epoch, journal, accepted inputs, command
receipts, token reservations, decisions and private reasoning records. SQLite transactions use WAL and FULL
synchronous writes; SQLx executes SQLite work on dedicated threads. A transaction
checks authoritative state before accepting input, committing a reply or handling
lifecycle changes. No transaction spans the delayed fixture generation.

The host SQLite file contains credential hashes, an ID/status/epoch projection
and an opaque token-reservation ledger. It contains no seed, messages or reasoning. Startup enumerates life stores,
increments live epochs, resets abandoned claims and rebuilds host rows from
life authority. No model call or delivery is performed by the recovery operation.
The worker can then process accepted, unfinished inputs once the life is running.

Pause persists a new epoch and returns claimed inputs to the pending queue.
Cancellation is an optimization; the transaction fence is the guarantee. A stale
reply cannot commit even if cancellation loses a race. Resume preserves input
receipts; removal cancels queued inputs and revokes reads. Duplicate command
receipts do not perform lifecycle mutations or cancel newer-epoch work again.

An internal reply, its decision and usage, policy audit, reasoning availability and completion marker
commit in one transaction. A crash before commit retries the accepted input; a
crash after commit cannot append another reply. This is local committed-history
semantics, not an exactly-once guarantee for external services. External outboxes
are not implemented.

The journal records sequence, UTC observation timestamp, active elapsed time,
schema version, cause, correlation and audience. An injected clock tests pause
accounting. Running wall-clock elapsed time is reconciled on restart; paused time
is excluded. Sleep, intention delays, mood settlement and clock-adjustment policy
remain M2 work.

## Authorization and protocol

The [OpenAPI contract](openapi.json) covers the implemented endpoints. The daemon
only binds to loopback. Every endpoint except health requires a bearer credential;
mutation endpoints require an `Idempotency-Key`. Creation keys are scoped to the
creator; life command keys are scoped to actor and life. A changed request under
the same key conflicts. Retrying a previously accepted message while paused
returns its original receipt; new participant input while paused conflicts.

`POST /v1/threads/{id}/messages` uses the life ID as its single creator-thread ID
for this slice, returns HTTP 202 immediately and derives sender identity from the
credential. Only the persisted creator can deliver participant input. Explicit
operator creation does not grant unrelated participants contact rights.

Pages contain at most 100 events. Cursor tokens are authenticated/encrypted and
bound to actor, role, credential scope and life. `/v1/events?life_id=<uuid>` is an
SSE stream with `Last-Event-ID` reconnect. Streams poll bounded pages and do not
hold a transaction or block the worker while clients consume them. Credentials
and removal are checked on each page. A caller cannot reuse a cursor for another
life or audience. There is no event expiration yet; invalid cursors return 400,
and omitting the cursor restarts inspection from the retained beginning.

| Role | Scope |
| --- | --- |
| Operator | Create/list/control within the credential scope; inspect timeline. Can explicitly send as creator only when actor ID matches the creator. |
| Participant | Own creator conversation in one life; no management, policy audits or reasoning. |
| Observer | Timeline in one life; no mutations or reasoning. |
| Reasoning | Separate human-operated credential for reading/deleting reasoning in one life; no ordinary timeline or lifecycle access. |

Provision additional credentials locally while the daemon is stopped:

```sh
cargo run -- credential data/engine participant <life-id> creator data/participant.token
cargo run -- credential data/engine observer <life-id> reviewer data/observer.token
cargo run -- credential data/engine reasoning <life-id> human-reviewer data/reasoning.token
```

Treat credential provisioning as a trusted host operation. A reasoning credential
is an explicit human-review grant, not a token for an agent. Tokens are random,
stored hashed in the host DB, written to new mode-0600 files and never printed.
The root directory is mode 0700. No remote provisioning or revocation UI exists
in this slice. The TUI strips terminal control characters and refuses non-loopback
URLs or redirects.

## Policy and private reasoning

The fixed reply passes the compiled policy boundary and a recheck in the same
transaction as internal delivery. Only the persisted creator is an allowed
recipient. Risk evidence is clear for this fixed host-authored fixture; arbitrary
natural-language harm detection is not implemented. No endpoint can install a
policy, submit an approval or dispatch a model-proposed effect.

The fixture truthfully records reasoning as `unavailable`. A trusted-adapter
capture primitive encrypts explicitly supplied text using AES-256-GCM with a
random nonce and authenticated life/decision/revision/template/status binding.
Its private key is outside SQLite in `reasoning.key`; a missing key on an existing
store fails startup rather than silently replacing it. Tests exercise encrypted
capture, metadata-tamper rejection, role separation and audit of reads. The
[local MLX adapter](m1-local-worker.md#boundaries-and-protocol) can retain its
separate reasoning stream when thinking is enabled.

Reasoning reads require the separate grant and append a scoped audit event.
Logical deletion clears ciphertext and records an audit. It is not secure erasure
of SQLite pages, WAL files or backups. Retention currently preserves records
until explicit deletion, and removal preserves history while denying access.
Automatic retention and full purge/backup policy remain unimplemented. Backups
must preserve the private key along with the stores if reasoning is to remain
readable. Reasoning never appears in ordinary timeline/message/SSE payloads.

## Validation and remaining M1 work

The automated suite covers pending-reply pause fencing, idempotency conflicts,
restart before and after reply commit, creator persistence, host projection
corruption/rebuild, scoped reads, forged cursors, SSE reconnect, private reasoning,
queue bounds, round-robin claims, removal and terminal sanitization.

The [retained smoke result](probes/m1-continuity.json) used the actual loopback
daemon and two SIGKILL restarts: pause acknowledged in 3.46 ms, the creator and
receipt survived, and history contained exactly one input, one reply and one
reply policy audit. A pseudo-terminal run authenticated the TUI, rendered Mara
in the list and exited normally. This is a local observation, not a general
latency guarantee. The provider/budget extension adds recovery, exhaustion,
invalid-output, schema upgrade and host-budget tests; all 84 Rust tests and six
offline Python tests pass, along with formatting and Clippy with warnings denied.

The worker runs one fixture at a time, rotates eligible life claims and bounds
each inbox at 64 pending/processing inputs by default. Request bodies and pages are bounded.
Policy evidence for arbitrary proposals,
richer contact/thread controls, reasoning retention automation, migration/backup tooling and launchd
integration remain M1/later work. The TUI is deliberately a small HTTP client,
not the final participant/observer experience. Model support is not blocking any
of this continuity work.

## Provider execution and durable budgets

The worker now calls the Rust `Provider` interface. The default adapter still
returns the same deterministic fixture. Requests contain immutable laws, the
life's visible identity, authenticated creator ID and the claimed input. Original
seed metadata, numeric personality traits and private reasoning are excluded.
The worker independently enforces cancellation and a 61-second deadline. SQLite
revalidates life ID, authoritative epoch and pending claim before committing a
response. Wait is permitted without an external effect; only the exact fixed
reply has host-assessed disclosure evidence. Other provider proposals are withheld and receive a policy audit. This is not yet a
policy evaluator for general model output.

Each claim reserves 32,768 byte tokens against a 262,144-token allowance per
active-life hour (eight attempts). The fixture uses exact UTF-8 byte counting,
with a 1,024-token output cap. These are default incoming-message demonstration
limits, separate from the PRD's future autonomous-decision allowance. Reservations
are committed alongside claims and are never refunded, including cancellation,
invalid output and crashes. This conservative accounting prevents restart loops
from creating free work. Exhausted lives retain pending inputs and are skipped
until the next active-hour window; other lives remain eligible. Pause freezes
that window. Running downtime counts as elapsed active time on recovery.
`work_reserved` observer events expose the remaining allowance and next window
in active milliseconds. Reads and lifecycle controls never reserve inference.

Provider failures append a content-free `inference_failed` event. Timeouts and
temporary provider unavailability get bounded retries with durable backoff; other
errors complete the input without a reply. Schema-repair prompting remains future
work. Decisions and reported usage are stored privately alongside the
atomic reply transaction. Only validated usage from the built-in local worker
can reduce a completed inference reservation.
Existing life stores upgrade transactionally to schema version 9, adding budget,
decision, attempt-tracking, scheduled-wake, sleep-cycle, work, encounter, opinion,
reflection, affect, appraisal and goal tables. Host stores upgrade transactionally
to version 2 for the aggregate budget ledger.

## Operational inspection

After selecting a life, `status` shows its lifecycle epoch, projected active time,
pending/processing queue counts, current token reservations and next active-hour
budget window. Work state distinguishes idle, queued, processing, paused and
budget exhaustion. The latest policy outcome or provider failure is shown
separately, so an idle queue does not imply a successful reply.

`decisions` lists policy outcomes and inference failures with journal sequence,
receipt/decision ID, timestamp, available epoch, action kind and reported usage.
Failure records have null decision epoch, action kind and usage because no
structured response was committed. `more` continues whichever timeline or
decision page was last opened successfully. Pages contain at most 100 records.

The routes are `GET /v1/replicants/{id}/status` and
`GET /v1/replicants/{id}/decisions?cursor=...`. They require an operator or a
life-scoped observer; participant and reasoning-only grants do not grant access.
Removed lives return 404. All queries run against the life store and do not
append events, tick persisted time, reserve work or trigger inference. Status
projects elapsed running time at read time; paused time stays frozen. Decision
summaries omit message bodies, raw provider notes and private reasoning.

The [inspection smoke result](probes/m1-inspection.json) records a disposable
loopback run with two SIGKILL restarts and a real TUI pseudo-terminal. Status,
decisions and pagination rendered successfully; pause acknowledged in 1.95 ms.
This is a local measurement, not a latency guarantee.

## Host inference allowance

The shared host has a default allowance of 524,288 fixture byte tokens per wall-clock
hour: sixteen full-context attempts across all lives. Each attempt still needs
its own per-life active-hour allowance. `status` shows `host_budget_exhausted`
when a pending life has its own allowance but the host has none. Paused lives stay
paused, and in-progress reservations may finish after the allowance is exhausted.
Pending inputs remain durable until a future window. Lifecycle controls and reads
consume no tokens. Limits are configurable demonstration defaults.

Use `host` in the TUI or `GET /v1/host/budget` to see the shared allowance, reserved
and remaining tokens, and the next window in Unix milliseconds. This requires a
global operator credential. Scoped operators and observers see only whether their
life is blocked; they cannot read aggregate host usage.

A claim first commits an opaque host reservation, then commits its corresponding
life reservation and lifecycle-fenced claim. These are separate transactions.
Failure or a crash between them retains the host charge without running inference;
recovery never refunds it. This deliberately permits overcharging, not overspending.
The host ledger stores no life IDs, message bodies, prompts or decision payloads.
A persisted clock high-water mark prevents clock rollback from reopening an earlier
budget window. Host projections can still be rebuilt independently of this ledger.
Backups must preserve the host budget ledger along with credentials and life stores.
Upgrading a version-1 host starts the new aggregate ledger empty; existing per-life
reservations remain enforced.

Tests cover fair allocation across three lives, twenty concurrent claim requests,
restart and clock rollback, a forced life-commit failure after host charging,
version-1 migration and scope restrictions on host inspection.

The [host-budget smoke result](probes/m1-host-budget.json) records a disposable
run with the `host`, `status`, `decisions` and pagination commands rendered in a
real TUI pseudo-terminal, plus two SIGKILL restarts. Pause acknowledged in 3.27 ms
in that local run; this is not a latency guarantee.

## Configuring the daemon

An optional `<data-dir>/engine.toml` configures inference and queue limits. Copy
`examples/engine.toml` to `data/engine/engine.toml`, edit it, then validate:

```sh
just config-check data/engine/engine.toml
```

The checker prints the effective configuration without opening stores. Restart
`just daemon` to apply changes; there is no hot reload. Missing configuration or
omitted fields use defaults. Unknown fields, invalid types and out-of-range values
fail startup before the lock, database migrations or recovery mutations. Files
are limited to 64 KiB. Configuration cannot change model identity or policy.

| Setting | Default | Accepted values |
| --- | ---: | --- |
| `context_tokens` | 32,768 | 2–1,048,576 |
| `max_output_tokens` | 1,024 | Positive and smaller than context |
| `timeout_ms` | 61,000 | 1–300,000 |
| `max_inference_attempts` | 3 | 1–10 failed attempts before stopping retries |
| `retry_backoff_ms` | 1,000 | 1–60,000 |
| `max_pending_inputs` | 64 | 1–1,024 |
| `life_tokens_per_active_hour` | 262,144 | At least one context; at most 1,000,000,000 |
| `host_tokens_per_wall_hour` | 524,288 | At least one context; at most 1,000,000,000 |

The reservation per attempt equals `context_tokens`. The request profile, provider
bounds and response validation use the same configuration. Token units remain
UTF-8 bytes for the fixture. A context too small for the visible identity, laws
and incoming message produces a bounded inference failure; a timeout shorter than
the fixture delay likewise fails the attempt.

Existing charges survive a limit or context change. Successful local-worker calls
settle to measured usage. Failed or unverified calls keep the full reservation. Lowering a limit below usage blocks new claims until a future window;
raising it allows work within the new ceiling. Reducing the queue limit preserves
accepted inputs but blocks new deliveries while the queue is full. Pausing and
removal remain available. `status` reports effective context, output, timeout and
queue settings; `status` and `host` show current budget ceilings.

## Failure recovery and safe client retries

Timeouts and temporary provider unavailability may retry the same accepted input.
By default, retries stop after three reported failures. The first delay is one
second of active-life time; subsequent delays double up to a 60-second ceiling.
Failure count and due time are persisted in the life store. Pause freezes the
countdown, restart preserves it, and removal cancels the pending input. Other
eligible messages can run while a retry waits. The daemon asks once more for a
malformed waking answer in the same turn. A second malformed answer, invalid requests,
missing scripts and context/output budget errors are terminal. Cancellation does
not count as a reported failure, but every new claim still charges both budgets.

Each claim has a distinct reservation ID as well as its lifecycle epoch. Result
commits, failure handling, cancellation release, prompt construction and reasoning
capture reject an earlier attempt after a replacement claim. This also fences late
results from two attempts within the same epoch. `status` reports `retry_backoff`,
delayed queue count and the next retry time in active milliseconds. Failure entries
in `decisions` retain their own null action/usage even if a later attempt succeeds.

The TUI retains up to 64 uncertain mutations in memory, including their original
method, path, body and idempotency key. Transport errors, invalid response bodies,
HTTP 408 and server errors leave the request available for replay. Use `pending`
to list IDs and `retry <id>` to resend an identical request; changing the selected
life does not change the saved target. A valid successful response or definitive
client-error response resolves it. Do not retype the original mutation to retry it,
since that creates a new key. Reads do not consume pending-mutation slots.

This client history lasts only until the TUI exits; it is not a durable credential
or request spool. After restarting a client, inspect the timeline to determine an
uncertain outcome. The server's receipts remain durable independently of the TUI.

The [retry smoke report](probes/m1-retry.json) records a dropped response after
server acceptance, followed by a TUI retry returning the original receipt with
one input event. It also covers two forced daemon restarts and operational TUI
views. Pause took 1.88 ms in that disposable local run, not a latency guarantee.

The [M2 initiative slices](m2-initiative.md) add self-scheduled follow-ups,
wait decisions, sleep interruption and granted reading with fading recall.
The current life schema is version 9. The [interactive testing guide](m2-testing.md)
tracks PRD coverage and remaining work across both milestones.

The optional [local MLX worker](m1-local-worker.md) now supplies real model
decisions through the same lifecycle and budget fences. Default runs remain
scripted. Live transport validation does not complete the broader policy or
unattended-operation requirements.
