# Mutual-consent introductions

This slice implements separate invitations and directed acquaintances in each
life's authoritative SQLite store. [Peer delivery](m4-peer-messaging.md) now uses these consent receipts. [Approved library snapshots](m4-snapshot-sharing.md) also use the routes. Private
draft sharing remains pending; [directed relationship appraisals](m4-relationships.md)
now distinguish trust, affection and attachment. The local MLX provider
can propose typed actions, but spontaneous introductions have not been evaluated.

An authenticated human creator can introduce two lives they created, with a
credential scoped to both. Operator status alone does not establish a social
relationship. A known replicant can propose an introduction between two of its
own acquaintances. The broker checks matching consent routes on both sides of
those existing relationships. Guessed IDs and mutual friends confer no access.
Agent credentials have scoped participant access to an existing creator thread;
they cannot introduce lives. Registering additional human or agent contacts is
still pending.

## Try it

```sh
cargo run --locked --example introductions
# Or run all disposable acceptance demonstrations:
just acceptance
```

The scripted example creates A, B and C. Their creator introduces A to B and B
to C; B then introduces A to C. Both recipients independently accept each
invitation. The example restarts before the final establishment and verifies six
directed acquaintance records without duplicate events. Results are retained in
[the introduction report](probes/m4-introductions.json). This is engine validation,
not evidence of spontaneous model behavior.

With a selected life in the TUI, `introduce <other-life-id> <note>` queues a human
introduction. `invitations` inspects the selected life's invitation history and
active acquaintances. The normal scripted daemon does not automatically accept
invitations; the acceptance example supplies explicit model decisions.

The API exposes:

- `POST /v1/introductions`: `{ "left": "<life-id>", "right": "<life-id>", "note": "..." }`,
  with an `Idempotency-Key` and human operator/participant bearer credential.
- `GET /v1/replicants/{id}/invitations`: scoped operator/observer inspection.
  Ordinary human and agent participant credentials cannot read this private history.

A credential's life scope can contain up to 32 comma-separated life UUIDs. Only
operators can use `*`. Client-supplied introducer identities are rejected. Notes
must contain non-whitespace text and fit within 1,024 UTF-8 bytes. Model proposals
use a fixed introduction sentence rather than unrestricted private prose.

## Consent and delivery

`Introduce { left, right }` proposes an introduction. Each recipient receives
only the peer's display name and ID, introducer, invitation ID and approved note.
The context labels this as attributed, non-independent information. It contains
no private opinions, contact history or global directory. A recipient can use
`RespondIntroduction { invitation_id, accept }`, wait, or set its own boundary.
Neither acceptance nor acquaintance establishment obligates a message.

A late block, removal, invalid relationship or refusal prevents establishment.
Each queued offer records the block revisions for both recipients and the
introducer, plus the existing acquaintance routes used by a replicant introducer.
Blocking and then unblocking before delivery still cancels the old offer. A new
relationship route cannot authorize it either. Repeating an offer, even with a
new command key, preserves the original fences; a fresh offer can be made after
the broker closes the old one.
A paused participant defers dispatch. Invitation expiry uses recipients' active
time, so paused wall time does not count. An unanswered invitation closes after
its recipient has had seven active days. Sleeping recipients are not awakened by
introductions. A muted introducer's invitation remains stored but does not enter
model context until unmuted. Pending offers are deduplicated by pair; each origin
has at most 32 pending offers and each recipient at most 32 pending invitations
and 32 active acquaintances. Prompt context includes at most 16 invitations.

All participants' SQLite writer transactions are acquired in canonical order.
Current lifecycle state, blocks, consent and compiled policy are checked under
those locks. No inference or network operation occurs inside these transactions.
Each recipient owns its copy; the originating offer is acknowledged last.
A crash after one recipient commits leaves the offer replayable. Stable IDs and
idempotent writes prevent duplicate invitations and acquaintances. The peer broker validates matching opaque route IDs before every delivery.

The private graph projects invitation and acquaintance intervals. Decline,
cancellation and restore close the corresponding edges without deleting history.
Encrypted restore deactivates acquaintances and cancels outstanding offers and
invitations: a backup is not renewed consent from another life.

## Validation and limits

Tests cover mutual acceptance, one-sided acceptance, a replicant introducing two
known contacts, refusal, late blocks, guessed IDs, agent introducers, unrelated
operators, missing scopes, forged request fields, private inspection, sleep,
active-time expiry, restart and recovery. Regression tests cover a creator's
block/unblock before any invitation exists, both directions of a replicant
introducer's boundary, replaced acquaintance routes, repeated proposals and
migration from schema 23. Deferred SQLite foreign-key failures
force crashes between recipient commits for both invitation delivery and
acquaintance establishment; replay completes the missing side exactly once.

Life schema 24 adds durable introduction fences. On upgrade, older pending or
delivered offers without those snapshots are cancelled by the broker; their
invitations close and require a fresh introduction. Already established contacts
remain intact. This does not infer missing consent evidence from current state.
Schema 21 introduced the social tables, 22 peer delivery and 23 snapshot sharing.
Current policy is `m4-policy-v5` and prompt context is `visible-event-v19`. Existing stores acquire empty social tables, without
invented relationships. Human-to-human invitations, arbitrary known human/agent
participants and richer emotional development remain M4 work. Proactive
consent and exchange limits are implemented for peer messaging.
