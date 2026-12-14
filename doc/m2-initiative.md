# M2 initiative: scheduling, sleep and reading

M2 now has runnable slices for scheduled follow-ups, durable sleep and creator
interruption, granted reading, encounter-linked opinions, authored reflections
and fading recall. It
is not a completed milestone. An approved structured decision can request a
future wake and later choose silence with no client connected. The default
daemon uses a deterministic fixture that replies to incoming messages and waits
quietly on scheduled wakes. The separate `just demo` provider reads a story,
revisits it, revises its opinion, reflects privately and chooses silence using
scripted decisions.
See the [testing guide and PRD coverage table](m2-testing.md) for the interactive
walkthrough, retained results and remaining requirements.

Run the focused disposable offline scheduler demonstration:

```sh
cargo run --locked --offline --example scheduled-wake
```

The script creates a life without sending any message. Its first decision
chooses wait with a ten-second follow-up,
pauses at three active seconds, advances an hour while paused, reopens the store,
resumes and advances the remaining seven seconds. The daemon worker consumes one
wake and chooses wait without sending a message or scheduling another wake.
The [retained result](probes/m2-first-wake.json) reports two decisions, zero
messages, two wakes and 65,536 reserved fixture byte tokens. Time is injected;
this measures durable behavior, not real-time latency or model initiative.

## First decision

Creation persists an immediate wake in the same life transaction as identity,
creator contact and the creation journal entry. Replaying a create command does
not schedule another wake. Existing lives are not given a retroactive first wake
when reopened or upgraded. The current fixture chooses wait without a message;
this is deterministic behavior, not a personality-based choice.

If a permitted message arrives before the first wake is claimed, that delivery
transaction merges the first wake into the message's decision. Its prompt includes
both the real message and a `wake` with kind `created`. Every distinct message is
retained and an idempotent retry does not duplicate the wake. A first wake already
claimed is kept separate from subsequent messages. Later scheduled follow-ups
are never cancelled by this merge. Pause, removal and budget exhaustion work the
same way for initial and later wakes.

## Scheduling contract

`Decision.next_wake_seconds` accepts null or 1–604,800 seconds. Zero and larger
values reject the response before any effect commits. Scheduling occurs only
when policy approves the action, in the same transaction as the decision and
its outcome. Wait has no external effect and is enabled alongside the previously
assessed fixed fixture reply. Arbitrary sends still require risk evidence and
remain withheld. This slice does not add a general harm classifier.

Each life stores at most one future follow-up. Multiple proposals coalesce to
the earliest due active time; a later proposal cannot postpone it. Null does not
cancel an existing follow-up. The delay starts when the decision commits. Pause
freezes it, removal cancels it, and recovery preserves it. Running time while the
daemon is offline follows the existing active-clock recovery behavior.

When due, the worker converts the follow-up into a durable inbox item, records
one observer-only `wake` event and clears the scheduled slot atomically. Queue
capacity and both inference budgets still apply. A full queue or exhausted
budget leaves the intention intact. Once queued, the wake has the same retry,
reservation, epoch and attempt fencing as an incoming message. Recovery reuses
its receipt instead of generating another wake. Coalescing does not discard
human messages.

Scheduled prompts contain a `wake` object with kind and causal decision ID (or
creation command ID for first wakes), not
a fabricated human message. Numeric seed traits, private decision notes and
reasoning remain absent. This slice does not yet retrieve the previous decision
or relevant memories into context.

`status` exposes `next_wake_active_ms` through the existing scoped API and TUI.
Due work reports queued or its budget blockage. Merely reading status, timeline
or decisions neither enqueues a wake nor consumes inference. Observer events
record scheduling and wake execution; participant timelines contain no synthetic
messages for them. The current life schema upgrades additively to version 16;
existing lives gain no invented pending work.

[Mood and current curiosity](m2-affect.md) now accept one bounded appraisal per
completed reading encounter. State settles with active time; ordinary appraisals
preserve stable traits. Qualified consolidation can now change them separately. Observer `status` shows numeric state and model context uses qualitative
feelings.

