# Brave Search in creator chat

Use one inference provider for creator chat and give the daemon a Brave Search
API key via the `BRAVE_SEARCH_API_KEY` environment variable. In the store's
`engine.toml`, add:

```toml
[brave_search]
allow_persisted_answers = true
```

Enable this only if your plan permits the way you retain and use the resulting
chat answers. The raw search response is passed to the model for that request
and is discarded by the daemon. Model-written answers and their source URLs are
ordinary chat messages and persist in the life journal. If generation runs on
a remote provider, that provider also receives the search context.

Restart the daemon with the key in its environment. In the chat composer, type
`/search Europa ocean` and press Enter. Use a short public topic. The daemon
uses only the part after `/search` as the query and never attaches the
conversation transcript to Brave. The query accepts up to 200 ASCII characters
and 24 words with limited punctuation. Keep personal information out of it.

This first tool is explicit for each creator turn. The daemon sends one request
to Brave's LLM Context API using a fixed HTTPS endpoint, limits it to two calls
per life per active hour and 20 per store per UTC day, and records call status
without query text or excerpts in the quota ledger. An interrupted or failed
call consumes its reservation. The model gets bounded excerpts and URLs as
untrusted material. It can use those sources in its reply. Direct URL fetch
and autonomous searches are separate features.

[Brave LLM Context documentation](https://api-dashboard.search.brave.com/documentation/services/llm-context)
