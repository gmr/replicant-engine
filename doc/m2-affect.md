# Mood and current curiosity

This slice adds a deterministic reducer for appraised reading encounters. It is
part of M2, not completion of personality evolution, all drives or sleep pressure.
The reading demo still chooses scripted actions; this establishes durable state
and model-visible feelings, not measured behavioral adaptation.

## Try it

Use a fresh demo directory to see both appraisals:

```sh
just demo data/affect-demo 127.0.0.1:8082
# In another terminal:
just demo-tui data/affect-demo http://127.0.0.1:8082
```

Select the printed life ID. `status` now includes `affect`: current valence,
arousal, curiosity sensitivity, unmet need and pressure. `timeline` includes
`appraisal_applied` events with source encounter IDs, bounded proposals and before/
after snapshots. These are operator/observer views; participants cannot inspect
them. The six-decision reading/reflection flow is unchanged.

The first scripted opinion proposes valence −0.2, arousal +0.2 and curiosity need
+0.2. With Mara's reactivity 0.6, her immediate mood changes from (0.1, 0.25) to
(−0.02, 0.37), and curiosity need changes from 0.5 to 0.7. The second opinion
proposes (+0.2, −0.1, −0.25), leaving curiosity need 0.45 and pressure 0.36.
Mood has also settled slightly during the interval. Inspect the audit for the
exact before/after values instead of expecting fixed wall-clock decimals.

`just acceptance` verifies two appraisals and final curiosity need 0.45 in a
reproducible run using injected time. See the retained
[offline result](probes/m2-reading-continuity.json) and
[daemon/TUI result](probes/m2-affect-tui.json).

## Update contract

A final-page observation asks the provider for this top-level field.
Use zero for each dimension that did not change:

```json
{
  "appraisal": {
    "encounter_id": "completed-local-encounter-id",
    "valence_impulse": -0.2,
    "arousal_impulse": 0.2,
    "curiosity_delta": 0.2
  }
}
```

All three numeric values must be finite and within [−0.25, 0.25]. The encounter
must belong to this life, remain granted and have unexpired recall eligibility.
Completion means visiting the final page of a granted revision. A single-page
work completes on its only page. Returning to an already available final page through explicit navigation also
counts. Pagination unlocks pages in order. Intermediate pages and a notebook operation that reopens
the same encounter do not create completion opportunities. Each later visit
to the final page creates a new encounter, including a reread. Historical
unpaginated, full-text encounters remain eligible.

Reflections, opinions, incoming-message labels and invented tool outcomes
cannot serve as encounter evidence. Each completed encounter can be appraised
once. An omitted, rejected or policy-withheld appraisal is journaled with a
reason. An invalid appraisal rejects an ordinary autonomous decision before
its action commits. During creator chat an invalid appraisal is dropped and
audited so an independently valid action can proceed.

The versioned rule is `reading-affect-v1`:

- Initialize mood at its seeded baseline and current curiosity need at 0.5.
  That initial need is an experimental engine default, not inferred experience.
- Settle each mood coordinate using
  `baseline + (previous − baseline) × 2^(−elapsed_active_ms / half_life_ms)`.
  Add the proposed impulse multiplied by seeded reactivity, then clamp valence to
  [−1, 1] and arousal to [0, 1].
- Add the curiosity delta to current unmet need and clamp to [0, 1]. Pressure is
  the current curiosity sensitivity multiplied by that need. Sensitivity starts
  at the seed value and can change only through separate consolidation. Curiosity has
  no automatic time drift in this slice.
- Preserve personality, core values and every long-term drive sensitivity.
  A single appraisal cannot change a stable trait.

The persisted timestamp anchors the last accepted appraisal. Reads calculate
settling from that anchor without storing it, creating events, refreshing memory
or waking the life. The next appraisal settles to its commit time before adding
its impulse, so elapsed time is not applied twice. Pause freezes active time;
restart preserves both the anchor and the set of consumed encounters.

The life transaction contains state, consumed source, audit, decision and any
scheduled effect. Epoch and attempt checks precede the update. A failed audit or
source insert rolls everything back. Source revocation fences in-flight updates
and prevents future appraisals; it does not retroactively undo a past mood change
or erase its authorized audit. Aggregate mood contains no source text.

## Context and remaining work

Waking decisions and creator chat share `felt_state`, with qualitative
valence (unpleasant/neutral/pleasant), arousal (settled/moderate/activated) and
curiosity (low/present/strong). Thresholds are ±0.1 for valence, 0.33/0.66 for
arousal and 0.25/0.5 for curiosity pressure. It excludes numeric traits, seed
weights, baselines, reactivity and raw appraisal audits. Existing prompt budgets
still apply. The scripted demo does not yet alter its choices in response to
these labels.

Life schema 8 introduced `affect` and `appraisals`; the current schema is 32,
including separate learned trait state. Host schema remains 2. Migration
initializes baseline state without inventing appraisals or replaying historical
encounters. The current policy revision is `m4-policy-v5`.

Tests cover half-life recovery, paused time, restart, read-only observation,
replay, clamping, nonfinite/out-of-range proposals, foreign/revoked evidence,
stale lifecycle results, migration and injected transaction failure. Stable
personality and curiosity sensitivity are checked unchanged by ordinary appraisals.
Later slices add qualified consolidation, sleep pressure and interruption context.
[Current needs](m2-drives.md) now cover all six drives. Broader evidence and
live-model behavioral comparisons remain incomplete.


The later [development slice](m3-development.md) adds qualified consolidation of
stable traits and drive sensitivities. Ordinary reading appraisals still preserve
those values. The original demonstration above predates learned traits and retains
its measured results; the current pressure calculation uses learned sensitivity.
