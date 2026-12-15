# Using Ollama

The daemon can send inference requests to an [Ollama](https://ollama.com) server
through its native `/api/chat` endpoint. Use a server you trust with the private
model context of **every life in the configured store**. That context can include
messages, draft text, memories and source excerpts. The server controls its own
logging, caching and retention. Use an isolated test store for initial trials.

1. Pull the model on the inference host, then run `ollama list`. Record the
   model `NAME` and the `ID`.
2. If Ollama runs on another host, forward its port over SSH, for example
   `ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:11434:127.0.0.1:11434 user@inference-host`.
   On a network you trust, such as your own LAN or a VPN, you can instead set
   `allow_network = true` and use the host's IP address (see below).
3. Add the [example settings](../examples/ollama.toml) to the store's
   `engine.toml`. Set `model` to the `NAME`, and `revision` to the `ID` or a
   longer prefix of the full digest (12 to 64 hex digits). Remove any
   `[basalt]` or `[local_worker]` section.
4. Run `just config-check data/engine/engine.toml`, restart `just daemon`, and
   wait for `ollama model verified`. Then launch `just tui`. The header shows
   `ollama`.

## What the adapter checks

- **Model identity.** At startup, the daemon reads `/api/tags` and requires the
  configured name with a digest that starts with `revision`. If the check
  fails, the daemon prints an error and runs no inference. It never falls back
  to another model or the fixture.
- **Context window.** Each request sets `num_ctx` to `context_tokens` and
  `num_predict` to `max_output_tokens`. Ollama silently cuts prompts that are
  longer than `num_ctx`. To prevent this, the adapter refuses a prompt whose
  byte length (system and user text plus a margin) is more than the input
  window. A token is at least one byte, so a prompt that passes cannot be cut.
- **Reply shape.** The request asks for a JSON answer (`format: "json"`). The
  adapter checks the returned model name, `done`, the role and that there are no
  tool calls. A reply that stops at the output limit is a decode failure with
  the reason `output_limit`.
- **Usage.** Token counts come from `prompt_eval_count` and `eval_count`.
  Ollama omits prompt tokens that it served from its cache, so the recorded
  input count can be lower than the real prompt size.

## Network addresses

By default the adapter accepts a loopback address only. Set
`allow_network = true` under `[ollama]` to accept another unicast IP address,
for example `address = "192.168.1.20:11434"`. Ollama has no authentication and
no TLS. Each request then sends the life's private context unencrypted, and
anything that can reach the port can use or change the server. Use this only on
a network you trust, and start Ollama with `OLLAMA_HOST=0.0.0.0:11434` on that
host. The daemon prints a warning at startup. Host names are not accepted; use
an IP address. An SSH tunnel stays the safer choice on any network you do not
control.

## Thinking

Set `thinking = true` to ask a thinking model to think. The adapter keeps
Ollama's separate `thinking` field as private reasoning, cut at 8,192 bytes.
It is encrypted and read only with the reasoning grant, like local-worker
reasoning. With `thinking = false`, the request sends `think: false`, and a
reply that still contains thinking is rejected.

## Limits

Each decision is one independent, non-streaming request, with no proxy or
redirect following. Cancellation drops the HTTP request, but the server can
continue to compute. A failed request follows the normal retry limits without
a provider change. The model must already be pulled: the adapter never pulls
or deletes models. Ollama unloads an idle model after its keep-alive time, so
the first request after a pause can include a cold load within `timeout_ms`.

Offline tests use a mock HTTP server. A real Ollama deployment has yet to be
verified.
