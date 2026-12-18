//! Deliberate private notebook recall and page-anchored notes.
use super::*;
use crate::policy::{MAX_NOTE_BYTES as NOTE_BYTES, NotebookAction};

const SEARCH_BYTES: usize = 256;
const LIST_PAGE: i64 = 20;
const LOOKUP_TURNS: i64 = 12;

fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit
}

pub(super) fn excerpt(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(bytes.min(text.len()))]
}

pub(super) fn elapsed(now: i64, then: i64) -> String {
    let minutes = now.saturating_sub(then).max(0) / 60_000;
    let (value, unit) = match minutes {
        0 => return "less than a minute".into(),
        1..=59 => (minutes, "minute"),
        60..=1439 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{value} {unit}{}", if value == 1 { "" } else { "s" })
}

/// A stored UTC time as the life's local time.
pub(super) fn local_time(zone: chrono_tz::Tz, utc: Option<String>) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(&utc?).ok()?;
    Some(at.with_timezone(&zone).format("%Y-%m-%d %H:%M").to_string())
}

fn terms(query: &str) -> Vec<String> {
    query
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(16)
        .map(str::to_lowercase)
        .collect()
}

impl Store {
    pub(super) async fn life_zone(tx: &mut Transaction<'_, Sqlite>) -> Result<chrono_tz::Tz> {
        let zone: String = sqlx::query_scalar(
            "SELECT json_extract(expanded_seed,'$.sleep.timezone') FROM identity",
        )
        .fetch_one(&mut **tx)
        .await?;
        zone.parse().map_err(|_| Error::Invalid)
    }

