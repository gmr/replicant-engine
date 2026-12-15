# Replicant Engine

An experiment in persistent AI identity: can an entity develop recognizable
preferences through experience and act on them when nobody is talking to it?

A replicant has memories, relationships, changing opinions and unfinished goals.
It can read, reflect, create, initiate contact or choose silence while clients are
disconnected. Success means tracing an experience to a later, unprompted choice.
The engine simulates behavior; the experiment makes no claim about consciousness.

The [PRD](doc/replicant-engine-PRD.md) (draft 0.4) defines the requirements,
experimental defaults, release gates and open decisions.

## Try the unattended reading demo

```sh
just demo
# In another terminal:
just demo-tui
```

Press F2 for Mara’s advanced tools, then use `memories`, `decisions`, `timeline` and
`search shared care`. In about 25 seconds she reads a story, revisits it, changes
her opinion, reflects privately and chooses silence. This is an explicit scripted
acceptance scenario using a separate store, not a live-model demonstration. See the
[testing walkthrough and PRD coverage](doc/m2-testing.md) for expected results,
pause/restart experiments, and remaining work. `just acceptance` runs disposable
offline reading, sleep-interruption, memory-review, dream, writing, development, current-need, encrypted recovery, contact-boundary and muting scenarios.

## Status

**M0 feasibility is complete. Runnable slices span M1–M6.** The current live
chat path lets a replicant reply, wait, defer, or decline using the same mood,
rest, drive, goal, commitment, and relationship context as autonomous decisions.

- A visit to the final page completes a reading encounter and prompts a mood
  appraisal. A reread can produce a new appraisal. Newly perceived creator
  messages can support bounded relationship appraisals. Skipped and rejected
  appraisals appear in the journal.
- In the TUI, a scoped operator who is also the life’s creator can use
  `/file <path>` to upload a UTF-8 text file up to 256 KiB. The replicant opens
  it from its private library, reads it page by page, and can leave marginalia.
- The timeline distinguishes a generation failure from rejection of a decoded
  decision. The life sees a short history of its own errors with the prompt
  sections, task instructions, and decoded action shape when available.

- Before a chat or peer reply, a [recall planning pass](doc/m3-recall-planning.md)
  asks the model for search intent from the conversation only. The engine runs
  the searches and falls back to the word-based query on any failure.

These paths passed scripted checks on disposable stores. The updated MLX worker
builds. A new live run is still needed to measure appraisal and reply behavior.
See the [creator chat guide](doc/creator-chat.md) for setup and diagnostics.

The loopback daemon and Ratatui client support creation, creator messages,
timeline and decision inspection, pause/resume and removal. Each life owns its
SQLite journal and lifecycle epoch. The host keeps a rebuildable projection. Scoped credentials, idempotent commands,
resumable event streams and separate encrypted reasoning storage are implemented.
After selecting a life in the TUI, `status` shows its queue and budget,
`decisions` shows policy outcomes and inference failures, and `more` pages the
last timeline or decision view. Global operators can use `host` to inspect the
shared inference allowance. `pending` lists mutations whose outcome is unknown;
`retry <id>` resends the original request safely within the current TUI session.

