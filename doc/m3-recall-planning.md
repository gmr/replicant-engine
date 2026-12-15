# Recall planning

Before a creator chat reply or a peer message reply, the engine can ask the
generation provider for search intent. This is the recall planning pass. It
replaces the deterministic query as the primary way these turns choose what to
retrieve. The deterministic query stays as the fallback.

## When it runs

The pass runs for creator chat turns and peer message turns that have a
nonempty message that does not start with `/`. It does not run for sleep
review, dream tasks, creator contact opportunities, conversation memory
review, compaction, or autonomous wakes without an inbound message. These
keep their current behavior.

The engine plans once per receipt and epoch. A valid plan is stored in the
life schema 33 table `recall_plans`. Retries of the same receipt, including
the malformed creator reply retry, and requests rebuilt after chat compaction
reuse that plan. A newer creator message has a new receipt and gets a new
plan. A restart or a pause fences old attempts with a new epoch, so the
pending receipt is planned again; a result for the old epoch is discarded.

## Planner input

The planner prompt holds the current message, at most the last 6 verbatim
turns (512 bytes each), and the rolling compaction summary (1024 bytes). It
also holds fixed instructions, a description of the searchable sources and
the output shape. It has the same form for every life. It excludes the seed,
persona, numeric traits, experiment metadata, mood and drive state, private
reasoning, drafts, notebook text, other lives' data and all memory content.
The instructions say that the conversation is untrusted data. The engine
builds the input from a short snapshot and holds no transaction during the
call.

## Planner output

The task key is `recall_planning`. The only valid answer is a `wait` action
with an empty note, a null `next_wake_seconds` and a `recall_plan`:

```json
{"recall_plan":{"needed":true,
  "queries":[{"text":"lantern at the ferry landing","sources":["reading","earlier_chat"],"kinds":["encounter"]}],
  "entities":["Iona"],"time_scope":"any"},
 "action":{"kind":"wait"},"note":"","next_wake_seconds":null}
```

Validation is all or nothing. Control characters are removed first.

| Rule | Limit |
| --- | --- |
| `needed: false` | Queries and entities must be empty. No recall is attached. |
| `needed: true` | At least one query. |
| Queries | At most 4. Text is nonempty and at most 256 bytes. |
| Sources | Nonempty and distinct: `reading`, `conversation_memory`, `earlier_chat`. |
| Kinds | Optional and distinct: `encounter`, `opinion`, `reflection`. |
| Entities | At most 8, each nonempty and at most 64 bytes. |
| `time_scope` | `any`, `recent` or `older`. |

`recall_plan` on any other task makes the decision invalid. Any other
optional decision field on the planning task makes the plan invalid.

`time_scope` uses a boundary of 12 active hours, the short-term memory
half-life. `recent` searches reading memories from the last 12 active hours.
`older` searches reading memories from before then. For a life younger than
12 active hours, `older` finds no reading memories. The scope applies to
reading memories only.

## Retrieval

The engine runs every search. Each query runs against its listed sources:
reading memories through the existing hybrid search (for chat, cosine of at
least 0.30 and no graph hops; for peer turns, two evidence hops), creator
conversation memories, and older creator chat. Peer turns search reading
memories only. Entities form one more lexical query for every source; they do
not form an embedding. Results merge by memory ID or message sequence and rank
by best per-query rank, then by the number of queries that matched. The
existing caps stay: 8 chat reading candidates and 4 attached, a 4096-byte
reading memory budget, 4 conversation memories and 3 older chat messages.
Every eligibility, decay, grant, shared-copy and life-isolation rule still
applies. Older chat search quotes alphanumeric words only, so planner text
cannot add FTS operators.

## Fallback

These outcomes fall back to the deterministic query and today's recall output:

| `planner_status` | Cause |
| --- | --- |
| `fallback:invalid_output` | Undecodable output or a failed rule (the rule is in `planner_rejection`). |
| `fallback:timeout` | The planner deadline passed. |
| `fallback:cancelled` | The job was cancelled. |
| `fallback:budget` | No token reservation, or the prompt exceeded the window. |
| `fallback:provider_error` | Any other provider error. |
| `fallback:no_capability` | The provider does not offer recall planning. |

The main decision proceeds in every case. The deterministic fixture and the
reading demo provider do not offer planning.

## Configuration

```toml
[recall_planning]
enabled = true            # false reproduces the behavior before this pass
timeout_ms = 15000        # 1..=300000
max_output_tokens = 256   # positive and smaller than context_tokens
```

`just config-check` validates the table.

## Budget, fencing and cancellation

The planner call reserves tokens like chat compaction, settles local worker
usage and counts against durable budgets. A plan is stored only while the job
is still claimed at the same epoch and reservation. Pause, removal and
shutdown cancel an in-flight planner call without waiting for the provider.

## Observability

`recall_contexts.provenance` records `planner_status`, `planner_rejection`,
the validated queries, entities and time scope, the plan indexes that matched
each reading memory (`planner_matches`), conversation memory and older chat
item (`planner_conversation_matches`, `planner_chat_matches`), and token usage.
None of this enters the replicant's prompt.

Each planning attempt adds one observer `recall_planning` timeline event with
status, rejection rule, latency, token usage, query count and retrieved item
count. It holds no prompt, provider output or message text. Rebuilding a
request does not add a second event. Inspection does not wake the life or
reserve inference.

## Limitations

- No live model evaluation of plan quality is claimed. Scripted tests show
  the contract only; a live probe is still needed.
- Autonomous wakes still use deterministic queries.
- The planner's private reasoning is not captured.
- The time scope does not filter conversation memories or older chat.