[Reading goals](m2-goals.md) now persist source-linked intentions, validate later
encounters for completion and support abandonment, expiry and source revocation.
The TUI `goals` command inspects their lifecycle without waking the life.

## Validation and remaining work

Automated tests cover pause/restart timing, read-only inspection, duplicate
completion, coalescing, interrupted claims, stale-result rejection, invalid and
unapproved scheduling, removal, queue and budget pressure, and v3 migration. The
worker test runs without an HTTP client and ends idle after choosing silence.
First-wake tests also cover create replay, an injected insert failure rolling
back the entire creation, message-burst merging and removal before first claim.

Sleep pressure, bedtime routines, interruption appraisal, other mutable drives, general planning
and bounded semantic recall still need implementation.
Local reading, source-linked authored reflection and short-term seeded decay are
covered in the testing walkthrough.
The scripted story/opinion/follow-up demonstration is runnable through
[just demo](m2-testing.md); the target-model comparison remains outstanding.
The deterministic scheduler is a prerequisite,
not evidence that a replicant has developed its own interests.

## Sleep and conversation interruption

An approved structured action can request sleep:

```json
{"action":{"kind":"sleep","duration_seconds":28800},"note":"","next_wake_seconds":null}
```

The duration must be 1–86,399 seconds, and a sleep decision cannot also request
`next_wake_seconds`. Policy must authorize sleep, and credible imminent danger
with an available protective response prevents it. The compiled policy
introduced sleep semantics in `m2-policy-v2`; reading, opinion and reflection actions now
use `m2-policy-v6`. As with wait, general natural-language risk detection is
not implemented. The default provider never proposes sleep; use the scripted
disposable demonstration:

```sh
cargo run --locked --offline --example sleep-interruption
```

The [retained result](probes/m2-sleep-interruption.json) shows an eight-hour sleep
interrupted after two active hours: one interruption, 7,200,000 ms of credited
rest, one input and one fixed fixture reply. A restart and message replay preserve
the receipt. This tests mechanics, not a personality-based interruption reaction.

Sleep start, cycle ID, intended deadline, decision and policy audit commit in
one transaction. Starting and ending sleep advance the lifecycle epoch. While
asleep, routine work waits and no inference is claimed. Pause freezes elapsed
rest and remaining duration; resume restores the same cycle. Existing scheduled
intentions remain pending until awake. A sleep proposal that would strand a
human message accepted during inference fails without committing sleep; that
message remains eligible for its own decision.

Authorized creator delivery closes sleep in the same transaction as the message
and receipt. Only the first message in a burst closes the interval. Its prompt
includes the real message, a wake cause and the latest sleep interval; subsequent
messages remain distinct. Reads, denied deliveries and messages rejected because
of operator pause do not wake a life. This release still supports only creator
contact, so mute/block controls and other senders remain future work.

The worker closes due sleep before checking inference budgets. Waking consumes
no inference allowance; deciding what to do afterward does. This applies across
all lives even if the host allowance is exhausted. A late worker credits rest
only through the intended deadline. A message arriving after that deadline is
classified as completed sleep, not an interruption. Downtime does not invent
additional sleep cycles, reviews or dreams.

`status` now exposes a scoped `sleep` object and an `asleep` work state. The
object is null before a life has slept; otherwise it reports the latest cycle,
active-time bounds, credited rest, remaining duration and wake reason. Reads
project progress without closing a cycle or scheduling work. Until the worker
reconciles a due cycle, it can report asleep with zero remaining duration.
Sleep events are observer-only; participants see ordinary messages. Removal
closes the interval without scheduling another wake.

Tests cover interruption and burst deduplication, read-only inspection and denied deliveries,
pause/restart, late-result fencing, queue races, host-budget exhaustion across
multiple lives, duration validation, policy restrictions, removal and v4
migration. The original interruption scenario tests epoch fencing with a scripted
job. Later slices add sleep pressure, bedtime opportunities, interruption appraisal,
[bounded reviews and optional dreams](m3-memory.md). Live-model sleep behavior
remains unverified.

