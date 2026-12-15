# Live creator chat

Configure one generation provider in the store's `engine.toml`.
For local Qwen4, use the example worker configuration with absolute paths.
For remote generation, configure Basalt instead.
[Local worker setup](m1-local-worker.md) · [Basalt setup](basalt.md)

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
time, and a newer creator message supersedes it. Lifecycle epoch, recipient,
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
and retry status. Malformed creator replies get one automatic retry, using the same receipt and
the recorded failure as context. The life receives a short recent error
history in its own waking context. The history excludes raw context values, raw model output and
private reasoning. A conversation-memory review can keep valid entries from a
batch and records why each invalid candidate was rejected.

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
