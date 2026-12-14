# Durable reading goals

This M2 slice lets a life keep a private intention to reread a granted work,
complete it with a later encounter, or abandon it. It does not implement general
planning, creative projects or live-model initiative. Goals confer no permission
and never bypass policy, grants, lifecycle controls or inference budgets.

## Try it

Use a fresh directory to see creation and completion:

```sh
just demo data/goals-demo 127.0.0.1:8082
# In another terminal:
just demo-tui data/goals-demo http://127.0.0.1:8082
```

Select the printed life ID and enter `goals`. With its first opinion, Mara creates
one active goal: reconsider the ending through another read. The existing
follow-up wakes her ten active seconds later. After the actual reread, her second
opinion completes that goal and records the new encounter ID. She then reflects
and chooses silence. Decisions and prose remain scripted.

Try `pause` after the first opinion, stop the daemon, restart it, then `resume`.
The goal and remaining wake delay survive. `timeline` shows `goal_created` and
`goal_closed`; `goals` shows the latest 32 records. Completed goals stay in the
observer history but leave ordinary model context. Revoking the source closes an
active goal and removes its pending wake. Historical records remain inspectable.

`just acceptance` checks the same six-decision sequence with one completed goal,
two appraisals, two opinions and one reflection. Retained evidence:
[offline run](probes/m2-reading-continuity.json) and
[daemon/TUI run](probes/m2-goals-tui.json).

## Decision contract

A decision can include one optional `goal` change alongside its action. Earlier
output without this field remains valid. For example:

```json
{
  "goal": {
    "kind": "set_reading",
    "encounter_id": "completed-encounter-id",
    "intention": "Reread the ending and reconsider my first impression.",
    "expires_after_seconds": 3600
  }
}
```

The engine assigns the decision receipt as the goal ID. The source must be a real,
currently granted encounter in this life with eligible recall strength. Intention
text is nonempty and at most 512 UTF-8 bytes. Expiry is 1–604,800 active seconds.
There can be at most eight active goals and one active reading goal per work.
Duplicate completion of the creation decision returns without creating another
record; another decision proposing an equivalent active goal conflicts.

Completion uses `{"kind":"complete","goal_id":"...","encounter_id":"..."}`.
Rust checks that the new encounter belongs to the same life, work and revision,
remains granted and recalled, and occurred after goal creation. A valid encounter
that predates the goal cannot satisfy it. Model claims, opinions, reflections and
dreams do not count as completed reads. The goal verifies the concrete rereading
step, not the truth or quality of a claimed insight.

Abandonment uses `{"kind":"abandon","goal_id":"...","reason":"..."}`.
The reason is nonempty and at most 512 bytes. Only an active local goal can close.
Completed, abandoned, expired and revoked records are terminal; a later intention
requires a new goal. Abandoning or completing a goal cancels its outstanding wake,
but a decision can independently request a new follow-up.

## Time, visibility and recovery

Creation does not itself schedule inference. A decision's `next_wake_seconds`
retains the existing coalesced scheduler behavior. A wake caused by the goal's
creation decision belongs to that goal. Expiry, completion, abandonment or source
revocation cancel its queued or in-flight internal input as well as its pending
wake. A late provider result is fenced before committing an effect.

Goals expire at their active-time limit or when their original source is no
longer recall-eligible. They cannot keep a forgotten source alive. Pause freezes
both clocks. Housekeeping persists closures even when budgets prevent inference;
expiry does not consume tokens or invent a personal experience of rejection.
A budget delay is not a successful read, completion or abandonment.

`GET /v1/replicants/{id}/goals` is read-only and restricted to scoped observers and
operators. Participants cannot inspect goals or their timeline events. The API
returns effective `status` and `persisted_status`; these may differ if a source
has expired since the last scheduler pass. Such a view does not persist a closure,
append an event or wake the life. `closed_active_ms` remains null until closure is
committed. The event journal provides older history beyond the latest 32 goals.

Provider context `visible-event-v6` includes at most eight active, eligible goals.
Closed/revoked/expired goals and raw decision notes are excluded. The overall
provider context budget still applies. Current goals do not reinforce source
memories. All goal mutations, action effects, appraisals, audits and follow-ups
share the authoritative life transaction and epoch/attempt checks. Invalid goal
changes roll back the allowed decision; policy-denied actions cannot mutate goals.

Life schema 9 adds the `goals` table and active-work uniqueness constraint. Existing
stores gain no invented goals or wakes. Policy revision is `m2-policy-v6`.
Tests cover pause/restart, replay, fresh completion evidence, abandonment, expiry,
budget exhaustion, in-flight fencing, scope, revocation, capacity, invalid bounds,
migration and rollback after an injected audit failure. Broader goals and richer
planning remain open PRD work.
