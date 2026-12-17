# Self-image and bounded development

This slice adds current personality, learned drive sensitivities and a separate
self-account. It supports part of A2 and M3; it is not evidence of autonomous
personality evolution. Run `cargo run --locked --example development` or
`just acceptance`. The [scripted report](probes/m3-development.json) records three
independent readings over 48 active hours, bounded changes, a changed qualitative
interruption context and restart continuity.

## Consolidation rule

Life schema 16 stores current traits separately from immutable original/expanded
seed data. The four personality coordinates start at their expanded seed values;
six drive sensitivities start at their seeded weights. Migration initializes
missing state. Restart preserves learned values instead of recomputing them from
the original type.

A sleep review can include an optional `development` proposal with supporting and
conflicting encounter IDs, coordinate deltas, an optional self-image and a reason.
All sources must be distinct, granted and currently recall-eligible. Each one must
be in this cycle's bounded review batch, or be one of up to eight older memories
that the review offers in `sleep_review.development.sources`. Supporting and conflicting sets cannot overlap.
Reflections, dreams, drafts, participant labels and self-descriptions cannot count
as independent encounters.

`development-v1` enforces:

- At least three supporting encounters spanning 48 active hours for any trait
  change. A pause does not advance the qualifying interval.
- A finite nonzero delta of at most 0.05 in either direction, once per coordinate
  per active day. Personality is clamped to [-1, 1]; sensitivities to [0, 1].
- Each sorted supporting evidence set is consumed once. Reordering it, changing
  the explanation or changing the conflicting set cannot reuse it.
- No updates to moral code, seed, core values, forgetfulness, permissions or
  lifecycle. These are absent from the typed change target vocabulary.

The transaction records before/after values, support, conflict, active day, reason
and rule version together with the review result. Invalid evidence or a later
invalid rating rolls the whole decision back. Epoch, attempt and sleep-deadline
fences apply. Evidence eligibility is structural; the engine does not independently
judge whether the model's interpretation of a story is psychologically persuasive.
That question remains part of the paired live-model evaluation.

Current personality produces qualitative tendencies in model context and shapes
sleep-interruption context. Numeric traits and type labels stay in observer state.
Curiosity pressure uses learned curiosity sensitivity with its separate current
unmet need. [Current needs](m2-drives.md) now provide separate pressure for all six drives.
Broader social appraisals and live action-selection effects remain unvalidated.

## Self-image

A self-image is a bounded, authored account with confidence, support, conflict and
revision history. It is not an independent observation or authority. A proposal
containing only self-image can use one eligible encounter and cannot move traits;
the stronger threshold applies whenever trait deltas are present. Self-image
proposals also consume their supporting set once.

The `self` TUI command uses `GET /v1/replicants/{id}/self`. Scoped observers and
operators receive up to 32 accounts, newest first. Reads never create events or
reinforce memory. Model context receives only the newest account, only while its
sources remain eligible; no fallback to an older self-description bypasses fading.
Revocation removes restricted accounts from normal inspection and context. An
already accepted aggregate trait change is not retroactively undone when its
source later fades or is revoked.

`status.development` exposes current values and their last changed active days.
The seed remains separately auditable and unchanged. Tests cover restart, seed and
core-value preservation, qualitative context changes, single/duplicate/unknown
sources, short intervals, excessive deltas, consumed sets, daily coordinate limits,
self-image without trait mutation, scope denial and revocation. Broader episode
types, richer conflicting evidence, open-ended self-reflection and learned tastes
remain future work.
