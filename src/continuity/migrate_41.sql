-- Schema 41: a commitment can have priority 'rule'. A rule stays open but gets
-- no agenda turns. SQLite cannot change a CHECK, so the table is rebuilt.
CREATE TABLE commitment_agenda_41 (
    commitment_id TEXT PRIMARY KEY REFERENCES conversation_commitments(commitment_id),
    priority TEXT NOT NULL DEFAULT 'normal' CHECK (priority IN ('high', 'normal', 'low', 'rule')),
    attended_active_ms INTEGER
);
INSERT INTO commitment_agenda_41 SELECT commitment_id, priority, attended_active_ms FROM commitment_agenda;
DROP TABLE commitment_agenda;
ALTER TABLE commitment_agenda_41 RENAME TO commitment_agenda;
