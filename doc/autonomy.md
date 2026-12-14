# Autonomous activity

The daemon can offer a replicant a decision while the chat client is closed.
Use the life ID shown by the advanced `list` command. The examples below use a
placeholder UUID. Replace it with Mara's ID wherever it appears.

With a live inference provider configured, add this **top-level** setting
before any table header in the store's `engine.toml` to allow Mara to start a
conversation with you.

```toml
proactive_creator_chat = ["00000000-0000-4000-8000-000000000001"]
```

Your opt-in enables an opportunity to reach out when the life is awake and
idle, at most once per 24 active hours. She may send an opening message or stay
silent. She does not need an incoming message. The opportunity sees the
creator conversation and any public research grants, without private drafts
or retrieved memories. The daemon checks opt-in, both contact directions,
lifecycle, scope and the cooldown before delivery. The reason for approaching
is not included in the chat message. Backups do not restore this permission.

For unattended web research, keep your existing provider settings and add the
corresponding table below. Each entry grants up to eight explicit public
topics or URLs to that one life. The replicant chooses when to use one and can
also decide to leave it alone. The first grant creates a scheduled opportunity
after restart. Further opportunities can arise from the regular scheduler.
There is no unrestricted query or URL generation in this release.

```toml
[brave_search.autonomous]
"00000000-0000-4000-8000-000000000001" = ["Europa ocean", "History of astronomical photography"]

[openai_fetch.autonomous]
"00000000-0000-4000-8000-000000000001" = ["https://example.com/public-article"]
```

The corresponding `[brave_search]` or `[openai_fetch]` entry still needs an
`api_key` and `allow_persisted_answers = true`. This permits model-written
answers informed by web results to be stored normally. Raw results stay in
memory for the follow-up decision. The tool transmits only the granted public
query or URL, and both providers share the existing research quota. A
model-initiated tool call reserves another inference slot before dispatch.

Restart the daemon after editing the file. If you use local MLX, rebuild the
Swift worker for the new prompt version before restarting.
[MLX worker build](m1-local-worker.md#build-and-configure)
