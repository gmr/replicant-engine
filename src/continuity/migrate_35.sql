-- Schema 35: move rows from the retired one-row-per-receipt reasoning table.
-- They keep their original AAD as aad_version 1. The empty table stands in
-- when a store never created it.
CREATE TABLE IF NOT EXISTS reasoning (
    decision_id TEXT PRIMARY KEY,
    captured_at TEXT NOT NULL,
    checkpoint_revision TEXT NOT NULL,
    template_version TEXT NOT NULL,
    segment_status TEXT NOT NULL,
    nonce BLOB,
    ciphertext BLOB
);
INSERT OR IGNORE INTO reasoning_attempts (attempt_id, decision_id, outcome, captured_at,
    checkpoint_revision, template_version, aad_version, segment_status, nonce, ciphertext)
SELECT decision_id, decision_id, 'committed', captured_at, checkpoint_revision,
    template_version, 1, segment_status, nonce, ciphertext FROM reasoning;
DROP TABLE reasoning;
