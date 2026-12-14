# Live creator chat

Configure one generation provider in the store's `engine.toml`.
For local Qwen4, use the example worker configuration with absolute paths.
For remote generation, configure Basalt instead.
[Local worker setup](m1-local-worker.md) · [Basalt setup](basalt.md)

Validate with `just config-check data/engine/engine.toml`. Restart `just daemon`
and open `just tui` with the creator credential. Type directly in the composer
and press Enter. Try sharing a favorite color and asking about it in the next
message. The replicant may reply or choose silence.

On a creator turn, the model receives the current message and up to 12 earlier
participant-visible messages, bounded to 8 KiB of history. The reply path is
limited to the authenticated creator conversation. The daemon checks lifecycle,
recipient, block and mute state before delivery. Direct chat replies have no
separate content assessment. The retired `[creator_chat_review]` settings are
ignored and may be deleted from older configurations.

## Longer conversations

Mara receives the current message, a bounded recent transcript and a rolling
summary of older turns. The first compaction can run once more than 12 earlier
turns exist. Later updates batch at least six older turns, and up to five
pending turns can stay in the recent transcript while they wait for the next
batch. Large histories catch up a batch at a time. The transcript and summary
have separate byte limits. The original journal remains intact.

The daemon asks the generation model to revise the summary with the old
summary and older participant-visible messages. It excludes other lives'
messages, private drafts and private reasoning. The model's output is stored
only as a summary in that life’s database. It does not create a draft, send a
message, or become independent evidence. Completed summaries survive restart.
If compaction fails, is interrupted, or lacks budget, the conversation can
continue with its previous summary and recent messages.
