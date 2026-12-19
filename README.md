# Replicant Engine

An experiment in persistent AI identity: can an entity develop recognizable
preferences through experience and act on them when nobody is talking to it?

A replicant has memories, relationships, changing opinions and unfinished goals.
It can read, reflect, create, initiate contact or choose silence while clients are
disconnected. Success means tracing an experience to a later, unprompted choice.
The engine simulates behavior; the experiment makes no claim about consciousness.

The [PRD](doc/replicant-engine-PRD.md) (draft 0.4) defines the requirements,
experimental defaults, release gates and open decisions.

## Features

- **Live creator chat.** A replicant can reply, wait, defer or decline. It uses
  the same mood, rest, drive, goal, commitment and relationship context as its
  autonomous decisions. See the [creator chat guide](doc/creator-chat.md).
- **Self-directed activity.** An awake life gets turns of its own. It can start
  and finish projects, follow public feeds, message its creator first, and ask
  for a tool that it does not have. See [autonomous activity](doc/autonomy.md).
- **Reading and opinions.** A life reads granted works page by page, forms and
  revises opinions, writes marginalia and authored reflections, and keeps a
  searchable notebook. See [goals](doc/m2-goals.md) and [memory](doc/m3-memory.md).
- **Time, sleep and memory.** Active time stops when a life is paused. Sleep runs
  bounded memory reviews and optional dreams. Sleep is the life's choice:
  tiredness does not block an action. Recall fades according to seeded
  forgetfulness. See [initiative](doc/m2-initiative.md).
- **Mood, drives and development.** Appraisals change [mood](doc/m2-affect.md);
  [six drives](doc/m2-drives.md) change with activity;
  [bounded development](doc/m3-development.md) changes personality during sleep.
- **Recall.** Lexical and optional [semantic search](doc/m3-embedding.md), a
  [recall planning pass](doc/m3-recall-planning.md) before replies, and a
  private [graph projection](doc/m3-graph.md) with historical views.
- **Relationships and boundaries.** [Directed relationships](doc/m4-relationships.md),
  [blocks and muting](doc/m4-boundaries.md),
  [mutual-consent introductions](doc/m4-introductions.md),
  [peer messaging](doc/m4-peer-messaging.md) and
  [snapshot sharing](doc/m4-snapshot-sharing.md).
- **Research and writing.** Optional [Brave Search](doc/brave-search.md) and
  [OpenAI page summaries](doc/openai-fetch.md), public page downloads, and
  [private drafts](doc/m5-writing.md) that a life can show its creator.
- **Operations.** Scoped credentials, idempotent commands, resumable event
  streams, token budgets, [encrypted backup and restore](doc/m6-recovery.md) and
  an [operations runner](doc/m6-operations.md).
- **Inference.** A scripted provider by default, or a
  [local MLX worker](doc/m1-local-worker.md), a [Basalt](doc/basalt.md) server or an
  [Ollama](doc/ollama.md) server.

## Try the unattended reading demo

```sh
just demo
# In another terminal:
just demo-tui
```

Press F2 for Mara’s advanced tools, then use `memories`, `decisions`, `timeline` and
`search shared care`. In about 25 seconds she reads a story, revisits it, changes
her opinion, reflects privately and chooses silence. This scripted scenario uses a
separate store and no live model. The [testing walkthrough](doc/m2-testing.md) gives
the expected results and pause and restart experiments. `just acceptance` runs the
offline reading, sleep, memory-review, dream, writing, development, drive, recovery,
boundary and muting scenarios on disposable stores.