The [M2 testing guide](m2-testing.md) provides the complete runnable reading flow,
current source/recall limits and a PRD coverage table.


### Sleep pressure

Life schema 10 adds `rest`, a durable pressure anchor. `rest-pressure-v1`
starts new lives at zero pressure, accumulates one unit over `24 - target_hours`
active awake hours and removes one unit over `target_hours` credited sleeping
hours. Each segment is clamped to [0, 1]. This is an explicit engine heuristic,
not a physiological measurement. It does not automatically force a sleep action.

Starting and ending sleep anchor the projection in the same fenced transaction.
An interruption credits only elapsed sleep. Time after the intended deadline is
awake time even if the host has not processed the wake yet. Pause contributes no
active time. Read-only status calculates the projection without writing events;
model prompt receives only rested/tired/exhausted in felt state.
Existing stores initialize an anchor at their last recorded active time without
inventing historical pressure. Restart preserves an existing anchor.

The integration suite tests a sixteen-hour awake interval, a two-hour interrupted
sleep, a paused restart, silent return to six hours of sleep, an overdue wake and
migration from schema 9.

### Interruption appraisal

Life schema 11 adds a bounded interruption context
only for the message which actually woke the life. It contains credited rest,
remaining intended sleep, qualitative current rest and mood, and social/routine
pull derived from personality coordinates. Numeric traits and type codes remain
private. Current personality starts from the seed and can now change through
[evidence-bound consolidation](m3-development.md). Relationship inputs remain
unimplemented.

The provider may attach `interruption: {cycle_id, welcome}` to its decision,
where welcome is finite and within [-1, 1]. The engine verifies that the current
input interrupted exactly that cycle and stores at most one appraisal per cycle,
atomically with the accepted action. The observer-only `interruption_appraised`
event records the provider rating and commit-time context separately from the
human message. It does not change trust or stable traits. Failed validation rolls
back the audit and action; ordinary later messages cannot reuse the cycle.

A paired integration test holds sender, message, sleep duration, mood and rest
constant, varies personality coordinates, and verifies different context inputs.
Scripted proposals exercise staying awake and silently returning to sleep, replay
and restart. These tests verify plumbing and choice availability, not autonomous
behavior or the full A24 live-model acceptance gate. General conversational output
still requires the unimplemented general harm assessment path.


### Local bedtime tendencies

Prompt `visible-event-v9` and status include `daily_routine`: local wall time with
UTC offset, the configured IANA timezone, preferred bedtime, target duration and
a qualitative tendency. `local-bedtime-v1` marks the hour before bedtime as
approaching bedtime, the local clock window from bedtime through target hours as
the usual rest window, and other times as outside that window. This is context
for choosing, not a forced sleep schedule or a claim that rest occurred.

UTC-to-local conversion handles midnight and DST directly. A skipped local time
creates no fictional sleep, and a repeated hour creates no duplicate action.
Actual rest remains measured with active elapsed time. The model can wait or
continue a project during the usual rest window. Schema 12 adds a durable
local-date high-water mark for bedtime opportunities.
While awake, the scheduler offers one budgeted decision during the first hour
following the preferred bedtime. If input is already pending, it coalesces the
opportunity with that work without replacing its trigger or future intention.
An idle life receives a `bedtime` wake. Sleeping and paused lives receive none.
A late host does not replay missed windows. The date high-water mark prevents
repeated DST hours, backwards clock corrections and restarts from duplicating an
offer. An exhausted budget can defer or miss the opportunity, never bypass limits.
Tests cover window boundaries, the spring gap, the autumn repeated hour, unchanged
observer sequence, prompt parity and waiting without starting a sleep cycle.
Additional tests cover idle opportunities, paused weeks, restart, resource
reservations, repeated DST bedtimes and backwards clock correction.
