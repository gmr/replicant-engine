CREATE TABLE IF NOT EXISTS identity (
    life_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    creator_id TEXT NOT NULL,
    creator_name TEXT NOT NULL,
    original_seed TEXT NOT NULL,
    seed_digest TEXT NOT NULL,
    expanded_seed TEXT NOT NULL,
    visible_identity TEXT NOT NULL,
    creation_digest TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS lifecycle (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    lifecycle_status TEXT NOT NULL CHECK (lifecycle_status IN ('running', 'paused', 'removed')),
    epoch INTEGER NOT NULL CHECK (epoch >= 0),
    event_seq INTEGER NOT NULL DEFAULT 0,
    active_ms INTEGER NOT NULL DEFAULT 0,
    last_tick_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events (
    event_id TEXT PRIMARY KEY,
    event_seq INTEGER NOT NULL UNIQUE,
    observed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    active_ms INTEGER NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1,
    cause_id TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    audience TEXT NOT NULL CHECK (audience IN ('participant', 'observer')),
    event_kind TEXT NOT NULL,
    payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS commands (
    command_id TEXT PRIMARY KEY,
    request_digest TEXT NOT NULL,
    response TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS inbox (
    receipt_id TEXT PRIMARY KEY,
    sender_id TEXT NOT NULL,
    body TEXT NOT NULL,
    job_status TEXT NOT NULL CHECK (job_status IN ('pending', 'processing', 'done', 'cancelled')),
    claim_epoch INTEGER,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
-- One row per provider attempt for a receipt, in capture order. Reasoning and
-- rejected output are encrypted separately. aad_version 1 rows came from the
-- retired one-row-per-receipt `reasoning` table and keep their original AAD.
CREATE TABLE IF NOT EXISTS reasoning_attempts (
    attempt_id TEXT PRIMARY KEY,
    decision_id TEXT NOT NULL,
    outcome TEXT NOT NULL,
    captured_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    checkpoint_revision TEXT NOT NULL,
    template_version TEXT NOT NULL,
    aad_version INTEGER NOT NULL,
    segment_status TEXT NOT NULL,
    nonce BLOB,
    ciphertext BLOB,
    failure_code TEXT,
    failure_field TEXT,
    rejected_status TEXT,
    rejected_nonce BLOB,
    rejected_ciphertext BLOB
);
CREATE UNIQUE INDEX IF NOT EXISTS reasoning_attempts_committed
    ON reasoning_attempts (decision_id) WHERE outcome = 'committed';

CREATE TABLE IF NOT EXISTS work_reservations (
    reservation_id TEXT PRIMARY KEY,
    receipt_id TEXT NOT NULL REFERENCES inbox(receipt_id),
    epoch INTEGER NOT NULL,
    active_hour INTEGER NOT NULL,
    reserved_tokens INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX IF NOT EXISTS work_hour ON work_reservations(active_hour);
CREATE TABLE IF NOT EXISTS decisions (
    decision_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    epoch INTEGER NOT NULL,
    decision TEXT NOT NULL,
    usage TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE TABLE IF NOT EXISTS inbox_attempts (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    reservation_id TEXT NOT NULL,
    failure_count INTEGER NOT NULL DEFAULT 0,
    retry_after_active_ms INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS scheduled_wakes (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    wake_id TEXT NOT NULL UNIQUE,
    cause_id TEXT NOT NULL,
    due_active_ms INTEGER NOT NULL CHECK (due_active_ms >= 0)
);
CREATE TABLE IF NOT EXISTS wake_inputs (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    cause_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sleep_cycles (
    cycle_id TEXT PRIMARY KEY,
    decision_id TEXT NOT NULL REFERENCES inbox(receipt_id),
    started_active_ms INTEGER NOT NULL,
    due_active_ms INTEGER NOT NULL,
    ended_active_ms INTEGER,
    wake_reason TEXT,
    started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    ended_at TEXT,
    CHECK (due_active_ms > started_active_ms)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_open_sleep ON sleep_cycles ((1)) WHERE ended_active_ms IS NULL;
CREATE TABLE IF NOT EXISTS works (
    work_id TEXT PRIMARY KEY,
    revision TEXT NOT NULL,
    title TEXT NOT NULL,
    creator TEXT NOT NULL,
    provenance TEXT NOT NULL,
    body TEXT NOT NULL,
    granted INTEGER NOT NULL DEFAULT 1 CHECK (granted IN (0, 1))
);
CREATE TABLE IF NOT EXISTS encounters (
    encounter_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    work_id TEXT NOT NULL REFERENCES works(work_id),
    revision TEXT NOT NULL,
    active_ms INTEGER NOT NULL,
    origin TEXT NOT NULL DEFAULT 'read'
);
CREATE INDEX IF NOT EXISTS encounters_work ON encounters(work_id, revision);
CREATE TABLE IF NOT EXISTS encounter_pages (
    encounter_id TEXT PRIMARY KEY REFERENCES encounters(encounter_id),
    page INTEGER NOT NULL CHECK (page >= 1),
    page_count INTEGER NOT NULL CHECK (page_count >= page),
    start_byte INTEGER NOT NULL CHECK (start_byte >= 0),
    end_byte INTEGER NOT NULL CHECK (end_byte > start_byte)
);
CREATE TABLE IF NOT EXISTS opinions (
    opinion_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    assessment TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS opinion_versions (
    opinion_id TEXT PRIMARY KEY REFERENCES opinions(opinion_id),
    provisional INTEGER NOT NULL CHECK (provisional IN (0, 1)),
    revises TEXT UNIQUE REFERENCES opinions(opinion_id)
);
CREATE TABLE IF NOT EXISTS notebook_entries (
    entry_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    kind TEXT NOT NULL CHECK (kind IN ('note', 'margin_note', 'question')),
    body TEXT NOT NULL,
    encounter_id TEXT REFERENCES encounters(encounter_id),
    active_ms INTEGER NOT NULL,
    resolution TEXT,
    resolved_active_ms INTEGER,
    CHECK ((kind = 'margin_note') = (encounter_id IS NOT NULL)),
    CHECK ((resolution IS NULL) = (resolved_active_ms IS NULL)),
    CHECK (kind = 'question' OR resolution IS NULL)
);
CREATE INDEX IF NOT EXISTS notebook_encounter ON notebook_entries(encounter_id);
CREATE INDEX IF NOT EXISTS open_notebook_questions ON notebook_entries(active_ms)
    WHERE kind = 'question' AND resolution IS NULL;
CREATE TABLE IF NOT EXISTS reflections (
    reflection_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    body TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS reflection_sources (
    reflection_id TEXT NOT NULL REFERENCES reflections(reflection_id),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    PRIMARY KEY (reflection_id, encounter_id)
);
CREATE TABLE IF NOT EXISTS affect (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    valence REAL NOT NULL CHECK (valence BETWEEN -1 AND 1),
    arousal REAL NOT NULL CHECK (arousal BETWEEN 0 AND 1),
    curiosity_need REAL NOT NULL CHECK (curiosity_need BETWEEN 0 AND 1),
    updated_active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS appraisals (
    encounter_id TEXT PRIMARY KEY REFERENCES encounters(encounter_id),
    decision_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    active_ms INTEGER NOT NULL,
    appraisal TEXT NOT NULL,
    rule_version TEXT NOT NULL
);
INSERT OR IGNORE INTO affect (life_id, valence, arousal, curiosity_need, updated_active_ms)
SELECT life_id, json_extract(expanded_seed, '$.mood.baseline_valence'), json_extract(expanded_seed, '$.mood.baseline_arousal'), 0.5, active_ms
FROM identity JOIN lifecycle USING (life_id);
CREATE TABLE IF NOT EXISTS goals (
    goal_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    source_encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    work_id TEXT NOT NULL REFERENCES works(work_id),
    revision TEXT NOT NULL,
    intention TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'completed', 'abandoned', 'expired', 'revoked')),
    created_active_ms INTEGER NOT NULL,
    expires_active_ms INTEGER NOT NULL,
    max_encounter_rowid INTEGER NOT NULL,
    closed_active_ms INTEGER,
    completion_encounter_id TEXT REFERENCES encounters(encounter_id),
    reason TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS one_active_reading_goal ON goals(work_id) WHERE status = 'active';
CREATE TABLE IF NOT EXISTS rest (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    pressure REAL NOT NULL CHECK (pressure BETWEEN 0 AND 1),
    updated_active_ms INTEGER NOT NULL
);
INSERT OR IGNORE INTO rest (life_id, pressure, updated_active_ms)
SELECT life_id, 0.0, active_ms FROM identity JOIN lifecycle USING (life_id);
CREATE TABLE IF NOT EXISTS interruption_appraisals (
    cycle_id TEXT PRIMARY KEY REFERENCES sleep_cycles(cycle_id),
    decision_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    welcome REAL NOT NULL CHECK (welcome BETWEEN -1 AND 1),
    active_ms INTEGER NOT NULL,
    inputs TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS bedtime_opportunities (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    local_date TEXT NOT NULL,
    receipt_id TEXT NOT NULL REFERENCES inbox(receipt_id)
);
CREATE TABLE IF NOT EXISTS memory_state (
    encounter_id TEXT PRIMARY KEY REFERENCES encounters(encounter_id),
    stage TEXT NOT NULL DEFAULT 'short_term' CHECK (stage IN ('short_term', 'long_term', 'faded')),
    strength REAL NOT NULL DEFAULT 1 CHECK (strength BETWEEN 0 AND 1),
    strength_active_ms INTEGER NOT NULL,
    importance REAL NOT NULL DEFAULT 0.5 CHECK (importance BETWEEN 0 AND 1),
    deferrals INTEGER NOT NULL DEFAULT 0,
    last_review_active_ms INTEGER
);
INSERT OR IGNORE INTO memory_state (encounter_id, strength_active_ms)
SELECT encounter_id, active_ms FROM encounters;
CREATE TABLE IF NOT EXISTS sleep_reviews (
    cycle_id TEXT PRIMARY KEY REFERENCES sleep_cycles(cycle_id),
    receipt_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    input_cutoff INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'completed', 'deferred'))
);
CREATE TABLE IF NOT EXISTS sleep_review_items (
    cycle_id TEXT NOT NULL REFERENCES sleep_reviews(cycle_id),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    PRIMARY KEY (cycle_id, encounter_id)
);
CREATE TABLE IF NOT EXISTS dream_jobs (
    cycle_id TEXT PRIMARY KEY REFERENCES sleep_cycles(cycle_id),
    receipt_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'completed', 'declined', 'cancelled'))
);
CREATE TABLE IF NOT EXISTS dream_inputs (
    cycle_id TEXT NOT NULL REFERENCES dream_jobs(cycle_id),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    PRIMARY KEY (cycle_id, encounter_id)
);
CREATE TABLE IF NOT EXISTS dreams (
    dream_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    cycle_id TEXT NOT NULL UNIQUE REFERENCES sleep_cycles(cycle_id),
    scene TEXT NOT NULL,
    remembered TEXT,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dream_sources (
    dream_id TEXT NOT NULL REFERENCES dreams(dream_id),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    PRIMARY KEY (dream_id, encounter_id)
);
CREATE TABLE IF NOT EXISTS drafts (
    draft_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    latest_revision TEXT NOT NULL,
    created_active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS draft_revisions (
    revision TEXT PRIMARY KEY,
    draft_id TEXT NOT NULL REFERENCES drafts(draft_id),
    parent_revision TEXT REFERENCES draft_revisions(revision),
    decision_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    inspirations TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS draft_sources (
    revision TEXT NOT NULL REFERENCES draft_revisions(revision),
    encounter_id TEXT NOT NULL REFERENCES encounters(encounter_id),
    PRIMARY KEY (revision, encounter_id)
);
CREATE TABLE IF NOT EXISTS trait_state (
    target TEXT PRIMARY KEY,
    value REAL NOT NULL CHECK (value BETWEEN -1 AND 1),
    last_changed_day INTEGER
);
CREATE TABLE IF NOT EXISTS development_sets (
    evidence_hash TEXT PRIMARY KEY,
    decision_id TEXT NOT NULL UNIQUE REFERENCES inbox(receipt_id),
    supporting TEXT NOT NULL,
    conflicting TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS self_images (
    self_image_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    body TEXT NOT NULL,
    confidence REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    supporting TEXT NOT NULL,
    conflicting TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS graph_checkpoint (
    life_id TEXT PRIMARY KEY REFERENCES identity(life_id),
    event_seq INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    rule_version TEXT NOT NULL,
    last_error TEXT
);
CREATE TABLE IF NOT EXISTS current_needs (
    target TEXT PRIMARY KEY CHECK (target IN ('connection', 'mastery', 'expression', 'autonomy')),
    unmet_need REAL NOT NULL CHECK (unmet_need BETWEEN 0 AND 1),
    updated_active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS contact_boundaries (
    owner_id TEXT NOT NULL,
    peer_id TEXT NOT NULL,
    blocked INTEGER NOT NULL CHECK (blocked IN (0, 1)),
    PRIMARY KEY (owner_id, peer_id)
);
CREATE TABLE IF NOT EXISTS contact_mutes (
    owner_id TEXT NOT NULL,
    peer_id TEXT NOT NULL,
    muted INTEGER NOT NULL CHECK (muted IN (0, 1)),
    PRIMARY KEY (owner_id, peer_id)
);
CREATE TABLE IF NOT EXISTS contact_outbox (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    recipient_id TEXT NOT NULL,
    body TEXT NOT NULL,
    created_epoch INTEGER NOT NULL,
    dispatch_epoch INTEGER,
    status TEXT NOT NULL CHECK (status IN ('pending', 'delivered', 'cancelled'))
);
CREATE VIEW IF NOT EXISTS unmuted_inbox AS
SELECT i.* FROM inbox i WHERE NOT EXISTS (
    SELECT 1 FROM contact_mutes m JOIN identity l ON m.owner_id = l.life_id
    WHERE m.peer_id = i.sender_id AND m.muted = 1
) AND NOT EXISTS (
    SELECT 1 FROM contact_boundaries b JOIN identity l
    WHERE b.blocked = 1 AND ((b.owner_id = l.life_id AND b.peer_id = i.sender_id)
    OR (b.peer_id = l.life_id AND b.owner_id = i.sender_id))
);
CREATE TABLE IF NOT EXISTS acquaintances (
    peer_id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    route_id TEXT NOT NULL,
    introduced_by TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'inactive'))
);
CREATE TABLE IF NOT EXISTS introduction_offers (
    offer_id TEXT PRIMARY KEY,
    introducer_id TEXT NOT NULL,
    introducer_kind TEXT NOT NULL CHECK (introducer_kind IN ('human', 'replicant')),
    left_id TEXT NOT NULL,
    right_id TEXT NOT NULL,
    note TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'delivered', 'established', 'declined', 'cancelled', 'expired'))
);
CREATE UNIQUE INDEX IF NOT EXISTS one_pending_intro_pair ON introduction_offers(left_id, right_id) WHERE status IN ('pending', 'delivered');
CREATE TABLE IF NOT EXISTS invitations (
    invitation_id TEXT PRIMARY KEY,
    peer_id TEXT NOT NULL,
    peer_name TEXT NOT NULL,
    introducer_id TEXT NOT NULL,
    introducer_name TEXT NOT NULL,
    note TEXT NOT NULL,
    expires_active_ms INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'accepted', 'declined', 'established', 'cancelled', 'expired'))
);
CREATE TABLE IF NOT EXISTS contact_proactive (
    peer_id TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1))
);
CREATE TABLE IF NOT EXISTS contact_revisions (
    peer_id TEXT PRIMARY KEY,
    block_revision INTEGER NOT NULL DEFAULT 0,
    proactive_revision INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS peer_outbox (
    receipt_id TEXT PRIMARY KEY REFERENCES contact_outbox(receipt_id),
    route_id TEXT NOT NULL,
    target_block_revision INTEGER NOT NULL,
    target_proactive_revision INTEGER NOT NULL,
    exchange_id TEXT NOT NULL,
    hop INTEGER NOT NULL CHECK(hop BETWEEN 1 AND 6),
    approach_reason TEXT
);
CREATE TABLE IF NOT EXISTS peer_inbox (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    source_life_id TEXT NOT NULL,
    source_receipt_id TEXT NOT NULL,
    route_id TEXT NOT NULL,
    exchange_id TEXT NOT NULL,
    hop INTEGER NOT NULL CHECK(hop BETWEEN 1 AND 6),
    source_active_ms INTEGER NOT NULL,
    source_block_revision INTEGER NOT NULL,
    UNIQUE(source_life_id, source_receipt_id)
);
CREATE TABLE IF NOT EXISTS peer_exchanges (
    peer_id TEXT PRIMARY KEY,
    exchange_id TEXT NOT NULL,
    hop INTEGER NOT NULL,
    last_message_active_ms INTEGER NOT NULL,
    last_approach_active_ms INTEGER,
    reason_hash TEXT
);
CREATE TABLE IF NOT EXISTS share_permissions (
    permission_id TEXT PRIMARY KEY,
    recipient_id TEXT NOT NULL,
    work_id TEXT NOT NULL REFERENCES works(work_id),
    revision TEXT NOT NULL,
    purpose TEXT NOT NULL,
    allowed_use TEXT NOT NULL,
    policy_id TEXT NOT NULL,
    active INTEGER NOT NULL CHECK(active IN (0,1))
);
CREATE TABLE IF NOT EXISTS share_outbox (
    receipt_id TEXT PRIMARY KEY REFERENCES contact_outbox(receipt_id),
    permission_id TEXT NOT NULL REFERENCES share_permissions(permission_id),
    snapshot TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS shared_copies (
    work_id TEXT PRIMARY KEY REFERENCES works(work_id),
    delivery_receipt TEXT NOT NULL UNIQUE REFERENCES peer_inbox(receipt_id),
    sender_id TEXT NOT NULL,
    purpose TEXT NOT NULL,
    allowed_use TEXT NOT NULL,
    content_hash TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS introduction_fences (
  offer_id TEXT PRIMARY KEY REFERENCES introduction_offers(offer_id),
  snapshot TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS relationships (
    participant_id TEXT PRIMARY KEY,
    trust REAL NOT NULL CHECK(trust BETWEEN -1.0 AND 1.0),
    affection REAL NOT NULL CHECK(affection BETWEEN -1.0 AND 1.0),
    attachment REAL NOT NULL CHECK(attachment BETWEEN 0.0 AND 1.0),
    updated_active_ms INTEGER NOT NULL,
    last_experience_active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS relationship_appraisals (
    evidence_kind TEXT NOT NULL CHECK(evidence_kind IN ('message','introduction')),
    evidence_id TEXT NOT NULL,
    participant_id TEXT NOT NULL REFERENCES relationships(participant_id),
    receipt_id TEXT NOT NULL,
    trust_delta REAL NOT NULL,
    affection_delta REAL NOT NULL,
    attachment_delta REAL NOT NULL,
    reason TEXT NOT NULL,
    active_ms INTEGER NOT NULL,
    rule_version TEXT NOT NULL,
    PRIMARY KEY(evidence_kind,evidence_id)
);
CREATE TABLE IF NOT EXISTS semantic_generation (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    snapshot TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS recall_contexts (
    reservation_id TEXT PRIMARY KEY REFERENCES work_reservations(reservation_id),
    receipt_id TEXT NOT NULL REFERENCES inbox(receipt_id),
    epoch INTEGER NOT NULL,
    provenance TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS creator_chat_summary (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    through_seq INTEGER NOT NULL CHECK (through_seq > 0),
    body TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS creator_chat_fts USING fts5(body, content='');
CREATE TABLE IF NOT EXISTS creator_chat_index_cursor (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    through_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS conversation_memory_cursor (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    through_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS conversation_memory_review_jobs (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    first_seq INTEGER NOT NULL REFERENCES events(event_seq),
    through_seq INTEGER NOT NULL REFERENCES events(event_seq),
    CHECK (first_seq <= through_seq)
);
CREATE TABLE IF NOT EXISTS conversation_memories (
    answer_seq INTEGER PRIMARY KEY REFERENCES events(event_seq),
    question_seq INTEGER REFERENCES events(event_seq),
    statement TEXT NOT NULL,
    evidence_quote TEXT NOT NULL,
    cues TEXT NOT NULL,
    supersedes INTEGER UNIQUE REFERENCES conversation_memories(answer_seq)
);
CREATE TABLE IF NOT EXISTS inbox_active_time (
    receipt_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    enqueued_active_ms INTEGER NOT NULL
);
INSERT OR IGNORE INTO inbox_active_time
SELECT i.receipt_id, COALESCE(
    (SELECT MIN(active_ms) FROM events e WHERE e.cause_id=i.receipt_id),
    (SELECT active_ms FROM lifecycle)
) FROM inbox i;
CREATE TRIGGER IF NOT EXISTS inbox_record_active_time AFTER INSERT ON inbox
BEGIN
    INSERT INTO inbox_active_time SELECT NEW.receipt_id, active_ms FROM lifecycle;
END;
CREATE TABLE IF NOT EXISTS creator_reply_contexts (
    reservation_id TEXT PRIMARY KEY REFERENCES work_reservations(reservation_id),
    through_seq INTEGER NOT NULL REFERENCES events(event_seq)
);
CREATE TABLE IF NOT EXISTS creator_reply_state (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    stale_attempts INTEGER NOT NULL,
    retry_after_active_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS conversation_commitments (
    commitment_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    body TEXT NOT NULL,
    created_active_ms INTEGER NOT NULL,
    updated_active_ms INTEGER NOT NULL,
    closed_active_ms INTEGER
);
-- One recall plan per claimed receipt and epoch. A valid plan is reused by
-- retries and rebuilt requests; a fallback row records why planning failed.
CREATE TABLE IF NOT EXISTS recall_plans (
    receipt_id TEXT NOT NULL REFERENCES inbox(receipt_id),
    epoch INTEGER NOT NULL,
    status TEXT NOT NULL,
    plan TEXT,
    rejection TEXT,
    planned_active_ms INTEGER NOT NULL,
    latency_ms INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    attempted INTEGER NOT NULL,
    logged INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (receipt_id, epoch)
);
-- Consecutive conversation-memory review deadline failures and the next
-- active time a review may be claimed.
CREATE TABLE IF NOT EXISTS conversation_review_backoff (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    deadline_failures INTEGER NOT NULL,
    retry_after_active_ms INTEGER NOT NULL
);
-- Scheduling state of an open commitment. A missing row means normal
-- priority, never attended.
CREATE TABLE IF NOT EXISTS commitment_agenda (
    commitment_id TEXT PRIMARY KEY REFERENCES conversation_commitments(commitment_id),
    priority TEXT NOT NULL DEFAULT 'normal' CHECK (priority IN ('high', 'normal', 'low', 'rule')),
    attended_active_ms INTEGER
);
-- Earlier text of revised entries, and deletions. A deleted entry keeps its row
-- and text, so removing its 'deleted' row here restores it.
CREATE TABLE IF NOT EXISTS notebook_history (
    decision_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    entry_id TEXT NOT NULL REFERENCES notebook_entries(entry_id),
    change TEXT NOT NULL CHECK (change IN ('revised', 'deleted')),
    body TEXT NOT NULL,
    active_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS notebook_history_entry ON notebook_history(entry_id);
CREATE VIEW IF NOT EXISTS live_notebook AS
    SELECT n.rowid AS rowid, n.* FROM notebook_entries n
    WHERE NOT EXISTS (SELECT 1 FROM notebook_history h WHERE h.entry_id=n.entry_id AND h.change='deleted');
-- A project is a commitment (its aim) with an end and steps. The step that
-- finishes it has no next step, and its progress is the outcome.
CREATE TABLE IF NOT EXISTS projects (
    project_id TEXT PRIMARY KEY REFERENCES conversation_commitments(commitment_id),
    done_when TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_steps (
    step_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    progress TEXT,
    next_step TEXT,
    active_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS project_steps_project ON project_steps(project_id);
-- Abilities that a life asked for. An approval adds no ability by itself.
CREATE TABLE IF NOT EXISTS tool_requests (
    request_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    capability TEXT NOT NULL,
    reason TEXT NOT NULL,
    example TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'approved', 'declined')),
    answer TEXT,
    active_ms INTEGER NOT NULL
);
-- Public web feeds that a life follows. The key of an item prevents a second
-- notice, so items stay here.
CREATE TABLE IF NOT EXISTS feeds (
    feed_id TEXT PRIMARY KEY REFERENCES inbox(receipt_id),
    url TEXT NOT NULL,
    reason TEXT NOT NULL,
    title TEXT,
    status TEXT NOT NULL DEFAULT 'not_checked_yet',
    checked_wall_ms INTEGER,
    closed_active_ms INTEGER
);
CREATE TABLE IF NOT EXISTS feed_items (
    feed_id TEXT NOT NULL REFERENCES feeds(feed_id),
    item_key TEXT NOT NULL,
    title TEXT NOT NULL,
    link TEXT NOT NULL,
    summary TEXT NOT NULL,
    active_ms INTEGER NOT NULL,
    PRIMARY KEY (feed_id, item_key)
);
PRAGMA user_version = 41;
