# Using Basalt

The daemon can send inference requests to a [Basalt server](https://github.com/jesdga95/basalt)
using its Chat Completions endpoint. Use a server you trust with the private
model context of **every life in the configured store**. That context can include
messages, draft text, memories and source excerpts. The server controls its own
logging, caching and retention. Use an isolated test store for initial trials.

1. Start Basalt on the inference host and note its address. On a network you
   do not control, forward its port over SSH instead, for example
   `ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:18080:127.0.0.1:8080 user@inference-host`.
2. Add the [example settings](../examples/basalt.toml) to the store's
   `engine.toml`. Replace the model and revision placeholders and remove any
   `[local_worker]` section. The address must be an IP address and port.
3. Run `just config-check data/engine/engine.toml`, restart `just daemon`,
   and launch `just tui`. The header should show `basalt`.

The adapter sends one independent, non-streaming request per decision, with
no proxy or redirect following. The server must accept requests without an HTTP
API key. The adapter checks the returned model ID, stop
reason, token counts and structured decision. The configured revision is an
operator declaration. The protocol cannot verify checkpoint bytes. The server
must enforce context limits before generation. Rust reserves the full context
and validates reported usage afterward. Cancellation drops the HTTP request,
but server-side computation may continue. A failed request follows normal retry
limits without switching providers.

Configure the server to disable thinking. Responses containing separate
reasoning are rejected. F4 controls local activity display only. Decisions
remain subject to lifecycle and outbound policy checks. The operations
example's live mode still requires an MLX worker.

Offline tests use a mock HTTP server. A real Basalt deployment has yet to be
verified.
