# Brave Search in creator chat

Use one inference provider for creator chat. In the store's `engine.toml`, add
your Brave Search key:

```toml
[brave_search]
api_key = "your-brave-search-key"
allow_persisted_answers = true
```

Enable this only if your plan permits the way you retain and use the resulting
chat answers. The raw search response is passed to the model for that request
and is discarded by the daemon. Model-written answers and their source URLs are
ordinary chat messages and persist in the life journal. If generation runs on
a remote provider, that provider also receives the search context.

Keep the config file private. The key is omitted from config-check output and
backup manifests. Restart the daemon after editing it. In the chat composer, type
`/search Europa ocean` and press Enter. Use a short public topic. The daemon
uses only the part after `/search` as the query and never attaches the
conversation transcript to Brave. The query accepts up to 200 ASCII characters
and 24 words with limited punctuation. Keep personal information out of it.

This first tool is explicit for each creator turn. The daemon sends one request
to Brave's LLM Context API using a fixed HTTPS endpoint. Brave Search and OpenAI
fetch share limits of two calls per life per active hour and 20 per store per
UTC day. The quota ledger records call status without query text or excerpts.
An interrupted or failed call consumes its reservation. The model gets bounded
excerpts and URLs as untrusted material and can use those sources in its reply.
Use `/fetch` with the separately configured OpenAI tool to work from a public
URL. For unattended research using approved topics, see [Autonomous activity](autonomy.md).

[Brave LLM Context documentation](https://api-dashboard.search.brave.com/documentation/services/llm-context)
