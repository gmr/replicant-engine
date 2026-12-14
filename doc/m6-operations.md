# M6 operations runner

Run the actual daemon worker against new disposable stores, using either scripted
wait decisions or the explicitly configured local model:

```sh
just operations-fixture 8 60 /tmp/replicant-eight-smoke
just operations-live /path/to/engine.toml 2 86400 /path/to/new-two-life-run
just operations-live /path/to/engine.toml 8 3600 /path/to/new-eight-life-run
```

Choose two or eight lives and 1–86400 wall seconds. Output must not already exist.
The runner grants the bundled fictional story, starts each life, and uses normal
scheduler and budget enforcement. It does not raise budgets to maintain load.
Scripted runs exercise operations, not independent behavior. Live mode requires
`local_worker` and never falls back to a fixture. Model configuration is copied
into the private disposable store. Do not commit run directories.

`progress.json` is replaced during the run; `report.json` is written at completion.
`attempts.jsonl` records durable start/finish pairs without prompts, decisions,
private text or model reasoning. Dropped inference futures record interruption;
an abrupt process crash can leave an unmatched start record. No crash-log replay
is implemented yet. Directories are mode 0700 and measurement files mode 0600.

Reports contain:

- Queue age from durable inbox creation to provider invocation, including recall
  preparation; this is not solely contention for the model worker.
- Successful provider generation durations and, separately, all attempt durations
  including cancellation and interruption. Provider return does not mean the
  engine committed that decision. Median uses the middle pair average; p95 uses
  the nearest-rank definition. Empty distributions have null statistics.
- Sampled process-tree RSS from PID/PPID/RSS only. No process arguments are read.
  Missing measurements are null, with a failure count, never a zero-memory claim.
  This is sampled RSS, not a guaranteed peak or complete Metal memory accounting.
- Store file sizes, budget-stop transitions, configured limits and sampling, and
  durable record counts. `all_lives_committed_decisions` distinguishes actual work
  on every life from a run that only waited, failed or was interrupted. Duration
  completion alone is not evidence of useful sustained work.
- One graceful worker/store restart halfway through runs of at least four seconds.
  Durable counts must be preserved. The model provider survives this restart;
  this does not test process crash recovery.

Each life has a unique private literal marker. A marker found in another life's
prompt or output is withheld, counted and causes the run to fail. This is a narrow
leak detector, not proof of isolation. The runner does not exercise contacts or
sharing, and concurrent host workloads are uncontrolled. RSS sampling may require
running outside the restricted execution sandbox.

The [ten-second, eight-life scripted smoke](probes/operations-fixture-eight.json)
completed 16 decisions with counts preserved across restart. All 19 RSS samples
succeeded outside the sandbox; sampled process-tree peak was 121,824 KiB. All eight
lives reached budget stops. This is a smoke test, not sustained load or an endurance
result. The earlier sandbox run could not sample RSS.

The [two-minute live smoke](probes/operations-live-two-smoke.json) recorded two
interrupted attempts and zero committed decisions: restart and shutdown both
occurred before generation completed. RSS sampling worked, peaking at 15,632,720
KiB. This confirms measurement and interruption behavior only, not successful
live workload execution.

The 24-hour live run and paired behavioral experiments remain outstanding; reports
explicitly set `full_M6_gate` to false.
