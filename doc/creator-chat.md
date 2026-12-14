# Live creator chat

Configure MLX or Basalt as the generation provider in the store's `engine.toml`.
Add a separate review model served through a Basalt-compatible Chat Completions
endpoint. Use a different model and revision than the generation provider.

```toml
[creator_chat_review]
address = "127.0.0.1:18081"
model = "your-review-model"
revision = "your-review-model-revision"
```

The reviewer accepts the same loopback or SSH tunnel setup as Basalt. Replace
the example values with your deployment's address and served model ID.
Use a server you trust with proposed reply text. [Basalt setup](basalt.md)

Validate the file with `just config-check data/engine/engine.toml`, restart the
daemon, and open `just tui` with the creator credential. Send a message directly
in the composer. Try sharing a favorite color and asking about it in a second
message. The life may reply or choose silence.

For creator turns, the generation model sees the current message and up to 12
earlier participant-visible messages, bounded to 8 KiB of history. Other lives'
data, private drafts, and research context are excluded from this prompt.
The separate reviewer sees only the exact proposed reply. Delivery requires a
clear review and fresh lifecycle, scope and contact checks. A paused, blocked
or muted contact can prevent delivery. F4 can show that an action was held.

This optional review uses a model as a screening aid. Its judgments can be
wrong. A missing, malformed, timed-out or non-clear review holds the reply.
Peer messages and autonomous contact retain their existing policy. This path
covers replies to the authenticated creator.