## Run the engine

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
`just daemon` stays in the foreground until Ctrl-C, which interrupts the current
operation. To let that operation finish first, run `just shutdown` in another
terminal. The daemon then starts nothing new and refuses changes, such as new
messages, until it exits. Scheduled wakes wait for the next start. The terminal
client has the same command, `shutdown`.
`just daemon-verbose` also prints one line per step on stdout: claims with the
incoming message, recall plans, inference results with latency and tokens,
committed decisions, and failure codes with the raw model output.
With the local MLX worker, startup verifies and loads the checkpoint and runs a
small prefill before taking the first inference job. Wait for `local model ready`
on stdout before sending the first message. The worker has its own copy of the
instructions for the model. After an update that changes
`scripts/probes/swift-mlx`, stop the daemon and run `just mlx-worker`.
Optional arguments override the defaults: `just daemon <data-dir> <address> <delay-ms>`
and `just tui <url> <token-file>`.

Chat opens with the message editor focused. Type directly and press Enter to
send. Type `list` or press Tab to open the named life picker. Use ↑ and ↓ to
move, then Enter to open the selected conversation. The advanced `list`
command also supports selection by name. Use the arrow keys to move within the
message editor, Ctrl+J for a newline, PgUp/PgDn for history, End for the newest
message when the editor is empty, and Ctrl+Q to quit.
F2 opens advanced commands such as `create examples/mara.toml`, `timeline`
and `pause`. Esc returns from advanced commands. F3 opens help.
You can also run these commands from chat with a slash, for example `/status`,
`/refresh` or `/shutdown`. The result opens in the F2 view. `/remove` waits there
for a second Enter. A mistyped command stays in the message box and is not sent.
`/clear` empties the chat screen, also for later sessions. The life keeps its
memory of the conversation, and `/history` shows it on the screen again.
In chat, `/search` is a web search; use `search` in F2 to search memories.

A life can act on its own in ways that you see in chat or in the timeline:

- **Drafts.** Drafts are private, but a life can show you one. The title and
  exact text arrive as a chat message, and you can answer in chat.
- **Self-image.** `/self` shows how a life describes itself, newest first. A
  self-image comes from a sleep review.
- **Feeds.** A life can follow up to 20 public RSS and Atom feeds. The daemon
  checks each feed about every hour, and the life gets a turn when a feed has
  something new. This needs MLX, Basalt or Ollama. The timeline shows what it
  follows.
- **Tool requests.** A life can ask for an ability that it does not have.
  `/status` shows when a request waits. `/requests` lists them, and
  `/approve <id> <note>` or `/decline <id> <note>` answers. An approval adds no
  ability: you still add it.

F5 opens the live timeline with time, action, actor, and content columns. New
events appear automatically. Use ↑/↓ to inspect older entries, Enter for the
event details, and End to return to the latest event and follow new entries.
A withheld reading assessment shows the failed check and the limit used. Type
`timeline all` to browse from the beginning, then `more` to page forward. Authored
reflections appear as events. To inspect model reasoning and any rejected model output, select a decision or
failed inference and type `reasoning`. Operators need no separate credential.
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
decay. A life can also start a project: an aim, how it will know that it is done,
and a next step. It gets turns like a commitment, with priority high by default,
until the life finishes it. The timeline shows each start, step and outcome.

Each commitment has a priority: high, normal (the default) or low. When
the life is awake and idle, an agenda wake gives the commitment whose turn is
due one turn of work. A turn is due 2 minutes (high), 30 minutes (normal) or
1 hour (low) after its last turn. With a real model configured, an awake life
is never left idle: after `idle_wake_seconds` (default 300) of active time with
no input, it gets an idle wake with the recent conversation, so it can start on
something it said it wants to do. A wake or reply that it scheduled for later
does not stop these turns. Set it to 0 to turn idle wakes off. Each waking turn
lists the ten newest actions of the life, so it can see that it did something
before and look for a missing result instead of repeating the action. Each decision describes current action and research-tool availability.

To remove a life's tiredness and wake it if it sleeps, run `just refresh Mara`.
The terminal client has the same command, `refresh`, for the selected life.
To put a life to sleep now, type `/sleep` or `/sleep <hours>`. Without hours it is
a nap of 30 minutes by day and 8 hours near or in its night. The sleep reviews
memories that are due and asks for a dream. It does not start while the life has
a message to answer. A message or `/refresh` ends it early.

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
within the selected life. The scripted provider acknowledges messages. Configure MLX, Basalt or Ollama to enable direct
model-written replies to the creator.
[Live creator chat setup](doc/creator-chat.md)

