# Private writing and immutable revisions

This is a bounded initial writing slice supporting M3's dream-to-draft scenario
and part of M5. It does not implement sharing, feedback, general creative goals,
research, OKF or capability requests. Live probes have produced first-wake private
drafts; the new writing-completion loop has not yet been verified with the model.

Run `cargo run --locked --example dream-writing` or `just acceptance`. A scripted
life reads, sleeps, reviews, dreams, wakes and writes a private draft. A scheduled
follow-up revises it after restart. The [report](probes/m5-dream-writing.json)
records two immutable revisions, a retained dream inspiration link, two restarts,
no messages and a final wait.

## Decisions and storage

Life schema 15 and prompt `visible-event-v12` add two waking actions:

- `create {title, body, inspirations}` starts a private draft.
- `revise {draft_id, base_revision, title, body, inspirations}` appends a revision
  only when `base_revision` is still current.

Each inspiration is `{kind: "encounter" | "dream", id}`. An original draft may
have no inspiration links. Supplied links must identify granted, currently
eligible encounters or remembered dreams in this life. Dreams retain their origin
and are inspiration, never independent evidence that anything happened.

Titles are at most 128 bytes and bodies at most 8192 bytes. Each life can hold 32
drafts with 16 revisions each. A proposal may add at most eight distinct links;
its accumulated inspiration and source sets are capped at 32. Revision IDs are
SHA-256 hashes of the draft, parent, content and complete inspiration set. Parents
and old content are immutable. Replaying a completed decision does not add a
revision. A stale base is held by policy rather than overwriting newer work.

Revisions inherit all parent inspiration links and underlying encounter
restrictions. Omitting a link cannot launder it away. Source revocation fences
pending work and removes restricted drafts from ordinary draft views. Source
expiry also removes the draft from passive model context; a draft cannot restore
forgotten details through a summary. An authorized observer can inspect historical
drafts while their source grants remain active. Explicit rereading of an otherwise
forgotten draft is not implemented yet.

A committed create or revise action now schedules one coalesced completion wake,
labeled `draft_completed`, in the same transaction as the revision. If the decision
specifies a follow-up delay, that delay is respected; otherwise the completion is
immediately eligible. It consumes the normal inference budget and obeys pause,
sleep and queue boundaries. Replaying the decision does not add another wake.
The next context includes eligible private drafts through the existing bounded,
source-checked view. The life may revise, pursue another interest or wait; a wait
without a next wake schedules nothing. Revoking an inspiration source cancels
scheduled or queued writing-completion cues and fences in-flight work.

Creation and revision pass the existing policy and authoritative epoch checks.
They commit content, parent links, source links and an audit atomically. No draft
is sent to another participant. Sleeping tasks cannot write drafts; a remembered
dream can inspire writing only in a fresh waking decision. General natural-language
harm assessment remains an existing engine limitation.

## Inspection

The TUI uses the same scoped HTTP routes as other clients:

| Command | Route | Result |
| --- | --- | --- |
| `drafts` | `GET /v1/replicants/{id}/drafts` | Latest private revisions, at most 32. |
| `draft <id>` | `GET /v1/replicants/{id}/drafts/{draft}` | Up to 16 immutable revisions, newest first. |

Operator and observer roles with the life scope can inspect; participant access
and other-life credentials are denied. Reads create no events, wake no life and
expose no provider notes. Results label content as `authored_draft`, audience
`private`, and `independent_evidence: false`. Model context receives at most four
eligible latest revisions within an 8192-byte bound. Drafts are not ordinary
encounter evidence and cannot establish goal completion or factual beliefs.

Tests cover dream inspiration, restart, immutable parents, stale-base rejection,
source inheritance/revocation, lifecycle fencing, read-only HTTP views, scoped
access, provider-note exclusion and forgotten-source exclusion. Sharing,
permissions for external audiences, creative goals, deliberate rereading and
feedback remain future work.
