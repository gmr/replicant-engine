# Autonomous activity

The daemon can offer a replicant a decision while the chat client is closed.
Use the life ID shown by the advanced `list` command. The examples below use a
placeholder UUID. Replace it with Mara's ID wherever it appears.

With a live inference provider configured, a replicant can always start a
conversation with you. It can send a message on any waking turn of its own,
without an incoming message and without a limit on how often. It cannot send
while it is asleep or paused. To stop the messages, mute or block the replicant.

To also offer a life a separate turn for this, add this **top-level** setting
before any table header in the store's `engine.toml`:

```toml
proactive_creator_chat = ["00000000-0000-4000-8000-000000000001"]
```

The life then gets an opportunity to reach out when it is awake and idle, at
most once per 24 active hours. It can send an opening message or stay silent.
The opportunity sees the creator conversation and any public research grants,
without private drafts or retrieved memories. The reason for approaching is not
included in the chat message. Backups do not restore this setting.

Configuring a Brave Search or OpenAI fetch API key makes that tool available to
every life in the store. Replicants choose their own public queries and URLs,
and can use the tools on unattended wakes. There is no per-life topic or URL
list to set up. Adding a web provider schedules an opportunity to use it.
A replicant can also request a later wake of its own.

Only the tool input is sent to the web provider. The daemon discards raw web
results after the follow-up decision. Replies and other authored work may
persist as part of the life journal. Model-initiated research reserves another
inference slot before dispatch.

[Brave Search setup](brave-search.md) · [OpenAI fetch setup](openai-fetch.md)
