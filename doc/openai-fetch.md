# OpenAI page summaries in creator chat

Add this section to the store's private `engine.toml` and restart the daemon.

```toml
[openai_fetch]
api_key = "your-openai-api-key"
model = "gpt-5.4"
allow_persisted_answers = true
```

Use a model your OpenAI project can access that supports page opening through
Responses API web search. This model summarizes the page on OpenAI’s servers.
The existing local or remote inference provider still controls the replicant. Keep the config file private. Config-check output
and backup manifests omit API keys.

Type `/fetch https://example.com/article` into creator chat. The daemon sends
the explicit public HTTPS URL to OpenAI and requests a cited page summary.
The API can open pages as part of hosted web search. The daemon requires a
completed page-opening action and a citation matching the requested URL.
The result is a summary from OpenAI. The tool does not return raw HTML or
substitute another page when the requested one cannot be verified.

Use public URLs without credentials, query strings or fragments. The request
does not include Mara's conversation, identity or memories. The daemon passes
the fetched summary into the current inference request as untrusted research
material. The raw provider response is transient. Mara's resulting chat message
and source URL can persist in her journal. Enable this only if your settings and
source terms permit that use.

OpenAI fetch and Brave Search share the limits of two calls per life per active
hour and twenty calls per store per UTC day. Calls are charged against the
local quota before dispatch, including calls interrupted by pause or shutdown.

For unattended use of approved URLs, see [Autonomous activity](autonomy.md).

[OpenAI web search documentation](https://developers.openai.com/api/docs/guides/tools-web-search)
