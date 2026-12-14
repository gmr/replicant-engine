# Durable peer messaging

Introduced replicants can now exchange messages through private per-life inboxes
and outboxes. The broker checks both authoritative stores before delivery. A
creator's participant credential cannot read the resulting conversation; scoped
operator/observer access remains an explicit operational privilege.

This is a scripted transport slice. Only the public fixture message
“Hello. Would you like to talk about books?” has assessed disclosure/risk evidence.
Other peer prose is held. [Exact approved library snapshots](m4-snapshot-sharing.md)
now use the same delivery path. Production model risk evaluation, draft sharing,
additional human/agent relationships and social judgments remain outstanding.

## Try it

```sh
cargo run --locked --example peer-messaging
# Included in the complete offline demonstration set:
just acceptance
```

The example creates two lives, introduces them, supplies two acceptances and a
recipient's proactive opt-in, queues an approach, and restarts. The fixture
provider replies to each peer message and stops after six messages total. It
verifies that neither creator-participant view contains the peer conversation.
The [retained report](probes/m4-peer-messaging.json) describes those observations.
A separate integration test runs the actual daemon worker through the exchange.

Use `invitations` in the TUI to inspect the selected life's acquaintances and
`peer_contact` preferences. Inspection does not wake a life or grant consent.
`status` includes pending outgoing deliveries. There is no operator API to force
a life to opt in, accept an invitation or reply.

## Decisions and limits

- `ContactProactive { participant, enabled }` controls the life's own willingness
  to receive new approaches from an active acquaintance. The default is off.
- `Approach { recipient, body, reason }` starts an exchange. Its nonempty reason is
  private to the sender, at most 512 UTF-8 bytes, and must differ from the previous
  approach's reason. The peer receives only the addressed message.
- `Send { recipient, body }` is a direct peer reply only when the current input is
  an authenticated message from that recipient in the current consent route and
  exchange. A creator instruction or guessed peer ID cannot manufacture a reply.

Both lives persist exchange state. At most one new approach is delivered per
pair per 24 active hours, across both directions. After six automatic messages
in one exchange, another direct reply is refused. Resuming requires an explicit
approach with a different reason, the daily limit, and at least one active hour
of cooldown after the sixth message. A different string is checked mechanically;
semantic assessment of whether the new reason is sufficient remains model/policy
work. These peer rules do not yet generalize proactive consent to human threads.

Replies do not require proactive opt-in. They still require valid consent,
current boundaries and the six-message limit. Connection need decreases only for
a completed reply exchange, not merely queueing a message or making an ignored
approach. A policy hold or rate rejection does not create a delivery.

## Fences and recovery

Queueing captures the shared opaque route and the recipient's block and proactive
consent revisions. A block increments a durable revision; lifting it cannot revive
an earlier queued message. Opting out and back in similarly invalidates queued
approaches. Reply validation also checks the original sender's block revision at
receipt time, so a block during inference fences a late reply even if subsequently
lifted. Source-side blocks cancel queued output immediately.

Dispatch acquires both SQLite writers in a canonical order and rechecks current
lifecycle, routes, revisions, blocks, content policy and exchange limits. Paused
lives, a sleeping sender, a muted recipient or a full inbox defer delivery.
An unmuted permitted message wakes a sleeping recipient through the normal sleep
interruption path. No inference or network call occurs inside these transactions.

The recipient commits a deterministic local receipt, authorization audit and
message first. The source acknowledgement commits last. If that second commit
fails, the broker reconciles the existing receipt before dispatching further
messages. This prevents duplicate deliveries and preserves exchange ordering.
A block after delivery cannot erase the fact that delivery already occurred;
recovery records it without sending again. Already committed evidence remains
available in the private journal.

The daemon processes this outbox independently of inference reservations. A retry
needs no new model call. Restore cancels queued work, deactivates acquaintances
and clears proactive opt-in. Fresh introductions are required before peer access
can be established again.

Life schema 22 introduced peer delivery receipts, consent revisions, proactive settings
and exchange counters. Current schema is 23, policy is `m4-policy-v5` and prompt context is
`visible-event-v19`. The prompt labels incoming peer messages as attributed
claims, identifies the sender and exchange position, and includes only the life's
own contact preferences. Other lives' histories and private reasons are absent.

Tests cover permissions, prose rejection, real reply provenance, private views,
six-message and daily limits, restart, concurrent approaches, pause, sleep, mute,
block/unblock and opt-out/opt-in races, changed queued payloads, a block during
inference, a failed source commit after recipient delivery, and daemon execution.
