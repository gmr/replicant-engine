# Backup and restore

This M6 slice provides encrypted, per-life backups and an explicit restore into a
new store. It does not complete M6's paired experiment, sustained unattended run,
performance report or full replay suite.

Run `cargo run --locked --example backup-restore` or `just acceptance` for a
fully disposable demonstration. The [retained result](probes/m6-backup-restore.json)
checks draft equality, preserved active time and per-life reservations, rejected
old credentials, a paused restored life and graph rebuild without inference.

## Operator workflow

Pause the selected life in the TUI, then stop the foreground daemon. The CLI takes
the same exclusive store lock as the daemon. These filesystem commands require
local operator access; no model tool or HTTP route can invoke them.

```sh
just backup-key /private/operator-keys/backup.key
just backup <life-id> /private/backups/life.rebackup /private/operator-keys/backup.key
# An optional fourth argument selects a store other than data/engine.
```

Create the parent directories beforehand. Key and archive creation refuse to
overwrite existing files. Archive one life at a time. The life must be paused;
backup does not pause it implicitly or append a domain event.

Keep the backup key and the source store's `reasoning.key` separately from the
archive. The archive contains neither key. Both are required for this version of
restore, even when no reasoning segments have been captured. Losing the backup
key makes the archive unreadable. Losing the reasoning key prevents restoration
of its separately encrypted reasoning. Protect the reasoning key as a host-level
secret; it is not a per-life sharing credential.

```sh
just restore /private/backups/life.rebackup /private/operator-keys/backup.key \
    /private/operator-keys/reasoning.key data/restored
just initialize data/restored data/restored-operator.token
just daemon data/restored
# Another terminal:
just tui http://127.0.0.1:8080 data/restored-operator.token
```

The destination must not exist, including an empty directory. Restore never
merges into or replaces an existing store. Stop using the old store before
cutover; this command creates an isolated recovery store, not a second active
instance. An already removed original remains removed. Restoring an older backup
is a separate explicit operator decision and still leaves the restored life
paused. No backup is automatically discovered or restored at startup.

In the new TUI, select the restored ID and inspect its state. Regrant the sources
you approve using fresh command IDs, then explicitly `resume` when ready. Pending
inputs, deferred contact deliveries, scheduled wakes, reviews and dreams from the archive are cancelled or
deferred; restore does not repeat those operations. A new message can supply the
next opportunity. The original completed journal, drafts, memories, goals,
identity, traits, active time and per-life budget reservations remain retained.

## Purge

`remove` only tombstones a life; its files stay. To erase one life from disk, stop
the daemon and run `just purge <name-or-life-id>`. It asks for confirmation, then
deletes `lives/<id>/` and the life's projection, single-life credentials and Brave
search receipts in `host.sqlite`. A name must match exactly one life. Messages the
life sent to peers stay in their stores, and existing backups still contain it.

## Format and guarantees

Format 1 uses AES-256-GCM with a random nonce and an authenticated format header.
An encrypted manifest records the life ID, epoch, journal sequence, engine limits,
policy identifier, SHA-256 database digest and reasoning-key fingerprint. The
payload is a SQLite `VACUUM INTO` snapshot, including committed WAL contents.
Artifacts, drafts and other current authoritative content live in that database.
The initial size limit is 512 MiB per SQLite snapshot; larger archives are refused.
This limit and whole-file encryption need revisiting for larger deployments.

Archives omit other lives, host credentials, shared routing state and derived
graph files. Restore validates authentication, hashes, keys, identity, lifecycle,
journal continuity, SQLite integrity and foreign keys before publishing anything.
The restored host is fresh; host-wide reservation history is not imported from
other lives. Engine limits and the selected life's reservations are preserved.

Restoration increments the epoch, retains pause, cancels unfinished dispatch,
closes an open sleep without advancing active time and revokes source grants.
Revocations and an `operator_restored` event are appended to the journal. Existing
idempotency records remain, so new regrant requests must use new keys. The running
compiled policy remains authoritative; an archived policy ID is audit metadata,
not executable policy. Old credentials do not authenticate against the new host.
Reasoning remains encrypted and requires a newly issued reasoning-role credential
for audited access; an operator credential alone cannot read it.

Files are owner-only and prepared in a private sibling staging directory. macOS
and Linux use an exclusive atomic directory rename, so two competing restores
cannot replace each other, even with an empty destination. Data and directory
entries are synced before publication. A failure before publication leaves no
usable destination; an interrupted process can leave a private temporary staging
directory, which is not auto-opened. The graph is rebuilt separately from the
retained journal and does not redispatch effects or call inference.

Automated tests cover scope and paused-state requirements, overwrite refusal,
wrong keys, tampering, concurrent publication, per-life isolation, private canaries,
reasoning access, original removal, cancelled pending input, grant revocation,
preserved reservations and graph recovery. Actual power-loss testing, large-store
benchmarks, historical schema archives and sustained live-model recovery are
still unverified.

Restoring also cancels pending introductions and invitations and deactivates peer
acquaintances. Historical events remain inspectable, but peer access requires
fresh consent; an archived route never reactivates contact.
