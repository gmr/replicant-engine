# Local retrieval encoder

A separate local embedding adapter is available through the Rust `Encoder`
contract. Optional daemon search now uses immutable life-scoped Grafeo generations
and lexical/semantic rank fusion. The daemon also uses this retrieval path for
model recall when a message, completed reading or active goal supplies a query.

The native worker uses the cached
[`mlx-community/Qwen3-Embedding-0.6B-4bit-DWQ`](https://huggingface.co/mlx-community/Qwen3-Embedding-0.6B-4bit-DWQ)
checkpoint and the existing pinned Swift MLX runtime. Following the
[upstream retrieval interface](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B),
it treats documents and queries differently, pools the last token and normalizes
the result. Documents receive no prefix. Queries receive the versioned prefix
`Instruct: Retrieve relevant passages about the query.\nQuery:`.

The [retained smoke report](probes/mlx-embedding-smoke.json) records three correct
top-one paraphrase matches among four synthetic passages. Encoding the documents,
including verification and model load, took 1.24 seconds; the warm queries took
about 23 ms. Repeating A's input after a distinct B request produced identical
vectors. This is not a vector-store isolation test, a sustained benchmark or the
PRD's A12 corpus evaluation.

## Build and run

```sh
just embedding-worker
# Copy examples/embedding-worker.toml and replace its /ABSOLUTE paths.
just live-embedding /path/to/embedding-worker.toml
```

The build requires Apple's Metal Toolchain. On the current host, use the same
[native Swift build workaround and pinned metallib](m1-local-worker.md#build-and-configure)
as the chat worker:

```sh
swift build -c release --build-system native \
  --package-path scripts/probes/swift-mlx --product ReplicantEmbeddingWorker
```

The probe configuration is standalone. To enable daemon indexing and search,
copy its fields beneath an `[embedding]` table in the store's `engine.toml`,
keeping the existing daemon settings. Replace all `/ABSOLUTE` paths first and
restart the daemon. Omitting the table keeps lexical search and launches no
embedding worker. This selects a separate encoder, not a different chat model.
The live command uses only synthetic inputs and opens no life store. Offline CI
uses deterministic subprocesses and requires no checkpoint or Apple hardware.

## Identity and transport

The [checkpoint manifest](../scripts/probes/embedding-checkpoint.json) pins every
local file by size and SHA-256. The encoder revision is
`sha256:fde8ee45957edc808a4781a1e907147853b456688eef6b009e546ebe6ca3e105`,
a digest of that local file manifest, not a claimed upstream Git revision. The
launcher rejects changed, missing or extra files and symlink escapes before
replacing itself with the worker. It downloads nothing.

The encoder has its own private process and model. It shares only the bounded
subprocess transport implementation with chat inference. Environment variables
are cleared, stderr is discarded, and raw text and vectors are not logged. The
worker uses fresh model computation per text, without a chat session or KV cache.

Protocol version 1 binds each response to the request UUID, life ID, index
generation, encoder identity/revision, document/query mode and mode version
`qwen3-last-token-v1`. Each request contains 1–16 nonempty texts of at most 2,048
UTF-8 bytes. The native tokenizer rejects more than 1,024 tokens per text instead
of truncating silently. Request and response frames are bounded at 64 KiB and
1 MiB respectively. The returned 1,024-dimensional vectors must be finite and
unit length. Normalization explicitly uses float32; lower precision pooling
initially failed the Rust norm check, which was retained unchanged.

The deadline includes worker startup, verification, queue wait and encoding.
Cancellation, timeout, malformed output and dropped futures discard the worker
process group. Only a fully validated response allows process reuse. There is no
fallback to the chat model, a remote encoder or another checkpoint.

## Persistent index and retrieval measurement

The `vector_index` module builds immutable Grafeo generations, separately scoped
by life, private/imported partition, encoder identity/revision, dimension, mode
version and chunker. UTF-8-safe passages are bounded at 1,024 bytes and carry
source ID/revision, kind, ordinal, content hash, active time and importance.
Dreams and private reasoning are not accepted content kinds.

Publication writes in a private staging directory, syncs a mode-0600 snapshot,
and atomically links it into a new generation path without overwriting an old
one. Reopening checks the complete scope before reading passages, then validates
owners, metadata, vector norms and full content/vector digests. Files are bounded
at 512 MiB. Source authorization and recall eligibility remain the caller's
responsibility: a valid index never grants access by itself.

Offline tests cover Unicode boundaries, generation/encoder/partition/life
mismatches, corruption, reopening, no-clobber publication and 1,000-vector HNSW
recall against exact cosine. They require no model.

The [retained live SciFact report](probes/scifact-retrieval.json) measures a pinned
subset of 1,000 public documents and 30 labeled queries, producing 1,945 passages.
The selection rule and archive/fixture hashes are committed in
[the fixture manifest](../scripts/probes/scifact-fixture.json). Selection was fixed
before measuring the encoder. Corpus text is not checked into this repository.

| Measurement | Result |
| --- | ---: |
| Labeled relevant document in first five passages | 26/30 (86.7%) |
| HNSW recall@10 against exact cosine | 100% |
| Encoding, including model load | 37.87 s |
| Build / reopen | 0.82 s / 0.96 s |
| Snapshot size | 10,289,152 bytes |
| Warm query encoder median / p95 | 8.71 / 11.69 ms |
| HNSW median / p95 | 0.63 / 0.70 ms |
| Exact cosine median / p95 | 3.81 / 3.94 ms |

This is scientific-claim retrieval with document relevance inherited by its
passages. It is not the PRD's hand-authored paraphrase fixture, a general factual
accuracy evaluation, or a daemon privacy test. Four queries missed the top-five
target; their results remain in the report. Timing is one local Apple Silicon
run, with no sustained-load claim.

To reproduce, download the archive URL recorded in the manifest, then run:

```sh
just prepare-retrieval /path/to/scifact.zip /tmp/scifact-fixture.json
just live-retrieval /path/to/embedding-worker.toml /tmp/scifact-fixture.json
```

Preparation checks the archive and deterministic fixture hashes, never extracts
archive paths and refuses to overwrite its output. The benchmark validates the
fixture hash, encodes documents, persists/reopens the index, then measures both
exact cosine and HNSW. It prints the report even if a retrieval target fails.

Dataset attribution: [SciFact](https://github.com/allenai/scifact), distributed in
[BEIR](https://github.com/beir-cellar/beir/wiki/Datasets-available).
[SciFact's license notice](https://github.com/allenai/scifact/blob/master/LICENSE.md)
identifies claims/evidence as CC BY 4.0 and the abstract database as ODC-By 1.0.

## Daemon generations and search

Schema 27 retains an atomic generation pointer in each authoritative life SQLite
store. A separate maintenance task checks running lives every ten seconds. It
builds two new snapshots outside SQLite transactions, then checks the lifecycle
epoch and complete eligible source digest before publishing their pointer. Old
generations and crash-orphan snapshot files are collected after publication.
Failed builds leave the previous pointer intact; invalid or missing snapshots
are rebuilt. Pause/removal does not wait for encoding. Restore discards the
pointer and rebuilds from newly authorized sources.

Private passages currently cover eligible encounters, opinions and reflections.
Imported passages cover the corresponding granted, previously encountered work
texts. Unread catalog items, drafts, dreams, private reasoning and raw journals
are excluded. The current source window is bounded by the existing 64-memory
recall window; this is not yet indexing the complete historical memory corpus.

`POST /v1/replicants/{id}/search` retains operator/observer authorization and
accepts `query`, optional inclusive `after_active_ms`/`before_active_ms`, `kinds`
(`encounter`, `opinion`, `reflection`), `limit` (1–50, default 10) and
`evidence_hops` (0–2, default 0). Empty kinds means all supported memory kinds.
Time is the life’s accumulated active time, not a wall-clock timestamp. Invalid
ranges, unknown kinds/fields and out-of-range limits are rejected. No raw graph
query or client-supplied scope is accepted. With an encoder configured, it searches both
partitions, then takes a fresh SQLite eligibility snapshot. Hits must match
current passage IDs and metadata before ranking. A lifecycle epoch change during
the query rejects the result. Returned content comes from SQLite, never from the
snapshot's stored text. Current lexical and semantic ranks are fused with
reciprocal rank constant 60, deduplicated by memory and bounded by the requested limit. Lexical retrieval
also searches currently permitted imported passages, so exact names in the
source body remain searchable when the encoder is unavailable.
Each result can include up to two currently authorized imported excerpts, marked
as untrusted source text and bounded at 1,024 UTF-8 bytes apiece.

The response identifies `hybrid_rrf` or `bounded_lexical`, `semantic_available`,
and `semantic_status` (`available`, `stale`, or `unavailable`). A stale generation
can contribute only still-eligible passages; newly added sources may await the
next maintenance pass. Encoder failures, missing snapshots and invalid scope or
integrity produce lexical fallback. Search does not create life events or
reinforce memories. Queries and reindexing share the separate encoder worker,
whose deadline includes queue time.

Offline integration checks cover configured daemon search, restart, scope denial,
empty unrelated lives, revocation and pause during indexing, revocation during
query encoding, decay without reindexing, cancellation, fallback and generation
cleanup. These complement the low-level corruption and cross-scope tests.

## Evidence expansion and terminal inspection

Expansion traverses the same life's Grafeo projection over `ABOUT`,
`SUPPORTED_BY` and `DERIVED_FROM` links. Starting keys are derived from currently
eligible memories; only those memories' work and encounter keys may act as
intermediate nodes. No dream, reasoning, relationship or arbitrary graph node
participates. Projection ownership and its journal tail are checked before a
fixed native query reads at most 2,048 links over at most 640 authorized keys.
Native graph work runs outside SQLite transactions. Current eligibility is
rechecked afterward, including intermediate keys, before any expansion can
contribute a result. A missing, corrupt or foreign projection yields
`graph_available: false` and leaves direct retrieval available.

Direct matches precede evidence-only additions. A two-hop lookup can recover a
reflection or another opinion through a shared encounter or work. Time/kind
filters apply to returned memories as well as direct ranking. Intermediate nodes
remain subject to source eligibility; their text and metadata are not returned.
Every search result includes `retrieval_reason` and a scoped `graph_node` key.
The model recall path requests two hops; final prompt assembly revalidates
expanded memories using the same rules as direct hits.

In the TUI, `search <words>` uses defaults. For example:

```text
search-options {"query":"luminous","kinds":["opinion","reflection"],"limit":5,"evidence_hops":2}
graph <graph_node-from-a-hit>
```

The expanded results remain read-only and do not reinforce memory. The focused
`search_filters_and_two_hop_evidence` test demonstrates a lexical opinion hit,
one-hop exclusion, a two-hop conflicting interpretation, inclusive time filters,
limits and revocation against an unchanged old graph. The two-life canary test
also covers graph expansion in both directions and rejection of a foreign
projection copied into the current life's directory.

## Model recall and provenance

For ordinary inference, the daemon derives a query from the visible incoming
message, the completed reading title, or the first active goal's intention.
Queries are bounded to 256 UTF-8 bytes. Sleep reviews and dream tasks retain their
separate source restrictions and do not use this retrieval path. A wake with no
query uses the existing bounded recent-memory context.

Encoding and vector search run outside SQLite. Only selected memory and passage
IDs cross into final assembly: a fresh transaction validates the claimed job,
lifecycle epoch and source eligibility, then re-reads eligible memory objects and
exact matching source chunks. The model never receives cached vector-store text.
This covers decay during an encoder call even when no epoch changes. At most
eight memories fit within the existing 8,192-byte recall allowance; numerical
memory strength is removed. Dream records remain excluded from factual retrieval.

`recall_contexts` records the included memory IDs, passage IDs, retrieval method, per-memory direct/evidence selection reasons
and semantic status under the durable work reservation. Repeated assembly for
the same reservation replaces that row. It stores no snippets, scores, query,
raw prompt or private reasoning. These records describe assembled context,
not a claim that inference completed or the model used the evidence.

The prompt version is now `visible-event-v21` (native worker suffix
`+mlx-worker-v3`). Tests cover two lives with near-identical passages and distinct
private facts, exact/foreign/paraphrase queries in both directions, final prompt
isolation, provenance, decay during retrieval and pause during a blocked encoder.
This does not yet establish the full graph/restore/cursor A9 matrix.

The rebuilt native worker passed the
[v21 A/B/A transport probe](probes/mlx-recall-protocol.json): all three synthetic
actions matched and no foreign canary appeared. Cold generation took 48.58 s;
the two warm requests took about 1.43 s each. This validates the new prompt
version's protocol compatibility, not whether the live model relies on recalled
evidence correctly.

## Remaining integration

Salience/recency/diversity reranking, related-goal graph expansion, direct links
from search hits into timeline events and a tokenizer-measured recall budget remain.
The full A9 matrix and A12 labeled paraphrase fixture are also outstanding. The
SciFact benchmark and current store tests do not establish those complete release
gates. The daemon HTTP integration test uses a deterministic subprocess.

The [live life-store report](probes/mlx-semantic-store.json) also passed with the
actual local encoder: two disposable lives, one scripted fictional reading,
hybrid search, identical results after restart, an empty unrelated life and
revocation filtering the old index before maintenance replaced it. Indexing and
load took 0.82 s; the query took 9.51 ms. Run `just live-semantic <config>` to
repeat it. With one work this checks integration, not ranking quality or
spontaneous model behavior.
