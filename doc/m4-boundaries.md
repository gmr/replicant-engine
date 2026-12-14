# Directional contact boundaries

This first M4 slice adds durable blocks for the established creator relationship.
It covers creator blocks, muted unread messages and late replies in A4, A20 and
A23. Introductions, other contacts, trust/attachment, proactive consent and snapshot sharing
remain separate unfinished work; this is not a completed social milestone.

Run `cargo run --locked --example contact-boundaries` or `just acceptance`.
The [scripted report](probes/m4-contact-boundaries.json) demonstrates a blocked
message leaving sleep untouched, restart persistence, one permitted interruption
and rejection of a reply that finishes after a new block.

## Ownership and enforcement

Life schema 19 stores a directional boundary keyed by its owner and peer. Either
party's block prevents new contact in both directions. Only that owner can lift
its own block. Creator identity remains an immutable fact; it does not provide a
social override. A global operator acting under a different participant identity
has no automatic relationship and cannot change the creator's boundary.

A participant uses `POST /v1/replicants/{id}/contact-boundary` with an idempotency
key and `{"blocked": true}` or `false`. The owner comes from the authenticated
credential; request bodies cannot choose another owner. `block` and `unblock` in
the TUI perform these requests for the signed-in participant. They remain
available while the life is paused and do not resume it.

A life can propose `contact_boundary` with `participant` and `blocked`. Rust
validates the known relationship and applies the change only after the immutable
policy boundary allows it. The action changes the life's own side, never the
participant's. It is unavailable inside sleep review or dream tasks. A blocked
life can still choose private work and later reconsider its own block at a normal
internal decision opportunity. The current provider remains scripted.

A changed boundary increments the authoritative epoch. A block cancels pending
messages from the peer; in-flight provider results become stale. Unrelated
internal work can retry under a fresh reservation. HTTP boundary changes also
cancel an older active inference as a resource optimization. Cancellation is not
the correctness fence. The same transaction contains the change, cancellation,
audit and idempotency result. A failed model-decision commit rolls everything back.

Delivery rejects blocked messages before appending events or considering a sleep
wake. Send proposals independently load current boundaries in policy context
before committing delivery. This applies even to an otherwise approved fixture
reply and to an operator acting as the creator. An unblock does not resurrect
cancelled messages or replies. Removed lives remain unavailable; pause and removal
remain operator operations independent of social blocks.

## Inspection

`contacts` calls `GET /v1/replicants/{id}/contacts`. A participant sees only its own
side. Scoped observers and operators can inspect both. Results contain no private
explanation. `status.contacts` separately shows whether contact is available,
without conflating a block with chosen silence, sleep or exhausted inference
budget. Reads create no events or inference.

Observer-only `contact_boundary_changed` events preserve ownership and state.
The graph projects directed `BLOCKS` edges with journal validity intervals; lifting
a block closes its interval rather than deleting history. Rebuild and restart do
not lift blocks. Backup snapshots retain the boundary table as authoritative state.
An older backup is a historical snapshot; operator recovery remains an explicit,
paused operation, not an automatic way to roll the running life backward.

Tests cover blocked creator messages, immutable block ownership, unrelated
operators and guessed peers, participant/observer HTTP scope, forged owner fields,
late results, pending cancellation, replay, sleeping lives, restart, graph history,
read-only inspection, model unblock and transactional rollback. Muting is implemented separately below.

## Muting and unread messages

Life schema 20 adds directional mutes and a private durable outbox. A life can
choose `contact_mute` with `participant` and `muted`; a participant changes its own
side through `POST /v1/replicants/{id}/contact-mute` and `{"muted": true}` or
`false`. TUI commands are `mute` and `unmute`. Only the owner can change its mute;
unmuting never lifts either party's block. Muting fences in-flight decisions and
retries their inputs under the new epoch instead of discarding them.

When the life mutes its creator, accepted messages wait in its inbox. They remain
out of model context, do not interrupt sleep and do not prevent choosing sleep.
Unmuting makes them eligible for normal inference; it does not oblige a reply.
Acknowledging a receipt means accepted, not read. The authorized observer journal
can retain the message while the model cannot see it. Existing paused-delivery
rules still apply: muting does not bypass an operator pause.

A participant muting the life defers approved replies in the private outbox.
Queued bodies are absent from participant events until delivery. The worker
rechecks the running lifecycle, current epoch, blocks, mute and immutable policy
before committing a message. It does not call inference again. During sleep or
pause the message remains queued. A later block, removal or explicit restore
cancels pending delivery; lifting the block cannot revive it. Restart preserves
the queue and reassesses it under the new epoch.

Current send evidence still permits only the fixed continuity reply. Arbitrary
model-authored communication and wider disclosure assessment remain unfinished.
A changed queued payload is held and cancelled by the current policy rather than
being treated as previously approved. Exchange satisfaction and its rest cost
apply once when the reply is actually delivered, not when it enters the queue.
Other changes accepted with the original decision are not reapplied on delivery.

Accepted unread messages and the pending outbox are bounded by the configured
`max_pending_inputs`. A full muted inbox does not consume the ready-work allowance
for a scheduled internal opportunity; otherwise the life could never reconsider
its mute. The scheduler can therefore hold an internal opportunity alongside a
full unread inbox. Bedtime selects only eligible inputs, and all inference still
requires its normal durable reservation.

`contacts` includes `blocked` and `muted` independently. `status.contact_waiting`
reports `muted_inputs` and `outgoing_pending`; the ordinary pending count describes
eligible input. Inspection never releases messages or wakes a life. The graph
retains directional `MUTES` intervals separately from `BLOCKS`.

Run `cargo run --locked --example contact-muting` or `just acceptance`. The
[retained result](probes/m4-contact-muting.json) demonstrates a queued reply,
restart, delivery without new inference, and satisfaction applied once. Tests
also cover unread canaries through sleep/restart, unmute, a saturated muted inbox,
late mutation fences, a later block, changed queued payloads, paused delivery,
restore cancellation, outbox limits, HTTP scope and idempotency.
