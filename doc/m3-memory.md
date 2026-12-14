# Sleep review and staged recall

This is the first M3 memory slice, not completion of M2 or M3. It uses the existing
provider contract and a bounded sleep task. The default fixture declines the
review; scripted ratings demonstrate the rules. No live-model consolidation result
is claimed.

Run `just acceptance` or `cargo run --locked --example sleep-review`. The scenario
reads three encounters, advances twelve active hours, starts sleep and submits
ratings 0.80, 0.45 and 0.10. It verifies promotion, deferral and fading while
preserving strength at 0.5. After restart and 720 more active hours, only the
promoted encounter remains in ordinary recall, at strength 0.25. The measured
output is [m3-sleep-review.json](probes/m3-sleep-review.json).

## Durable review protocol

Life schema 13 adds per-encounter memory state, sleep review jobs and fixed review
items. At sleep onset, select at most eight granted short-term encounters, oldest
unreviewed first, and record the cycle ID and encounter cutoff. Items are separate
experiences even if they concern the same work. The context includes encounter
identity, revision, title, latest recorded opinion and prior deferrals. It does not
include raw journal history, ordinary reading context, private provider notes or
new evidence invented by the reviewer.

The scheduler may claim only the current cycle's review while sleeping. It applies
the normal token reservations, attempt limits and backoff. The provider can submit
`review: {cycle_id, ratings: [{encounter_id, importance, reason}]}` with a wait
action. Ratings must be finite within [0, 1], refer to distinct authorized batch
items, and have a nonempty reason of at most 512 bytes. The versioned rule is:

| Importance | Outcome |
| --- | --- |
| At least 0.70 | Promote the encounter to long-term recall. |
| At least 0.30 and fewer than three prior deferrals | Retain short-term recall and increment deferrals. |
| Otherwise | Fade from ordinary recall and search. |

Every accepted rating preserves current strength and anchors the next decay
interval. Short-term half-life remains 12 hours; long-term half-life is 720 hours,
with the same seeded forgetfulness factor. Linked opinions inherit the encounter's
stage and strength. Reflections retain their own short-term decay and cannot
outlive any source's eligibility. Faded encounters cannot support later opinions,
appraisals, reflections or goal completion. Delayed read-result inputs also check
current strength before exposing source text, including time elapsed after claim. Journal entries remain available to
authorized observers and never become ordinary recall sources.

A completed batch can omit items; omitted and deferred encounters remain eligible
for a later sleep cycle. A plain wait declines the batch without rating anything.
The current rule does not accept a new reason alone as evidence for a fourth
deferral, nor does it implement a lasting-consequence override.

## Interruption and recovery

Review mutations, their audit events and decision completion share the fenced
transaction. A restart retries a pending receipt with a new attempt reservation;
old attempts cannot commit. Pause freezes time and fences active work. A permitted
message ends sleep immediately, cancels the pending review and leaves unreviewed
encounters for the next cycle. Late results also fail after the intended deadline,
even before the scheduler processes waking. Waking never requires successful review.

Sleep review decisions cannot send, read, reflect, set goals, apply ordinary
appraisals or schedule follow-ups. Even the otherwise assessed fixture reply is
rejected during sleep. Source revocation fences outstanding results and removes
revoked items from the next context. A partial batch cannot commit if any submitted
rating is invalid.

`status` includes the latest `sleep_review` state and batch size. `memories` shows
short- or long-term stage and projected strength. Observer timeline events record
the rating, reason, prior stage, outcome and rule version; observation does not
reinforce memory. The OpenAPI contract includes these fields.

Tests cover the three outcomes, strength continuity, restart, interrupted review,
expired results, invalid and duplicate evidence, eight-item bounds, revocation,
three deferrals and schema-12 migration. Dreams, gist retention, richer review
evidence, self-image, learned personality and graph/semantic retrieval remain
outstanding.