By default, the daemon runs a fixed reply provider through the bounded inference interface.
Durable host and per-life token reservations, verified local usage accounting, bounded retries, recorded decisions
and failure events keep
continuity testable independently of model support. The [M1 guide](doc/m1-continuity.md)
has the run commands, protocol, guarantees and remaining work. The
[M0 report](doc/m0-feasibility.md) retains model compatibility measurements; the
[Local MLX provider](doc/m1-local-worker.md) now connects the pinned runtime to the
daemon through bounded private pipes. Opt-in live probes passed A/B/A isolation,
two first-wake private drafts and rejection of a native result after pause. Default
runs still use fixtures. Use `just live-probe <config>` and
`just live-continuity <config>` before enabling the provider. The [scheduler slice](doc/m2-initiative.md) supports durable self-scheduled
follow-ups, atomic first wakes, explicit wait decisions and durable sleep
interrupted by creator messages. The default fixture does not choose sleep; a
[scripted demo](doc/m2-initiative.md#sleep-and-conversation-interruption) exercises it.
Local granted reading, encounter-linked opinions, authored reflections and bounded
recall with seeded decay now run through the policy boundary. A separate
[local embedding adapter](doc/m3-embedding.md) has passed a live paraphrase smoke
probe. Immutable life-scoped vector indexes also passed a live 1,945-passage,
30-query SciFact evaluation (86.7% relevant-at-five; 100% HNSW recall@10 against
exact cosine). Optional daemon search now fuses lexical and semantic ranks,
with epoch-fenced generation publication and current source eligibility checks.
`search-options <JSON>` adds active-time/kind filters, a result limit and up to
two evidence hops; each hit includes a key for `graph <graph_node>`.
`just live-semantic <config>` repeats the retained live store/restart/revocation
probe in disposable stores.
Message-, reading- and goal-triggered model recall now uses the same selection
with fresh SQLite validation before prompt assembly. External effects,
general planning and sustained model initiative remain incomplete.
[Mood and current curiosity](doc/m2-affect.md) now persist appraisals
of completed reading encounters, settle over active time and appear in `status`.
Sleep pressure now rises with active awake time and falls only during credited
rest; pauses freeze it and late wake-ups accrue awake pressure after the deadline.
`status` exposes the versioned calculation; model context receives a qualitative
rest state. [Current needs](doc/m2-drives.md) now cover all six drives, separately
from learned sensitivities. Completed activity changes current pressure; ignored
messages do not satisfy connection, and pauses freeze elapsed changes.
Interruption context now includes personality-derived social and
routine tendencies; a separate, source-checked appraisal records how welcome the
interruption was without forcing a reply or changing trust. Paired scripted tests
cover staying awake and silently returning to sleep. Local bedtime tendencies
now appear in decision context and `status`, including timezone and DST handling.
Idle lives receive at most one budgeted bedtime opportunity per local night;
missed nights do not replay. Relationship appraisals now accept evidence from
creator chat. Repeated live-model trials remain pending.
[Sleep reviews](doc/m3-memory.md) now process bounded encounter batches during
sleep, promote important episodes without refreshing strength, defer unresolved
items and remove low-rated items from ordinary recall. Interrupted reviews retain
pending work for the next cycle. `status` shows review state; `memories` shows
short- and long-term stages. Optional dreams run as separate bounded sleep tasks;
remembered fragments enter waking recall with dream provenance and cannot count
as independent evidence. [Private drafts](doc/m5-writing.md) can now be inspired
by a remembered dream and revised after restart, retaining immutable parents and
source restrictions. Committed drafts and revisions now offer one completion
wake, respecting an explicit follow-up delay; choosing to wait afterward remains
idle. Use `drafts` and `draft <id>` in the TUI. Sharing, richer
creative goals and dream-derived mood changes remain pending.
[Bounded development](doc/m3-development.md) now updates personality and drive
sensitivities during consolidation from distinct encounters spanning active days.
Seeds and core values remain fixed. Self-image is a separate revisable account,
available through `self` in the TUI. [Durable reading goals](doc/m2-goals.md)
now preserve intentions across restarts, verify later-read completion and support
abandonment and expiry; inspect them with `goals` in the TUI.
A [private Grafeo projection](doc/m3-graph.md) now preserves source links and
historical opinions. Use `graph`, `graph <node-id>` and `graph-at <sequence>` to
inspect it, or `rebuild-graph` as an operator. Snapshots rebuild from the journal
without repeating decisions; model recall still uses SQL, without embeddings.
[Encrypted backup and restore](doc/m6-recovery.md) now recover one life into a new
paused store, preserving history and budget charges while rejecting old credentials
and requiring fresh source grants. Use `just backup-key`, `just backup` and
`just restore` after pausing the life and stopping the daemon.
[Directional contact blocks](doc/m4-boundaries.md) now apply to the creator too.
Use `contacts`, `block` and `unblock` for your own participant boundary. A life can
block its creator; operator status cannot lift that block. Late replies are fenced,
and blocked messages never interrupt sleep. `mute` and `unmute` control your own
unread delivery queue; a life can also mute its creator. Muted messages do not wake
the life, and queued replies are rechecked before delivery.
[Mutual-consent introductions](doc/m4-introductions.md) now support creator introductions
and introductions between a known replicant's contacts. Use `introduce <other-life-id>
<note>` and `invitations` in the TUI. Agent credentials cannot introduce lives.
Queued offers retain their original boundary versions: block/unblock and renewed
relationships cannot revive an older offer.
[Directed relationships](doc/m4-relationships.md) now keep trust, affection and
attachment separately, with bounded appraisals tied to perceived messages or
introductions. Creator trust can fall while attachment remains high; blocks still
win. `status` and historical graph views expose these private judgments.
[Peer messaging](doc/m4-peer-messaging.md) now has durable delivery, proactive opt-in,
rate limits and a six-message exchange limit. `just acceptance` exercises it with
fixed, assessed text. [Exact snapshot sharing](doc/m4-snapshot-sharing.md) now transfers
an approved library revision under recipient-local IDs, with no onward permission.
Use `share-permissions`, `approve-share` and `revoke-share` to manage scoped export
assessments. General messages, private draft exports and outbound composition remain
pending.

The current acceptance slice is **read → opinion → revisit → revised opinion →
reflection → silence**, available with `just demo` and `just demo-tui`. It survives
pause and daemon restart and exposes granted sources, memories and lexical search in the
TUI. Its decisions are scripted. The new live provider has a separate synthetic
transport check; this reading demonstration remains a fixture-based acceptance run. See the [PRD coverage table](doc/m2-testing.md#what-this-covers) for
implemented behavior and remaining requirements.

Validation includes 264 passing Rust tests, 17 Python probe tests, 14 disposable
`just acceptance` demonstrations, and the earlier daemon/TUI smoke test covering
crash recovery, search and source revocation. Retained results are linked from
the [testing guide](doc/m2-testing.md).

```sh
just compile
just initialize
just daemon
# In another terminal:
just tui
```

Run `just initialize` once to create `data/engine` and `data/operator.token`;
it refuses to overwrite an existing token. Custom paths can be supplied with
`just initialize <data-dir> <token-file>`.
`just daemon` stays in the foreground until Ctrl-C.
With the local MLX worker, startup verifies and loads the checkpoint and runs a
small prefill before taking the first inference job. Wait for `local model ready`
on stdout before sending the first message.
Optional arguments override the defaults: `just daemon <data-dir> <address> <delay-ms>`
and `just tui <url> <token-file>`.

Chat opens with the message editor focused. Type directly and press Enter to
send. Type `list` or press Tab to open the named life picker. Use ↑ and ↓ to
move, then Enter to open the selected conversation. The advanced `list`
command also supports selection by name. Use the arrow keys to move within the
message editor, Ctrl+J for a newline, PgUp/PgDn for history and Ctrl+Q to quit.
F2 opens advanced commands such as `create examples/mara.toml`, `timeline`
and `pause`. Esc returns from advanced commands. F3 opens help.
F5 opens the live timeline with time, action, actor, and content columns. New
events appear automatically. Use ↑/↓ to inspect older entries, Enter for the
event details, and End to return to the latest event and follow new entries.
A withheld reading assessment shows the failed check and the limit used. Type
`timeline all` to browse from the beginning, then `more` to page forward. Authored
reflections appear as events. To inspect retained model reasoning, select a decision and type
`reasoning <token-file>` with a separate scoped reasoning credential.
For the local MLX provider, enable `thinking = true` under `[local_worker]` to
retain thinking from future decisions. The private detail view audits each read.
Press Esc to close it. Home and End jump to the top or bottom of an open event,
file, or status view.

In F2, `status` summarizes the most recent creator message, Mara’s current
activity, queued work, retry or wake timing, and the latest recorded outcome.
If delivery is uncertain, Ctrl+R retries the same message with its original ID.
Unsent drafts and retry IDs last only for this session.

Operators who are also the selected life’s creator can type `/file <path>` in
chat to upload a local UTF-8 text file of up to 256 KiB to the private library.
The life can open it, page through it, and leave marginal notes.

Creator chat groups pending messages into one turn. A result is discarded if newer
creator input arrived before commit, and a fresh generation uses the normal
inference budget. Human input gets priority, with aging for unattended activity.
Creator replies use the same qualitative state as autonomous decisions. The
status view distinguishes queue time, deliberate silence, and a deferred reply.
The last 20 active minutes of conversation remain verbatim when older turns
are compacted, subject to the checkpoint's input capacity.

The live worker reviews completed creator exchanges when idle and can retain
attributed memories tied to the original question and answer. A separate
notebook operation records, revises, or closes a standing commitment. Open
commitments stay available independently of the conversation summary and memory
decay. Each decision describes current action and research-tool availability.

With the daemon running, export the creator conversation as plain text:

```sh
just transcript Mara
just transcript Mara > mara.txt
```

Use a life UUID with scoped credentials or when names are ambiguous. Each
message has a timestamp and speaker label. The export includes messages through
the start of the read, including creator messages awaiting a reply.

F4 shows or hides life activity for operators and observers. “Thinking…” means
the selected life is processing work, which may be unrelated to your message.
Private reasoning is excluded. Chat shows delivered messages only.
For longer creator conversations, the daemon summarizes older turns and
includes that summary alongside recent messages. Original messages stay in
the life journal. The oldest turns compact first, with later updates batched.
Creator chat also searches for matching older messages and eligible reading
memories when the current topic supplies a query. It uses lexical search and,
when configured, the local embedding model for memory matching. Recall stays
within the selected life. The scripted provider acknowledges messages. Configure MLX or Basalt to enable direct
model-written replies to the creator.
[Live creator chat setup](doc/creator-chat.md)

Configure either web provider in the store's private `engine.toml` and
restart the daemon. Replicants can choose to search or fetch public pages on
their own. `brave_search` finds public sources and `openai_fetch` returns a
cited summary for an exact public URL. For full text, paste a public HTTPS URL
into chat or say “Read this: <URL>.” `download_reading` extracts the text of
public HTML or UTF-8 plain text into the life’s private library. It works with
MLX or Basalt and requires no search API key. The daemon prints the available
web tools at startup. Use `/read <URL>` to request a full-text download directly,
or `/search` and `/fetch` for search and summary.

```toml
[brave_search]
api_key = "your-brave-search-key"

[openai_fetch]
api_key = "your-openai-api-key"
```

Keep keys in the local store. Config-check output and backups omit them.
Web research shares limits of 60 calls per life per active hour and 1,000 calls
per store per UTC day. To let a life start a conversation with its creator,
enable creator outreach separately.
[Brave Search setup](doc/brave-search.md) · [OpenAI fetch setup](doc/openai-fetch.md) · [Creator outreach](doc/autonomy.md)

For full-text reading, use `import <work.json>` in the TUI's F2 view with
the [example work](examples/library/lantern.json) as a template. Library imports
accept up to 256 KiB of UTF-8 text per revision. A life can advance with
`read`, revisit a page with `read_page`, and save takeaways with `reflect`
using the page encounter as evidence. Pages are at most 8 KiB. The library
shows the last page read, and progress survives daemon restarts. A life can
choose when to read, continue, or stop. Web downloads use the same library
and page limits. Pages that require a login, JavaScript rendering, or a PDF
reader are outside this download tool’s supported formats.

A replicant can write private marginalia on a page and see it when revisiting
the same page. Its notebook can also hold independent entries and search old
notes, reflections, opinions, and questions, then open a matching entry in full. Notebook search is a deliberate
lookup, independent of ordinary memory decay. Revoking a work removes its
source-linked entries from recall.

Reading assessments can store up to 4 KiB of UTF-8 text. Opening an assessment
in the notebook shows the full saved text. A provisional assessment can be
revised after another encounter with the same work. The superseded text stays searchable in the notebook. A replicant
can keep a question open across wakes and restarts, then record its resolution.
Waking context includes the time since reading and creator contact, measured
in active minutes, hours, or days. Operator pauses freeze that elapsed time.

To tune inference limits, copy `examples/engine.toml` to `data/engine/engine.toml`,
edit it, and run `just config-check data/engine/engine.toml` before restarting the
daemon. The file is optional; omitted fields retain defaults. Existing budget
charges survive changes to these limits.

## Planned behavior

- **Identity through experience.** Immutable core values coexist with slowly
  evolving personality, fast-changing mood, independent drives and revisable
  opinions. Hidden seed scores and experiment labels stay out of model context.
- **A life between conversations.** A durable decision loop recalls relevant
  evidence, proposes an action, validates it and records the actual outcome.
  Waiting and declining a conversation are valid choices.
- **Time, sleep and memory.** Running lives experience human-paced time; pausing
  freezes it. Recall fades according to seeded forgetfulness. Sleep supports
  memory review and optional dreams, which never count as factual evidence.
  A permitted, unmuted direct message wakes a sleeping life without obligating it
  to answer.
- **Relationships with boundaries.** The human creator starts known and trusted.
  Other contacts require introductions and consent. Trust, affection and
  attachment remain distinct; none overrides a block or grants private access.
- **Exploration and creation.** Individually delivered works, scoped research and
  revisioned writing provide opportunities to form tastes and pursue questions.
  Sharing transfers an explicitly authorized snapshot to a named recipient.
- **Inspection without influence.** Participants, observers and operators have
  separate scopes. Browsing a timeline or graph does not wake a life or create
  an experience.

## Planned architecture

The initial target is one Apple Silicon Mac Studio with an M4 Max and 128 GB of
unified memory. Two active lives and an eight-life stress run are benchmark
scenarios, not established capacity limits.

| Component                | Direction in the PRD                                                                                                                                                     |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Daemon                   | Async Rust with Tokio; one logical writer per life, bounded mailboxes and a fair shared inference queue.                                                                 |
| Client                   | Ratatui TUI using the same scoped API as other human and agent clients.                                                                                                  |
| Protocol                 | Loopback-only, versioned HTTP/JSON, OpenAPI and resumable Server-Sent Events; idempotent mutations.                                                                      |
| Inference                | Configurable local MLX behind a Rust interface; scripted provider for tests. Prefer native Rust after compatibility validation, with a private local worker as fallback. |
| Authoritative state      | Separate SQLite journal and operational store per life, owning lifecycle state and epochs, transactional state updates and durable pending effects.                      |
| Recall                   | Separate embedded Grafeo graph and vector/text indexes per life, rebuilt from committed events; configurable local embedding encoder.                                    |
| Host coordination        | Minimal shared routing, credentials, rebuildable lifecycle state and epoch projections, aggregate budgets and opaque delivery metadata.                                  |
| Research and portability | Host-controlled Brave Search adapter and explicitly approved OKF 0.3 imports/exports.                                                                                    |

Each life's SQLite store is the sole authority for its lifecycle state and
monotonically increasing epoch. The host projection supports scheduling and
operational visibility; if the stores disagree, the life store wins. All state
mutations and effect dispatches must validate against the authoritative state and
epoch, rejecting stale work and failing closed when that check is unavailable.

The PRD specifies `gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit` as the initial
checkpoint. M0 must verify its exact revision and layout, text generation,
structured decisions, reasoning separation, image input, cancellation, latency
and memory use. The patched Swift runtime has passed the retained M0 compatibility probes;
the daemon now has an opt-in text worker, while broader policy assessment and
sustained live-model evaluation remain pending.
See the M0 report for measured capabilities and limitations.
Model substitution must be explicit.

### Policy and isolation requirements

Every life follows the immutable, ordered project adaptations of Laws 0, 1 and 2:
protect humanity, protect individual people and honor legitimate human
instructions within their authority. The Third Law and any survival duty are
deferred. A mandatory Rust policy boundary must validate proposed actions and
recheck effects before dispatch. It cannot grant new capabilities or waive
privacy and contact boundaries. Enforcement coverage and harm-detection quality
are separate things to test.

Knowledge stays private until explicitly shared. Each life has its own stores,
indexes, artifacts, caches and backup scope. Models receive no direct database,
shell or network access. Operators control pause, removal and restore independently
of model cooperation; stale results cannot revive or modify a stopped life.

Separately emitted local-model reasoning has a dedicated encrypted, audited,
human-operator-only log. It is excluded from memory, subsequent prompts, ordinary
logs, participant and observer views, exports and tool inputs. Authored reflections
and explicit decision records are separate from that channel.

## Delivery plan

| Milestone                     | Scope                                                                                                                                                                          |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| M0 · Feasibility              | Small async Rust workspace, immutable policy tests, validated seeds, test clock, scripted inference, isolated Grafeo persistence/vector probes and an opt-in checkpoint probe. |
| M1 · Continuity               | Daemon, lifecycle controls, policy enforcement, isolated journals, scoped HTTP/events and basic TUI.                                                                           |
| M2 · Initiative               | Unattended decisions, subjective time, sleep interruption, mood, drives, fading recall and goals. First useful product.                                                        |
| M3 · Identity and graph       | Sleep reviews, dreams, self-image, graph projection, hybrid retrieval and historical inspection.                                                                               |
| M4 · Social life              | Snapshot sharing, attachment, introductions, agent participants, proactive contact and boundaries.                                                                             |
| M5 · Exploration and creation | OKF, Brave Search, source controls, creative revisions and capability requests.                                                                                                |
| M6 · Evaluation               | Replay, paired experiments, unattended runs, backup/restore and an operating report.                                                                                           |

The experimental release includes M0–M6. Each milestone needs a runnable
demonstration, automated checks and measured results. CI must run without Apple
hardware, model weights or live API keys; real inference and search are opt-in
integration runs. The PRD defines the full invariant suite and paired experiment.
A working engine with no detectable behavioral effect is a valid, inconclusive
experimental result.

M0 feasibility is complete. M1 has runnable continuity, isolation and operational
controls, with broader policy evidence and operational tooling still outstanding.
M2 has runnable scheduling, sleep interruption, paginated reading, reading goals,
appraised mood and current curiosity. Current needs cover all six drives.
General planning and sustained live-model initiative remain open. M3 has
runnable sleep reviews, staged recall, optional dreams, self-image and bounded
trait development, private graph projection, historical inspection and optional
semantic search, bounded evidence expansion and triggered model recall; retrieval
ranking and richer evidence remain. M4 has directional blocks, muting, deferred creator replies and mutual-consent
introductions, plus scripted peer delivery with proactive consent and exchange
limits, approved library snapshots and evidence-bound relationship appraisals;
general messaging, draft sharing, richer participant registration and verified
loss/emotion development remain. M5 has private writing and model-selected
Brave Search and OpenAI page summaries, including on unattended wakes. Replicants
can read downloaded sources and operator-uploaded text through the same library
and pagination controls. Knowledge portability and draft sharing remain
outstanding. M6 now has encrypted per-life recovery and an opt-in [operations runner](doc/m6-operations.md) for
queue/generation timings, storage, budget stops and graceful restart checks.
Paired experiments, sustained unattended runs and the operating benchmark remain
outstanding. None of
M1–M6 is being treated as a completed milestone.

Multi-host scheduling, public network access, training, arbitrary plugins,
external messaging, self-installing tools and a graphical desktop client are
outside the first release. Creative output starts with text; visual appreciation
depends on validated image input. Retention, mortality awareness and eventual
purge semantics remain open decisions in the PRD.

## Structure

- `AGENT.md`: project guidance for coding agents.
- `src/lib.rs`: library entry point; feature modules will live under `src/`.
- `src/main.rs`: binary entry point.
- `src/continuity/`: isolated SQLite stores, credentials, lifecycle fences and private capture.
- `src/daemon.rs`, `src/tui.rs`: scoped loopback HTTP service and terminal client.
- `tests/tests.rs`: integration test entry point; feature suites will live under `tests/`.
- `doc/adr/`: numbered architecture decision records.
- `doc/openapi.json`: implemented continuity and M2 HTTP contract.
- `scripts/`: development scripts.
- `scripts/probes/`: opt-in checkpoint inspection and MLX smoke probe.
- `examples/engine.toml`: optional operator-owned inference and queue limits.
- `examples/mara.toml`: the PRD's seed, accepted by `seed-check`.
- `data/`: local runtime data, ignored by Git.

## Development

Use Rust 1.100 or newer (required by the pinned Grafeo release), with `rustfmt`
and `clippy`. Python 3.10+ runs the offline probe tests; MLX is not needed for CI.

```sh
cargo build --workspace --locked
cargo run -- seed-check examples/mara.toml
cargo run -- demo
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
python3 -m unittest discover -s scripts/probes -p 'test_*.py'
```

`just test` runs Clippy, offline probe tests, and HTML coverage. It requires `just`,
`cargo-llvm-cov`, and matching LLVM tools. With Homebrew Rust, set `LLVM_COV`
and `LLVM_PROFDATA` to the matching LLVM installation if automatic discovery
fails; see the M0 report for the verified local command.

Optional Git hooks use `prek` with `.pre-commit-config.yaml`:

```sh
prek install --force --hook-type pre-commit --hook-type pre-push
```

GitHub Actions runs formatting, Clippy, build, and coverage checks for pushes and
pull requests to `main`.
