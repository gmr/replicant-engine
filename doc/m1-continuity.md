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
response. `timeline` starts from the beginning; `more` fetches the next bounded
timeline or decision page. `remove` tombstones the selected life immediately;
it cannot be resumed.
Escape or `quit` closes the client without stopping the daemon. Ctrl-C stops the
daemon. The data directory lock prevents a second writer process.

Every fixture reply says `Scripted provider: I received your message.` This is a
transport/continuity demonstration, not deliberation. There are no external
effects, tools, autonomous wakes or live model requests.

## Persistence and fencing

Each `lives/<uuid>/life.sqlite` owns immutable creation identity and the original
and expanded seed, lifecycle status/epoch, journal, accepted inputs, command
receipts, token reservations, decisions and private reasoning records. SQLite transactions use WAL and FULL
synchronous writes; SQLx executes SQLite work on dedicated threads. A transaction
checks authoritative state before accepting input, committing a reply or handling
lifecycle changes. No transaction spans the delayed fixture generation.

The host SQLite file contains credential hashes and an ID/status/epoch projection
only. It contains no seed, messages or reasoning. Startup enumerates life stores,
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
capture, metadata-tamper rejection, role separation and audit of reads. There is
no real reasoning-producing adapter connected yet.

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
invalid-output and schema upgrade tests; all 32 Rust tests and six offline Python
tests pass, along with formatting and Clippy with warnings denied.

The worker runs one fixture at a time, rotates eligible life claims and bounds
each inbox at 64 pending/processing inputs. Request bodies and pages are bounded.
Host aggregate budgets, configurable limits, policy evidence for arbitrary
proposals, first-wake scheduling, richer contact/thread
controls, reasoning retention automation, migration/backup tooling and launchd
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
response. Only the exact fixed reply has host-assessed risk evidence; arbitrary
provider proposals are withheld and receive a policy audit. This is not yet a
policy evaluator for general model output.

Each claim reserves 32,768 byte tokens against a 262,144-token allowance per
active-life hour (eight attempts). The fixture uses exact UTF-8 byte counting,
with a 1,024-token output cap. These are fixed incoming-message demonstration
limits, separate from the PRD's future autonomous-decision allowance. Reservations
are committed alongside claims and are never refunded, including cancellation,
invalid output and crashes. This conservative accounting prevents restart loops
from creating free work. Exhausted lives retain pending inputs and are skipped
until the next active-hour window; other lives remain eligible. Pause freezes
that window. Running downtime counts as elapsed active time on recovery.
`work_reserved` observer events expose the remaining allowance and next window
in active milliseconds. Reads and lifecycle controls never reserve inference.

Provider failures append a content-free `inference_failed` event and complete the
input without a reply or automatic retry. A future bounded repair/backoff policy
is still needed. Decisions and reported usage are stored privately alongside the
atomic reply transaction; reported usage does not reduce the reservation.
Existing life stores upgrade transactionally to schema version 2 by adding these
tables. Host schema remains version 1. No aggregate host budget is implemented yet.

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
