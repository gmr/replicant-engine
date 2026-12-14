# M2 initiative: scheduled follow-ups

This is the first scheduler slice, not a completed M2 milestone. An approved
structured decision can now request a future wake and later choose silence with
no client connected. The default daemon still uses a deterministic fixture; it
replies to incoming messages and waits quietly on scheduled wakes. It does not
spontaneously propose follow-ups.

Run the disposable offline demonstration:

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
messages for them. The life schema upgrades additively from version 3 to 4;
existing lives gain no invented pending work.

## Validation and remaining work

Automated tests cover pause/restart timing, read-only inspection, duplicate
completion, coalescing, interrupted claims, stale-result rejection, invalid and
unapproved scheduling, removal, queue and budget pressure, and v3 migration. The
worker test runs without an HTTP client and ends idle after choosing silence.
First-wake tests also cover create replay, an injected insert failure rolling
back the entire creation, message-burst merging and removal before first claim.

Sleep and interruption appraisal, mood and drives, goals,
reading, private reflection, memory decay and bounded semantic recall still need
implementation. The PRD's story/opinion/follow-up demonstration and target-model
comparison remain outstanding. The deterministic scheduler is a prerequisite,
not evidence that a replicant has developed its own interests.
