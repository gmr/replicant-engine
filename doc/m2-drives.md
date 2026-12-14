# Current needs and drive pressure

`status.drives` exposes all six drives as separate learned sensitivity, current
unmet need and pressure. Pressure is sensitivity multiplied by unmet need. Model
context receives only `low`, `present` or `strong` for each drive; numeric weights
and seed type remain hidden. This completes the initial deterministic current-need
reducer, not validation of its psychological assumptions or live-model choices.

Run `cargo run --locked --example drives` or `just acceptance`. The
[retained report](probes/m2-drives.json) demonstrates ignoring one message,
answering another, twelve active hours, a day paused and restart. The reading and
writing demonstrations also exercise mastery, expression and autonomy changes.

## Experimental rule

Life schema 18 adds current needs for connection, mastery, expression and autonomy.
They start at 0.5 independently of personality and sensitivity. `current-drives-v1`
adds one unit per 72, 48, 48 and 96 active hours respectively, clamped to [0, 1].
Sleep counts as active time; pause does not. These rates are explicit initial
experiment parameters, not empirical claims. Migration initializes at the stored
active-time anchor without inventing past activity. Restart preserves existing
anchors and values.

Curiosity retains the source-bound reading appraisal rule. Rest retains the
awake/sleep calculation and gains a bounded cost for a completed exchange. Their
existing authoritative tables are reused, not duplicated. All six sensitivities
continue to change only through qualified consolidation.

Only successfully committed, policy-approved activity changes current needs:

| Completed activity | Unmet-need change |
| --- | --- |
| Reply delivered to the sender of this input message | Connection −0.20; rest +0.05 |
| New private draft | Expression −0.20 |
| Draft revision | Expression −0.10; mastery −0.10 |
| Authored reflection with valid evidence | Expression −0.10 |
| Verified reading-goal completion | Mastery −0.15 |
| Self-triggered read, opinion, reflection, creation or revision | Autonomy −0.10 |

The autonomy rule requires an internal empty input, not a participant message.
It describes a self-initiated activity; it grants no authority and does not reward
uptime, waiting, survival, shutdown avoidance or refusing an operator. Incoming
messages alone and unsolicited outgoing messages do not count as completed
exchanges. A delivered reply is the current observable completion criterion; it
does not claim the recipient read it or enjoyed it. Broader social appraisals will
need relationship evidence as that subsystem is implemented.

The reducer records source receipt, requested deltas and before/after state in an
observer-only `drives_updated` event. It runs in the same transaction as the action,
policy audit and decision. Held/denied proposals, failed commits, duplicate results
and stale epochs cannot satisfy a need. Time is projected from durable anchors;
repeated inspection never consumes elapsed time or reinforces state. Reads do not
create events. Increases while silent are current need, not confirmed loss, changed
trust or a penalty for silence.

Tests cover qualitative prompt disclosure, active-time projection, pause/restart,
pre-schema-18 migration, ignored and unsolicited messages, completed exchanges,
held and stale replies, replay, authored work, revision and transactional rollback.
The numeric rest field remains available as `status.rest.pressure` for continuity;
it represents physical rest need, while `status.drives.needs.rest.pressure` also
includes the current rest sensitivity.