    pub(super) async fn notebook_evidence(
        tx: &mut Transaction<'_, Sqlite>,
        action: &NotebookAction,
    ) -> Result<Option<Vec<String>>> {
        match action {
            NotebookAction::Write { body } | NotebookAction::OpenQuestion { body } => {
                Ok(valid_text(body, NOTE_BYTES).then(Vec::new))
            }
            NotebookAction::SetCommitment { body, .. } => {
                Ok(valid_text(body, NOTE_BYTES).then(Vec::new))
            }
            NotebookAction::ReviseCommitment {
                commitment_id,
                body,
                ..
            } => Ok((valid_text(body, NOTE_BYTES)
                && Self::commitment_open(tx, commitment_id).await?)
                .then(Vec::new)),
            NotebookAction::CloseCommitment { commitment_id } => {
                Ok(Self::commitment_open(tx, commitment_id)
                    .await?
                    .then(Vec::new))
            }
            NotebookAction::StartProject {
                aim,
                done_when,
                next_step,
                ..
            } => Ok([aim, done_when, next_step]
                .iter()
                .all(|text| valid_text(text, NOTE_BYTES))
                .then(Vec::new)),
            NotebookAction::ProjectStep {
                project_id,
                progress,
                next_step,
                ..
            } => Ok((valid_text(progress, NOTE_BYTES)
                && valid_text(next_step, NOTE_BYTES)
                && Self::project_open(tx, project_id).await?)
                .then(Vec::new)),
            NotebookAction::FinishProject {
                project_id,
                outcome,
            } => Ok((valid_text(outcome, NOTE_BYTES)
                && Self::project_open(tx, project_id).await?)
                .then(Vec::new)),
            NotebookAction::FollowFeed { url, reason } => Ok((valid_text(reason, 1024)
                && crate::openai_fetch::public_url(url).is_some()
                && Self::feed_can_be_added(tx, url).await?)
                .then(Vec::new)),
            NotebookAction::UnfollowFeed { feed_id } => {
                Ok(Self::feed_open(tx, feed_id).await?.then(Vec::new))
            }
            // A draft that can be shown is a message by now.
            NotebookAction::ShowDraft { .. } => Ok(None),
            NotebookAction::RequestTool {
                capability,
                reason,
                example,
            } => Ok(([capability, reason, example]
                .iter()
                .all(|text| valid_text(text, super::tool_requests::MAX_TEXT_BYTES))
                && !Self::tool_request_waits(tx, capability).await?)
                .then(Vec::new)),
            NotebookAction::Search { query } => {
                Ok((valid_text(query, SEARCH_BYTES) && !terms(query).is_empty()).then(Vec::new))
            }
            NotebookAction::Open { entry_id } => {
                Ok(Uuid::parse_str(entry_id).is_ok().then(Vec::new))
            }
            NotebookAction::List { page } => Ok((*page != Some(0)).then(Vec::new)),
            NotebookAction::Revise { entry_id, body } => Ok((valid_text(body, NOTE_BYTES)
                && Self::entry_editable(tx, entry_id).await?)
                .then(Vec::new)),
            NotebookAction::Delete { entry_id } => {
                Ok(Self::entry_editable(tx, entry_id).await?.then(Vec::new))
            }
            NotebookAction::MarginNote { encounter_id, body } => {
                let available: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM encounters JOIN works USING (work_id, revision)
                     WHERE encounter_id=? AND granted=1)",
                )
                .bind(encounter_id)
                .fetch_one(&mut **tx)
                .await?;
                Ok((available && valid_text(body, NOTE_BYTES)).then(|| vec![encounter_id.clone()]))
            }
            NotebookAction::ResolveQuestion {
                entry_id,
                resolution,
            } => {
                let open: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM live_notebook
                     WHERE entry_id=? AND kind='question' AND resolution IS NULL)",
                )
                .bind(entry_id)
                .fetch_one(&mut **tx)
                .await?;
                Ok((open && valid_text(resolution, NOTE_BYTES)).then(Vec::new))
            }
        }
    }

    /// Replace a short ID with the full ID when exactly one entry matches. A
    /// life often writes the first 8 characters, alone or padded with zeros.
    /// Any other ID stays as it is, and the usual checks refuse it.
    pub(super) async fn expand_notebook_id(
        tx: &mut Transaction<'_, Sqlite>,
        action: &mut NotebookAction,
    ) -> Result<()> {
        let (NotebookAction::Open { entry_id: id }
        | NotebookAction::Revise { entry_id: id, .. }
        | NotebookAction::Delete { entry_id: id }
        | NotebookAction::ResolveQuestion { entry_id: id, .. }
        | NotebookAction::ReviseCommitment {
            commitment_id: id, ..
        }
        | NotebookAction::CloseCommitment { commitment_id: id }
        | NotebookAction::ShowDraft { draft_id: id, .. }
        | NotebookAction::UnfollowFeed { feed_id: id }
        | NotebookAction::ProjectStep { project_id: id, .. }
        | NotebookAction::FinishProject { project_id: id, .. }) = action
        else {
            return Ok(());
        };
        let short = id
            .strip_suffix("-0000-0000-0000-000000000000")
            .unwrap_or(id);
        if !(8..36).contains(&short.len())
            || !short.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        {
            return Ok(());
        }
        let matches: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM (SELECT entry_id AS id FROM live_notebook
                 UNION SELECT reflection_id FROM reflections
                 UNION SELECT opinion_id FROM opinions
                 UNION SELECT draft_id FROM drafts
                 UNION SELECT feed_id FROM feeds
                 UNION SELECT commitment_id FROM conversation_commitments)
             WHERE id LIKE ? || '%' LIMIT 2",
        )
        .bind(short)
        .fetch_all(&mut **tx)
        .await?;
        if let [full] = matches.as_slice() {
            *id = full.clone();
        }
        Ok(())
    }

    /// Notes, margin notes and questions. A margin note follows its work's grant.
    async fn entry_editable(tx: &mut Transaction<'_, Sqlite>, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM live_notebook n LEFT JOIN encounters e USING (encounter_id)
             LEFT JOIN works w USING (work_id, revision)
             WHERE n.entry_id=? AND (n.encounter_id IS NULL OR w.granted=1))",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?)
    }

    /// Keep the current text in the history, then replace it or hide the entry.
    async fn change_entry(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        entry_id: &str,
        body: Option<&str>,
    ) -> Result<()> {
        let change = if body.is_some() { "revised" } else { "deleted" };
        let rows = sqlx::query(
            "INSERT INTO notebook_history (decision_id, entry_id, change, body, active_ms)
             SELECT ?, entry_id, ?, body, ? FROM live_notebook WHERE entry_id=?",
        )
        .bind(receipt)
        .bind(change)
        .bind(life.active_ms)
        .bind(entry_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if rows != 1 {
            return Err(Error::Stale);
        }
        if let Some(body) = body {
            sqlx::query("UPDATE notebook_entries SET body=? WHERE entry_id=?")
                .bind(body)
                .bind(entry_id)
                .execute(&mut **tx)
                .await?;
        }
        event(
            tx,
            "notebook_entry_changed",
            "observer",
            receipt,
            json!({"entry_id":entry_id,"change":change}),
        )
        .await
    }

    async fn commitment_open(tx: &mut Transaction<'_, Sqlite>, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_commitments WHERE commitment_id=? AND closed_active_ms IS NULL)")
            .bind(id).fetch_one(&mut **tx).await?)
    }

    pub(super) async fn open_commitments(tx: &mut Transaction<'_, Sqlite>) -> Result<Vec<Value>> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT c.commitment_id,c.body,COALESCE(a.priority,'normal')
             FROM conversation_commitments c LEFT JOIN commitment_agenda a USING (commitment_id)
             WHERE c.closed_active_ms IS NULL
               AND c.commitment_id NOT IN (SELECT project_id FROM projects)
             ORDER BY CASE COALESCE(a.priority,'normal') WHEN 'high' THEN 0 WHEN 'normal' THEN 1 ELSE 2 END,
                      c.updated_active_ms DESC,c.rowid DESC LIMIT 8",
        )
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, body, priority)| {
                json!({"commitment_id":id,"body":excerpt(&body,NOTE_BYTES),"priority":priority})
            })
            .collect())
    }

    pub(super) async fn set_priority(
        tx: &mut Transaction<'_, Sqlite>,
        commitment: &str,
        priority: Option<crate::policy::Priority>,
    ) -> Result<()> {
        if let Some(priority) = priority {
            sqlx::query(
                "INSERT INTO commitment_agenda (commitment_id,priority) VALUES (?,?)
                 ON CONFLICT(commitment_id) DO UPDATE SET priority=excluded.priority",
            )
            .bind(commitment)
            .bind(priority.as_str())
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }

    /// Weighted time slicing over open commitments. When the life is awake
    /// and idle, wake it for the commitment whose turn is due first. A turn is
    /// due one interval after the commitment was last attended or created:
    /// 2 minutes for high priority, 30 minutes for normal and 1 hour for low.
    /// A rule gets no turns.
    pub(super) async fn offer_agenda_wake(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<bool> {
        if Self::has_work_now(tx, life).await? {
            return Ok(false);
        }
        let due: Option<(String, String)> = sqlx::query_as(
            "SELECT commitment_id, priority FROM (
                 SELECT c.commitment_id, c.rowid AS seq, COALESCE(a.priority,'normal') AS priority,
                        COALESCE(a.attended_active_ms, c.created_active_ms)
                        + CASE COALESCE(a.priority,'normal') WHEN 'high' THEN 120000
                              WHEN 'low' THEN 3600000 ELSE 1800000 END AS due_at
                 FROM conversation_commitments c LEFT JOIN commitment_agenda a USING (commitment_id)
                 WHERE c.closed_active_ms IS NULL AND COALESCE(a.priority,'normal') <> 'rule')
             WHERE due_at <= ? ORDER BY due_at, seq LIMIT 1",
        )
        .bind(life.active_ms)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((commitment, priority)) = due else {
            return Ok(false);
        };
        sqlx::query(
            "INSERT INTO commitment_agenda (commitment_id,attended_active_ms) VALUES (?,?)
             ON CONFLICT(commitment_id) DO UPDATE SET attended_active_ms=excluded.attended_active_ms",
        )
        .bind(&commitment)
        .bind(life.active_ms)
        .execute(&mut **tx)
        .await?;
        let cause = Uuid::new_v4().to_string();
        event(
            tx,
            "agenda_offered",
            "observer",
            &cause,
            json!({"commitment_id":commitment,"priority":priority}),
        )
        .await?;
        Self::enqueue_wake(tx, life, &Uuid::new_v4().to_string(), &cause).await?;
        Ok(true)
    }

    /// Keep an awake life from sitting idle: when nothing can run now
    /// and no input arrived for `idle_ms` of active time, wake it.
    pub(super) async fn offer_idle_wake(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        idle_ms: i64,
    ) -> Result<bool> {
        if idle_ms == 0 || Self::has_work_now(tx, life).await? {
            return Ok(false);
        }
        let idle: bool = sqlx::query_scalar(
            "SELECT COALESCE((SELECT MAX(enqueued_active_ms) FROM inbox_active_time), 0) + ? <= ?",
        )
        .bind(idle_ms)
        .bind(life.active_ms)
        .fetch_one(&mut **tx)
        .await?;
        if !idle {
            return Ok(false);
        }
        let cause = Uuid::new_v4().to_string();
        event(tx, "idle_offered", "observer", &cause, json!({})).await?;
        Self::enqueue_wake(tx, life, &Uuid::new_v4().to_string(), &cause).await?;
        Ok(true)
    }

    /// The commitment an agenda wake is for, if it is still open.
    pub(super) async fn agenda_focus(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Option<Value>> {
        let row: Option<(String, String, String)> = sqlx::query_as(
            "SELECT c.commitment_id, c.body, COALESCE(a.priority,'normal')
             FROM wake_inputs w
             JOIN events e ON e.cause_id=w.cause_id AND e.event_kind='agenda_offered'
             JOIN conversation_commitments c ON c.commitment_id=json_extract(e.payload,'$.commitment_id')
             LEFT JOIN commitment_agenda a ON a.commitment_id=c.commitment_id
             WHERE w.receipt_id=? AND c.closed_active_ms IS NULL",
        )
        .bind(receipt)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((id, _, _)) = &row
            && let Some(project) = Self::open_projects(tx, Some(id)).await?.pop()
        {
            return Ok(Some(json!({
                "project": project,
                "instructions": "This turn is for this project of yours. Do its next_step now with the action that fits, for example research, read, create or send. When a step is done, save it with project_step and set next_wake_seconds to continue soon."
            })));
        }
        Ok(row.map(|(id, body, priority)| json!({
            "commitment_id": id,
            "body": excerpt(&body, NOTE_BYTES),
            "priority": priority,
            "instructions": "This turn is for this open commitment. Take one concrete step toward it now, for example with notebook, read, create or reflect. If it is done or no longer wanted, close it with close_commitment. Change how often it gets a turn with revise_commitment and priority high (every 2 minutes), normal (every 30 minutes) or low (hourly). If it is a rule for how you act and has no next step, such as how to say goodbye, set priority rule: it stays in commitments and gets no turns of its own. Set next_wake_seconds to continue soon."
        })))
    }

    async fn commit_commitment(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        action: &NotebookAction,
    ) -> Result<()> {
        let (id, change, count) = match action {
            NotebookAction::SetCommitment { body, priority } => {
                let rows = sqlx::query("INSERT INTO conversation_commitments (commitment_id,body,created_active_ms,updated_active_ms) VALUES (?,?,?,?)")
                    .bind(receipt).bind(body).bind(life.active_ms).bind(life.active_ms).execute(&mut **tx).await?;
                Self::set_priority(tx, receipt, *priority).await?;
                (receipt, "created", rows.rows_affected())
            }
            NotebookAction::ReviseCommitment {
                commitment_id,
                body,
                priority,
            } => {
                let rows = sqlx::query("UPDATE conversation_commitments SET body=?,updated_active_ms=? WHERE commitment_id=? AND closed_active_ms IS NULL")
                    .bind(body).bind(life.active_ms).bind(commitment_id).execute(&mut **tx).await?;
                if rows.rows_affected() == 1 {
                    Self::set_priority(tx, commitment_id, *priority).await?;
                }
                (commitment_id.as_str(), "revised", rows.rows_affected())
            }
            NotebookAction::CloseCommitment { commitment_id } => {
                let rows = sqlx::query("UPDATE conversation_commitments SET closed_active_ms=?,updated_active_ms=? WHERE commitment_id=? AND closed_active_ms IS NULL")
                    .bind(life.active_ms).bind(life.active_ms).bind(commitment_id).execute(&mut **tx).await?;
                (commitment_id.as_str(), "closed", rows.rows_affected())
            }
            _ => return Err(Error::Invalid),
        };
        if count != 1 {
            return Err(Error::Stale);
        }
        event(
            tx,
            "commitment_changed",
            "observer",
            receipt,
            json!({"commitment_id":id,"change":change}),
        )
        .await
    }

    pub(super) async fn observe_effect(
        tx: &mut Transaction<'_, Sqlite>,
        life: &str,
        cause: &str,
    ) -> Result<()> {
        let receipt = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'pending')")
            .bind(&receipt).bind(life).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
            .bind(receipt)
            .bind(cause)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(super) async fn commit_notebook(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        action: &NotebookAction,
    ) -> Result<()> {
        let (kind, body, encounter) = match action {
            NotebookAction::SetCommitment { .. }
            | NotebookAction::ReviseCommitment { .. }
            | NotebookAction::CloseCommitment { .. } => {
                return Self::commit_commitment(tx, life, receipt, action).await;
            }
            NotebookAction::StartProject { .. }
            | NotebookAction::ProjectStep { .. }
            | NotebookAction::FinishProject { .. } => {
                return Self::commit_project(tx, life, receipt, action).await;
            }
            NotebookAction::ShowDraft { .. } => return Err(Error::Invalid),
            NotebookAction::FollowFeed { .. } | NotebookAction::UnfollowFeed { .. } => {
                return Self::commit_feed(tx, life, receipt, action).await;
            }
            NotebookAction::RequestTool {
                capability,
                reason,
                example,
            } => {
                return Self::commit_tool_request(tx, life, receipt, [capability, reason, example])
                    .await;
            }
            NotebookAction::Write { body } => ("note", body, None),
            NotebookAction::OpenQuestion { body } => ("question", body, None),
            NotebookAction::MarginNote { encounter_id, body } => {
                ("margin_note", body, Some(encounter_id))
            }
            NotebookAction::Revise { entry_id, body } => {
                return Self::change_entry(tx, life, receipt, entry_id, Some(body)).await;
            }
            NotebookAction::Delete { entry_id } => {
                return Self::change_entry(tx, life, receipt, entry_id, None).await;
            }
            NotebookAction::Search { .. }
            | NotebookAction::Open { .. }
            | NotebookAction::List { .. } => {
                return Self::observe_effect(tx, &life.id, receipt).await;
            }
            NotebookAction::ResolveQuestion {
                entry_id,
                resolution,
            } => {
                let rows = sqlx::query(
                    "UPDATE notebook_entries SET resolution=?, resolved_active_ms=?
                     WHERE entry_id=? AND kind='question' AND resolution IS NULL",
                )
                .bind(resolution)
                .bind(life.active_ms)
                .bind(entry_id)
                .execute(&mut **tx)
                .await?
                .rows_affected();
                if rows != 1 {
                    return Err(Error::Stale);
                }
                return event(
                    tx,
                    "notebook_question_resolved",
                    "observer",
                    receipt,
                    json!({"entry_id": entry_id}),
                )
                .await;
            }
        };
        sqlx::query(
            "INSERT INTO notebook_entries (entry_id, kind, body, encounter_id, active_ms)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(receipt)
        .bind(kind)
        .bind(body)
        .bind(encounter)
        .bind(life.active_ms)
        .execute(&mut **tx)
        .await?;
        event(
            tx,
            "notebook_entry_written",
            "observer",
            receipt,
            json!({"entry_id":receipt,"kind":kind,"encounter_id":encounter}),
        )
        .await?;
        if encounter.is_some() {
            // Give Mara the page and its new margin note together in one more
            // decision, so she can go on reading without rereading it.
            Self::observe_effect(tx, &life.id, receipt).await?;
        }
        Ok(())
    }

    pub(super) async fn page_notes(
        tx: &mut Transaction<'_, Sqlite>,
        work: &str,
        revision: &str,
        page: i64,
    ) -> Result<Vec<Value>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT n.entry_id, n.body FROM live_notebook n
             JOIN encounters e USING (encounter_id) JOIN works w USING (work_id, revision)
             LEFT JOIN encounter_pages p USING (encounter_id)
             WHERE w.work_id=? AND w.revision=? AND w.granted=1 AND COALESCE(p.page,1)=?
             ORDER BY n.active_ms DESC, n.rowid DESC LIMIT 4",
        )
        .bind(work)
        .bind(revision)
        .bind(page)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, body)| json!({"entry_id":id,"body":excerpt(&body,512)}))
            .collect())
    }

    async fn search_notebook(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
        query: &str,
        entry: Option<&str>,
        page: Option<u32>,
    ) -> Result<Vec<Value>> {
        let zone = Self::life_zone(tx).await?;
        let rows = sqlx::query(
            "WITH entries AS (
              SELECT n.entry_id, n.kind, n.body, n.active_ms, n.encounter_id,
                     w.title, e.work_id, COALESCE(p.page, 1) AS page,
                     CASE WHEN n.resolution IS NOT NULL THEN 'resolved'
                          WHEN n.kind='question' THEN 'unresolved' END AS status, n.resolution,
                     NULL AS provisional, NULL AS revises
              FROM live_notebook n LEFT JOIN encounters e USING (encounter_id)
              LEFT JOIN works w USING (work_id, revision) LEFT JOIN encounter_pages p USING (encounter_id)
              WHERE n.encounter_id IS NULL OR w.granted=1
              UNION ALL
              SELECT r.reflection_id, 'reflection', r.body, r.active_ms, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL
              FROM reflections r WHERE EXISTS (SELECT 1 FROM reflection_sources s WHERE s.reflection_id=r.reflection_id)
              AND NOT EXISTS (SELECT 1 FROM reflection_sources s JOIN encounters e USING (encounter_id)
                  JOIN works w USING (work_id, revision) WHERE s.reflection_id=r.reflection_id AND w.granted=0)
              UNION ALL
              SELECT o.opinion_id, 'opinion', o.assessment, o.active_ms, o.encounter_id, w.title, e.work_id, COALESCE(p.page,1),
                  CASE WHEN next.opinion_id IS NOT NULL THEN 'superseded'
                       WHEN v.provisional=1 THEN 'provisional' ELSE 'current' END, NULL, v.provisional, v.revises
              FROM opinions o JOIN encounters e USING (encounter_id) JOIN works w USING (work_id, revision)
              LEFT JOIN encounter_pages p USING (encounter_id) LEFT JOIN opinion_versions v USING (opinion_id)
              LEFT JOIN opinion_versions next ON next.revises=o.opinion_id WHERE w.granted=1
              UNION ALL
              SELECT commitment_id, 'commitment', body, updated_active_ms, NULL, NULL, NULL, NULL,
                  CASE WHEN closed_active_ms IS NULL THEN 'open' ELSE 'closed' END, NULL, NULL, NULL
              FROM conversation_commitments
             ), ranked AS (
                SELECT *, (SELECT COUNT(DISTINCT value) FROM json_each(?)
                    WHERE instr(lower(body || ' ' || kind || ' ' || COALESCE(title,'') || ' ' ||
                        COALESCE(status,'') || ' ' || COALESCE(resolution,'')), value)>0) AS matches
                FROM entries
             )
             SELECT *, (SELECT created_at FROM decisions WHERE decision_id=entry_id) AS written_at
             FROM ranked WHERE (?2 IS NULL AND (matches>0 OR ?3 IS NOT NULL)) OR entry_id=?2
             ORDER BY matches DESC, active_ms DESC, entry_id LIMIT ?4 OFFSET COALESCE(?3, 0)",
        )
        .bind(serde_json::to_string(&terms(query))?)
        .bind(entry)
        .bind(page.map(|page| i64::from(page - 1) * LIST_PAGE))
        // One extra row shows that there is a next page.
        .bind(if page.is_some() { LIST_PAGE + 1 } else { 8 })
        .fetch_all(&mut **tx).await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let work: Option<String> = r.get("work_id");
                let resolution: Option<String> = r.get("resolution");
                let kind: String = r.get("kind");
                let body_limit = match (entry, kind.as_str()) {
                    (Some(_), "opinion") => super::reading::MAX_ASSESSMENT_BYTES,
                    (Some(_), _) => NOTE_BYTES,
                    (None, _) if page.is_some() => 120,
                    (None, _) => 600,
                };
                json!({
                    "entry_id": r.get::<String,_>("entry_id"),
                    "kind": kind,
                    "body": excerpt(r.get("body"), body_limit),
                    "written_ago": elapsed(now, r.get("active_ms")),
                    "written_at": local_time(zone, r.get("written_at")),
                    "status": r.get::<Option<String>,_>("status"),
                    "encounter_id": r.get::<Option<String>,_>("encounter_id"),
                    "title": r.get::<Option<String>,_>("title"),
                    "page": work.as_ref().map(|_| r.get::<i64,_>("page")),
                    "work_id": work,
                    "resolution": resolution.as_deref().map(|text| excerpt(text, if entry.is_some() { NOTE_BYTES } else { 300 })),
                    "provisional": r.get::<Option<bool>,_>("provisional"),
                    "revises": r.get::<Option<String>,_>("revises"),
                })
            })
            .collect())
    }

    pub(super) async fn notebook_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        now: i64,
    ) -> Result<Value> {
        let rows: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT entry_id, body, active_ms FROM live_notebook
             WHERE kind='question' AND resolution IS NULL ORDER BY active_ms DESC, rowid DESC LIMIT 6",
        ).fetch_all(&mut **tx).await?;
        let questions: Vec<Value> = rows.into_iter()
            .map(|(id, body, at)| json!({"entry_id":id,"body":excerpt(&body,NOTE_BYTES),"open_for":elapsed(now,at)}))
            .collect();
        // Without these, a life does not know that it already wrote an entry
        // and writes the same one again on its next turn.
        let zone = Self::life_zone(tx).await?;
        let rows: Vec<(String, String, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT n.entry_id, n.kind, n.body, n.active_ms, d.created_at FROM live_notebook n
             LEFT JOIN decisions d ON d.decision_id=n.entry_id
             LEFT JOIN encounters e USING (encounter_id) LEFT JOIN works w USING (work_id, revision)
             WHERE n.kind!='question' AND (n.encounter_id IS NULL OR w.granted=1)
             ORDER BY n.active_ms DESC, n.rowid DESC LIMIT 5",
        )
        .fetch_all(&mut **tx)
        .await?;
        let recent: Vec<Value> = rows
            .into_iter()
            .map(|(id, kind, body, at, utc)| {
                json!({"entry_id":id,"kind":kind,"body":excerpt(&body,400),"written_ago":elapsed(now,at),"written_at":local_time(zone,utc)})
            })
            .collect();
        // The lookup that caused this turn, or else the newest recent one. It
        // stays in view for some turns, because work on a page of entries, for
        // example to merge duplicates, takes more than one action.
        let lookup: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT d.decision_id, json_extract(d.decision,'$.action.operation'),
                    i.receipt_id IS NOT NULL AS new
             FROM decisions d LEFT JOIN wake_inputs i ON i.cause_id=d.decision_id AND i.receipt_id=?
             WHERE json_extract(d.decision,'$.action.kind')='notebook'
             AND json_extract(d.decision,'$.action.operation.kind') IN ('search','open','list')
             AND (i.receipt_id IS NOT NULL OR d.rowid > (SELECT MAX(rowid) FROM decisions) - ?)
             ORDER BY new DESC, d.rowid DESC LIMIT 1",
        )
        .bind(receipt)
        .bind(LOOKUP_TURNS)
        .fetch_optional(&mut **tx)
        .await?;
        let mut result = Value::Null;
        if let Some((id, operation, new)) = lookup {
            let action = match serde_json::from_str(&operation)? {
                NotebookAction::Search { query } => {
                    let items = Self::search_notebook(tx, now, &query, None, None).await?;
                    result = json!({"query":query,"items":items});
                    "search"
                }
                NotebookAction::Open { entry_id } => {
                    let items = Self::search_notebook(tx, now, "", Some(&entry_id), None).await?;
                    result = json!({"entry_id":entry_id,"items":items});
                    "open"
                }
                NotebookAction::List { page } => {
                    let page = page.unwrap_or(1).max(1);
                    let mut items = Self::search_notebook(tx, now, "", None, Some(page)).await?;
                    let next = (items.len() > LIST_PAGE as usize).then(|| page + 1);
                    items.truncate(LIST_PAGE as usize);
                    result = json!({"page":page,"next_page":next,"items":items});
                    "list"
                }
                _ => return Err(Error::Invalid),
            };
            result["action"] = json!(action);
            result["action_id"] = json!(id);
            result["new"] = json!(new);
        }
        Ok(
            json!({"entry_limit_bytes":NOTE_BYTES, "recent_entries":recent, "open_questions":questions, "lookup_result":result}),
        )
    }

    pub(super) async fn elapsed_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        life: &Life,
        now: i64,
    ) -> Result<Value> {
        let latest_read: Option<(String, i64)> = sqlx::query_as(
            "SELECT w.title, e.active_ms FROM encounters e JOIN works w USING (work_id, revision)
             WHERE w.granted=1 ORDER BY e.active_ms DESC, e.rowid DESC LIMIT 1",
        )
        .fetch_optional(&mut **tx)
        .await?;
        let (last_creator, last_contact): (Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT MAX(CASE WHEN json_extract(payload,'$.sender_id')=?1 THEN active_ms END), MAX(active_ms)
             FROM events WHERE event_kind='message' AND audience='participant'
             AND json_extract(payload,'$.sender_id') IN (?1, ?2)
             AND event_seq < COALESCE((SELECT MIN(event_seq) FROM events WHERE cause_id=?3
                AND event_kind='message' AND audience='participant'), 9223372036854775807)",
        ).bind(&life.creator_id).bind(&life.id).bind(receipt).fetch_one(&mut **tx).await?;
        Ok(json!({
            "last_read":latest_read.map(|(title, at)| json!({"title":title,"ago":elapsed(now, at)})),
            "since_creator_message":last_creator.map(|at| elapsed(now, at)),
            "since_creator_contact":last_contact.map(|at| elapsed(now, at)),
        }))
    }
}

#[cfg(test)]
mod time_tests {
    #[test]
    fn saved_times_are_shown_in_the_zone_of_the_life() {
        let zone = chrono_tz::America::New_York;
        assert_eq!(
            super::local_time(zone, Some("2026-12-17T02:43:18.000Z".into())).as_deref(),
            Some("2026-12-16 21:43")
        );
        assert_eq!(super::local_time(zone, None), None);
    }
}