Configure either web provider in the store's private `engine.toml` and
restart the daemon. Replicants can choose to search or fetch public pages on
their own. `brave_search` finds public sources and `openai_fetch` returns a
cited summary for an exact public URL. For full text, paste a public HTTPS URL
into chat or say “Read this: <URL>.” `download_reading` extracts the text of
public HTML or plain text into the life’s private library. The text must be
UTF-8, or declare ISO-8859-1 or Windows-1252 as many old pages do. If a download
fails, the life sees whether the address is wrong (404), the site refuses
programs (403), or the source is not available. It works with
MLX, Basalt or Ollama and requires no search API key. The daemon prints the available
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
per store per UTC day. With a real model configured, a life can message its
creator first on any waking turn; mute or block it to stop that. The optional
creator outreach setting also gives it a separate turn for this.
[Brave Search setup](doc/brave-search.md) · [OpenAI fetch setup](doc/openai-fetch.md) · [Creator outreach](doc/autonomy.md)

For full-text reading, use `import <work.json>` in the TUI's F2 view with
the [example work](examples/library/lantern.json) as a template. Library imports
accept up to 256 KiB of UTF-8 text per revision. A life can advance with
`read`, revisit a page with `read_page`, and save takeaways with `reflect`
using the page encounter as evidence. Pages are at most 8 KiB. The library
shows the last page read, and progress survives daemon restarts. A life can
choose when to read, continue, or stop. Web downloads use the same library
and page limits. Downloads accept HTML, plain text and PDF files up to 8 MiB.
PDF text comes without layout, and a scanned PDF without a text layer gives
`empty_reading_text`. Pages that require a login or JavaScript rendering are
outside this download tool’s supported formats.

A replicant can write private marginalia on a page and see it when revisiting
the same page. Its notebook can also hold independent entries and search old
notes, reflections, opinions, and questions, then open a matching entry in full. Notebook search is a deliberate
lookup, independent of ordinary memory decay. Revoking a work removes its
source-linked entries from recall.

Reading assessments can store up to 4 KiB of UTF-8 text. Opening an assessment
in the notebook shows the full saved text. A replicant can also list all entries, and
revise or delete its own notes, margin notes and questions. Earlier text and
deleted entries stay in the `notebook_history` and `notebook_entries` tables. A provisional assessment can be
revised after another encounter with the same work. The superseded text stays searchable in the notebook. A replicant
can keep a question open across wakes and restarts, then record its resolution.
Waking context includes the time since reading and creator contact, measured
in active minutes, hours, or days. Operator pauses freeze that elapsed time.

To tune inference limits, copy `examples/engine.toml` to `data/engine/engine.toml`,
edit it, and run `just config-check data/engine/engine.toml` before restarting the
daemon. The file is optional; omitted fields retain defaults. Existing budget
charges survive changes to these limits.

## Design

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

## Architecture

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
checkpoint. The [M0 report](doc/m0-feasibility.md) records its measured
capabilities and limits. Model substitution must be explicit.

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

## Structure

- `AGENTS.md`: project guidance for coding agents.
- `src/lib.rs`: library entry point.
- `src/main.rs`: binary entry point.
- `src/continuity/`: isolated SQLite stores, credentials, lifecycle fences and private capture.
- `src/daemon.rs`, `src/tui.rs`: scoped loopback HTTP service and terminal client.
- `tests/tests.rs`: integration test entry point; feature suites live under `tests/`.
- `doc/adr/`: numbered architecture decision records.
- `doc/openapi.json`: the HTTP contract.
- `scripts/`: development scripts.
- `scripts/probes/`: checkpoint probes and the Swift MLX worker.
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
