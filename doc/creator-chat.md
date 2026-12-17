# Live creator chat

Configure one generation provider in the store's `engine.toml`.
For local Qwen4, use the example worker configuration with absolute paths.
For a remote or separately managed server, configure Basalt or Ollama instead.
[Local worker setup](m1-local-worker.md) · [Basalt setup](basalt.md) · [Ollama setup](ollama.md)

Validate with `just config-check data/engine/engine.toml`. Restart `just daemon`
and open `just tui` with the creator credential. Type directly in the composer
and press Enter. Try sharing a favorite color and asking about it in the next
message. The replicant may reply or choose silence.

## State and reply decisions

Creator messages and autonomous wakes enter the same decision loop. They use a
shared waking context with qualitative mood, sleep, rest and drive pressure, active
goals, open questions, relationships, standing commitments and up to five recent
activities. Conversation and the current sender's eligible relationship
evidence are added for creator turns. Numeric seed traits, experiment metadata
and private reasoning are excluded.

The life can send a reply, act on the request, wait in silence, decline, or
defer by choosing wait with a follow-up delay. Each outcome is recorded in the
decision journal. A deferred wake revisits the original message in active
time, and a newer creator message supersedes it. A reply can also set a
follow-up delay to keep working on the same message. A read, read_page or
notebook action always gets one follow-up turn after its result, so the life
can report back. A new creator message runs before any pending follow-up.
Follow-ups are limited by the life's token budget, not by a fixed count.
Lifecycle epoch, recipient,
mute, block and thread-sequence checks still govern delivery. Direct creator
replies use the existing policy and delivery rules. Older
`[creator_chat_review]` settings can be removed.

## Reading an uploaded file

The scoped operator who is also the life's creator can enter `/file <path>` in
the TUI to upload up to 256 KiB of UTF-8 text into the life's private library.
The chat message carries a reference to the upload. The life can open it with
`read`, use `read_page` to navigate, and leave marginalia with the notebook.
The client sends the basename and text. The daemon never opens a client path.

## Diagnosing a failed decision

Timeline and decision history distinguish generation failures from a decoded
proposal that the engine rejected. They show the task, safe validation reason,
prompt sections and task instructions when available, the decoded action shape,
and retry status. The engine asks once more for each malformed waking answer, in
the same turn and with the same research result, and records `inference_retried`.
A creator reply that fails again gets one more attempt later, using the same receipt and
the recorded failure as context. The life receives a short recent error
history in its own waking context. The history excludes raw context values, raw model output and
private reasoning. A conversation-memory review can keep valid entries from a
batch and records why each invalid candidate was rejected.

### Reason codes

Each `inference_failed` event gives a safe reason. The TUI timeline shows it
in brackets after the error.

| Field | Meaning |
| --- | --- |
| `decode_reason` | The output did not decode as a decision: `not_json`, `code_fence`, `trailing_text`, `reasoning_after_answer`, `output_limit`, `think_tag`, `empty`, `note_not_empty`, `unknown_field:<path>`, `missing_field:<path>`, `invalid_variant:<path>` or `type_mismatch:<path>`. |
| `rejection_code` | The decoded decision failed an engine check, for example `review.rating.encounter_not_in_batch`, `review.cycle_mismatch`, `development.span_insufficient`, `sleep_task.forbidden_field:interruption`, `request_dream_without_sleep` or `usage.input_exceeds_window`. |
| `rejection_field` | The engine field path of that check, for example `review.ratings[].reason`. |

For an unknown field, the path names the object that held it and then the
unknown key, if the key is at most 40 lowercase letters, digits or underscores.
Inside a notebook operation, the path stops at `action`. No code holds a value, text
or ID from the model output. The decoded `output` shape also reports review,
dream, development, interruption, `request_dream`, a nonempty note and the
rating count.

The engine removes surrounding whitespace and one code fence that wraps the
whole answer before decoding. Unknown fields stay errors everywhere. This
includes `appraisal` and relationship `evidence`, because both change mood or
trust from model-supplied evidence. Silently dropping a field there could hide
an output that the model meant to be honored.

## Conversation memory review limits

Review uses the main profile's `timeout_ms` and `max_output_tokens` unless
`[conversation_memory_review]` sets them:

```toml
[conversation_memory_review]
timeout_ms = 90000        # 1..=300000
max_output_tokens = 2048  # positive and smaller than context_tokens
```

A review is not claimed while a creator message is pending, including one
that waits for a retry. After consecutive review deadline failures, the life
waits 1, 2, 4 and more active minutes before the next review, up to one
active hour. A completed review resets the wait.

## Recall before a reply

Before the replicant decides, the engine can ask the model what to search
for. It sends only the conversation, never memory content, and runs the
searches itself. If planning fails, recall uses the earlier word-based query.
Disable it with `[recall_planning] enabled = false`. See
[recall planning](m3-recall-planning.md).

## Longer conversations

The current message, pending creator messages and recent turns stay verbatim
within the checkpoint's input capacity. Turns from the last 20 active minutes
stay verbatim even when they exceed the 12-turn window. Older turns enter a
rolling summary in batches. The original journal remains intact.

The daemon asks the generation model to revise the summary with the old
summary and older participant-visible messages. It excludes other lives'
messages, private drafts and private reasoning. The model's output is stored
only as a summary in that life’s database. It does not create a draft, send a
message, or become independent evidence. Completed summaries survive restart.
If compaction fails, is interrupted, or lacks budget, the conversation can
continue with its previous summary and recent messages.
