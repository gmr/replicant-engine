# Per-life graph projection

The daemon now derives a private Grafeo graph from each life's SQLite journal.
Use `graph`, `graph <node-id>` and `graph-at <journal-sequence>` in the TUI after
selecting a life. `status.graph` reports checkpoint progress and failures.
`rebuild-graph` is an operator command that discards and reconstructs derived
state; it does not reserve inference or repeat effects.

`just acceptance` includes current and historical graph inspection in the reading
scenario. The [retained result](probes/m2-reading-continuity.json) records both
opinions, the earlier view, zero projection lag and an identical rebuild.

## Projection and recovery

Life schema 17 adds a checkpoint. Current `graph-v2` projects life, creator, granted work,
encounter, opinion, reflection, remembered dream, goal/outcome, draft revision,
memory review and development records. Typed edges preserve source events and
ownership. Directional contact blocks and mutes, current opinions, source access and active goals have validity
intervals in journal sequence space. Previous opinions remain inspectable;
revising an opinion does not rewrite its history. Draft nodes expose revision
metadata and provenance, not a second copy of draft bodies. Dreams retain only
the remembered fragment and explicit non-independent provenance.

`graph-v2` adds independent TRUSTS, AFFECTION and ATTACHMENT intervals, including
numeric judgment values and appraisal evidence. CREATED_BY stays immutable when
trust changes. Existing `graph-v1` snapshots require `rebuild-graph`; the private
SQLite journal remains available throughout.

The worker applies at most 100 events per life in each maintenance pass. Native
graph work runs outside SQLite transactions. A private temporary snapshot is
fsynced and atomically renamed before the epoch-fenced SQLite checkpoint advances.
After a crash between those steps, the snapshot's owner, rule version, sequence
and final event ID are checked against the authoritative journal. Replaying the
projection never re-executes decisions or external effects. Missing snapshots
rebuild from zero. Corrupt, foreign or incompatible snapshots fail closed and
require the operator rebuild command. Recall continues using authoritative SQL.

SQLite remains authoritative for lifecycle and epochs. Graph metadata cannot
resume a paused or removed life or authorize an action. This first implementation
copies the native snapshot for each batch; large-history throughput and storage
limits still require the M6 measurements.

## Inspection and limits

`GET /v1/replicants/{id}/graph` is scoped to observers and operators. Optional
`node` selects one-hop expansion; `at` selects a projected journal sequence.
Results contain at most 100 nodes and 200 edges, with `truncated` when bounded.
An edge endpoint can be outside the bounded node list; expand its logical ID to
inspect it. Validity end values can describe a later closing event in historical
views. These are audit views of retained history, not reconstructed model prompts.

Reads open native snapshots read-only and do not create files, events, inference
reservations or memory reinforcement. No arbitrary graph query is accepted.
Private reasoning, raw provider notes, messages and full source texts are not
projected. Revoked source access is closed, while authorized historical observer
records remain, as in the journal; graph inspection is not a purge interface.

`POST /v1/operator/replicants/{id}/graph/rebuild` requires operator scope and
rebuilds through a captured journal sequence. It is safe to repeat and remains
independent of provider responsiveness. Status checkpoint progress is advisory;
graph reads separately validate the snapshot before returning data.

Tests cover historical opinion changes, source links across domain features,
read-only file bytes, HTTP scope, foreign-file rejection, missing-file recovery,
a graph ahead of its SQL checkpoint, multi-batch projection with new entities and
deterministic rebuilds. Semantic embeddings, hybrid retrieval, general belief
consolidation and graph-driven model recall are still pending. The API explicitly
reports `semantic_available: false`.
