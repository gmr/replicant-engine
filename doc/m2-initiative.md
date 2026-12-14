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

The script sends one initial input, chooses wait with a ten-second follow-up,
pauses at three active seconds, advances an hour while paused, reopens the store,
resumes and advances the remaining seven seconds. The daemon worker consumes one
wake and chooses wait without sending a message or scheduling another wake.
The [retained result](probes/m2-scheduled-wake.json) reports two decisions, one
input message, one wake and 65,536 reserved fixture byte tokens. Time is injected;
this measures durable behavior, not real-time latency or model initiative.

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

Scheduled prompts contain a `wake` object with kind and causal decision ID, not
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

First-wake creation, sleep and interruption appraisal, mood and drives, goals,
reading, private reflection, memory decay and bounded semantic recall still need
implementation. The PRD's story/opinion/follow-up demonstration and target-model
comparison remain outstanding. The deterministic scheduler is a prerequisite,
not evidence that a replicant has developed its own interests.
