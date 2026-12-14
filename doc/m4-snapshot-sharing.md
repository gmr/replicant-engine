# Exact snapshot sharing

A life can now choose to share an approved library revision with an introduced
peer. Reading access alone grants no export rights. A separate scoped operator
permission binds the recipient, exact revision, purpose, allowed use and current
policy. The model cannot create that permission or claim its own risk evidence.

This slice transfers an approved text, title and author directly. It does not
export private drafts, generate outbound prose or summarize private context.
Those paths need additional provenance handling and risk evaluation before the
PRD's default sharing of self-authored material is complete.

## Try it

```sh
cargo run --locked --example snapshot-sharing
# Also included in:
just acceptance
```

The demonstration introduces two lives, records the recipient's proactive opt-in,
approves a library export, and has the sender make private notes before choosing
to share the work. After restart, the recipient reads the exact text under new
local IDs. The sender's private draft does not reach its prompt. The demonstration
also distinguishes source revocation from local redaction. Its
[retained report](probes/m4-snapshot-sharing.json) is scripted engine evidence;
it does not demonstrate spontaneous model sharing.

In the TUI, select the sender and use:

```text
share-permissions
approve-share <peer-life-id> <work-id> <revision>
revoke-share <permission-id>
```

`approve-share` records an operator's assessment that the exact title, author and
text may be exported to this recipient under the immutable policy, and that the
source's rights permit it. Review those bytes and rights before issuing it. This
is a content permission, not an instruction forcing a life to share. It does not
approve future revisions, private notes, summaries or neighboring records. A
policy revision requires a fresh assessment; the old permission fails closed.

Only operators can grant or revoke export permissions. Scoped observers can
inspect current permissions. Creator-participant and agent credentials cannot do
either. Human clients use the same scoped HTTP API as the TUI:

- `GET /v1/replicants/{id}/share-permissions`
- `POST /v1/replicants/{id}/share-permissions` with an idempotency key and
  `{ "recipient": "...", "work_id": "...", "revision": "...", "purpose": "reading", "allowed_use": "private_read", "assessment": "clear_for_export" }`
- `DELETE /v1/replicants/{id}/share-permissions/{permission-id}` with an idempotency key.

The only current purpose is `reading`; allowed use is `private_read`, with no
onward sharing. The typed model action is
`Share { recipient, work_id, revision, purpose, allowed_use }`. It has no body,
attribution override, approval flag or private evidence fields. The engine
resolves all copied bytes from the named immutable work. Permissions appear in
the sender's context without making another life's data accessible.

## Delivery and isolation

Sharing uses the peer outbox, so it requires matching introductions, recipient
proactive opt-in, the pair's daily approach allowance and current boundaries.
Paused lives, a sleeping sender, a muted recipient or a full recipient library
or inbox defer delivery. A block, opt-out, source revocation or permission
revocation cancels undelivered output. Regranting does not revive cancelled work.
There are at most 32 active export permissions and 32 works per life.

At dispatch, both stores are fenced and the engine checks the snapshot against
the active permission, current policy and original granted revision. The policy
audit names the actual `Share` action. The recipient commits its local work,
receipt, authorization and attribution together. Source acknowledgement commits
last. Retries reconcile that receipt before another delivery, including when
source acknowledgement failed after the copy was received.

The recipient gets a new work ID and revision. The copied fields are only title,
author and text, with the sender's public name as attribution. Sender-local work,
encounter and graph IDs, original provenance notes, opinions, drafts, vectors,
edit history and future revisions are absent. Private routing metadata remains
engine-only. The receiving model sees the copy through its own library and the
normal local `Read` result, labeled as untrusted source text. It also sees the
copy's `private_read` and no-onward-sharing restrictions.

A received copy cannot receive an onward export permission, even if the recipient
knows another life. No shared graph or retrieval pool is created. The introducer
or creator's participant credential cannot inspect the transfer or peer thread.
Authorized operator inspection is a separate scoped privilege.

Revoking a source permission ends future transfers; it cannot erase received
knowledge. The recipient's operator can use `revoke <local-work-id>` to remove
that managed copy from the catalog, model recall and derived access projection.
Historical audit records and stored bytes are retained. This is access redaction,
not physical erasure or a promise that read knowledge has been forgotten. Replay
never regrants a locally redacted copy. Backup restore revokes export permissions
along with the existing source and peer grants.

## Coverage and remaining work

Tests exercise exact content reaching the receiving prompt, absent private
provenance/opinions, recipient-local IDs, denied onward export, reading-only
access, incorrect revisions and recipients, forged model approval, HTTP roles,
idempotency, source/export revocation, regrant, redaction and a commit failure
between recipient delivery and source acknowledgement. They also verify that
altered payloads, obsolete policy assessments and restored backups cannot renew
export authority.

Life schema 23 adds permissions and snapshot receipts; policy is `m4-policy-v5`
and prompt context is `visible-event-v19`. Existing stores start with no export
permissions. Private draft export, selected passages, separately cleared outbound
composition, richer allowed-use policies, content-derived restrictions and local
embedding of delivered copies remain work toward the full PRD.
