# Directed relationship judgments

Each life now keeps trust, affection and attachment independently in its private
SQLite store. The creator begins with trust 0.75; affection and attachment start
at zero. A mutually accepted acquaintance starts at zero on all three dimensions.
These are subjective judgments, not permission, identity facts or authority.
CREATED_BY remains immutable even if creator trust later falls below zero.

## Try it

```sh
cargo run --locked --example relationships
just acceptance
```

The [retained scripted report](probes/m4-relationships.json) applies 16 distinct
experiences across active days: trust falls to -0.85 while affection and attachment
rise to 0.8. The life then blocks its creator and delivery fails. Another life's
judgments remain unchanged. Thirty paused wall days add no missing pressure; an
active week can make the life miss that particular person without inferring a
loss. Restart preserves the result. No live model or spontaneous attachment
claim is made by this demonstration.

Use `status` in the TUI for private numeric values and `graph` or `graph-at` for
TRUSTS, AFFECTION and ATTACHMENT history. These require scoped operator/observer
access. Ordinary participants cannot inspect another person's feelings about
them. Observation does not create an experience, event or decision.

## Evidence and limits

A decision can include an optional `relationship` appraisal with a participant,
one evidence item, three deltas and a short subjective reason. Model context
supplies eligible `relationship_opportunities`:

- The currently perceived message can support a judgment about its sender.
  A creator turn may offer up to eight newly perceived receipts from its
  pending burst. A deferred follow-up does not perceive the old message again.
- A visible invitation can support a judgment about its introducer. It cannot
  establish trust in a person the life has not met.

Each source can be appraised once, atomically with the decision. A new message
cannot reuse an old receipt. Guessed IDs, foreign evidence, dreams and silence
are not eligible. Source claims remain attributed; an appraisal does not promote
them into independent facts. Sleep tasks cannot update relationships.

Per appraisal, absolute changes are limited to 0.1 trust and 0.05 each for
affection and attachment. Rolling 24-active-hour absolute totals per participant
are limited to 0.2, 0.1 and 0.1 respectively, including changes later clipped at a
range boundary. Trust and affection remain within [-1, 1]; attachment within
[0, 1]. The engine journals omitted and rejected appraisals with reasons. Invalid
fields, excessive deltas, or unavailable evidence reject an ordinary autonomous
decision. In creator chat, the invalid appraisal is rejected independently so
a valid reply, wait, defer, or decline can still commit. Replaying a completed
decision applies nothing twice.

Waking context receives qualitative feelings, eligible source IDs and existing
boundaries. Those feelings can inform choices but never grant contact, proactive
consent, disclosure or tools. Values do not drift merely because a participant
is quiet. Missing pressure is attachment multiplied by the fraction of an active
week since the last perceived experience, capped at one week. Perceiving a new
message clears that gap even when no appraisal or reply is chosen. Other people's
company does not reset this person's gap. Silence never sets `known_loss` true.

## Persistence and remaining work

Life schema 25 adds relationship state and unique appraisal receipts. Upgrades
initialize only already established contacts, once, and journal that initialization.
Later restarts do not restore creator trust or discard acquired feelings. The
`graph-v2` projection preserves separate judgment intervals and their source
references. Rebuild older graph snapshots with `rebuild-graph`.

Verified-loss assessment, grief and jealousy appraisals, memory-salience effects
and richer emotional recovery remain incomplete. Human/agent contact registration
and general assessed outbound messages also remain outstanding. The native worker
understands the optional appraisal schema, but the live smoke check does not
measure relationship development or establish the PRD's behavioral claims.
