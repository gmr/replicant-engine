# Directional contact boundaries

This first M4 slice adds durable blocks for the established creator relationship.
It covers the creator-block and late-reply parts of A4, A20 and A23. Introductions,
other contacts, trust/attachment, muting, proactive consent and snapshot sharing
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
read-only inspection, model unblock and transactional rollback. Muting will need a
durable unread queue and separate handling from rejection; it is not represented
as a block in this implementation.
