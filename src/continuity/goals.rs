//! Bounded reading intentions with evidence-backed completion, not general plans.
use super::*;
use crate::inference::GoalChange;

impl Store {
    async fn eligible_goal_source(
        tx: &mut Transaction<'_, Sqlite>,
        encounter: &str,
        now: i64,
    ) -> Result<bool> {
        let at: Option<i64> = sqlx::query_scalar("SELECT e.active_ms FROM encounters AS e JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision WHERE e.encounter_id = ? AND w.granted = 1")
            .bind(encounter).fetch_optional(&mut **tx).await?;
        let f = Self::forgetfulness(tx).await?;
        Ok(at.is_some_and(|at| Self::strength(f, now, at) >= 0.05))
    }

    async fn goal_status(
        tx: &mut Transaction<'_, Sqlite>,
        row: &sqlx::sqlite::SqliteRow,
        now: i64,
    ) -> Result<String> {
        let status: String = row.get("status");
        if status != "active" {
            return Ok(status);
        }
        let granted: bool =
            sqlx::query_scalar("SELECT granted FROM works WHERE work_id = ? AND revision = ?")
                .bind(row.get::<&str, _>("work_id"))
                .bind(row.get::<&str, _>("revision"))
                .fetch_one(&mut **tx)
                .await?;
        if !granted {
            return Ok("revoked".into());
        }
        if now >= row.get::<i64, _>("expires_active_ms")
            || !Self::eligible_goal_source(tx, row.get("source_encounter_id"), now).await?
        {
            return Ok("expired".into());
        }
        Ok(status)
    }

    async fn close_goal(
        tx: &mut Transaction<'_, Sqlite>,
        goal: &str,
        status: &str,
        reason: &str,
        encounter: Option<&str>,
        cause: &str,
    ) -> Result<()> {
        let now = state(tx).await?.active_ms;
        let changed = sqlx::query("UPDATE goals SET status = ?, closed_active_ms = ?, reason = ?, completion_encounter_id = ? WHERE goal_id = ? AND status = 'active'")
            .bind(status).bind(now).bind(reason).bind(encounter).bind(goal).execute(&mut **tx).await?.rows_affected();
        if changed == 0 {
            return Err(Error::Conflict);
        }
        sqlx::query("DELETE FROM scheduled_wakes WHERE cause_id = ?")
            .bind(goal)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE job_status IN ('pending', 'processing') AND body = '' AND receipt_id IN (SELECT receipt_id FROM wake_inputs WHERE cause_id = ?)")
            .bind(goal).execute(&mut **tx).await?;
        event(
            tx,
            "goal_closed",
            "observer",
            cause,
            json!({"goal_id": goal, "status": status,
            "reason": reason, "completion_encounter_id": encounter}),
        )
        .await?;
        Ok(())
    }

    /// Housekeeping also runs when budgets prevent inference. Never called by inspection.
    pub(super) async fn expire_goals(tx: &mut Transaction<'_, Sqlite>) -> Result<bool> {
        let now = state(tx).await?.active_ms;
        let rows =
            sqlx::query("SELECT * FROM goals WHERE status = 'active' ORDER BY goal_id LIMIT 8")
                .fetch_all(&mut **tx)
                .await?;
        let mut changed = false;
        for row in rows {
            let status = Self::goal_status(tx, &row, now).await?;
            if status != "active" {
                let id: &str = row.get("goal_id");
                Self::close_goal(
                    tx,
                    id,
                    &status,
                    "source unavailable or active-time limit reached",
                    None,
                    id,
                )
                .await?;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(super) async fn goal_trigger_valid(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        now: i64,
    ) -> Result<bool> {
        let row = sqlx::query("SELECT g.* FROM wake_inputs AS w JOIN goals AS g ON g.goal_id = w.cause_id WHERE w.receipt_id = ?")
            .bind(receipt).fetch_optional(&mut **tx).await?;
        match row {
            Some(row) => Ok(Self::goal_status(tx, &row, now).await? == "active"),
            None => Ok(true),
        }
    }

    pub(super) async fn goal_records(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
        active_only: bool,
    ) -> Result<Vec<Value>> {
        let rows = sqlx::query("SELECT * FROM goals WHERE (? = 0 OR status = 'active') ORDER BY created_active_ms DESC, rowid DESC LIMIT 32")
            .bind(active_only).fetch_all(&mut **tx).await?;
        let mut items = Vec::new();
        for row in rows {
            let status = Self::goal_status(tx, &row, now).await?;
            if active_only && status != "active" {
                continue;
            }
            items.push(json!({"goal_id": row.get::<String,_>("goal_id"), "kind": "reread",
                "source_encounter_id": row.get::<String,_>("source_encounter_id"), "work_id": row.get::<String,_>("work_id"), "revision": row.get::<String,_>("revision"),
                "intention": row.get::<String,_>("intention"), "status": status, "persisted_status": row.get::<String,_>("status"),
                "created_active_ms": row.get::<i64,_>("created_active_ms"), "expires_active_ms": row.get::<i64,_>("expires_active_ms"),
                "closed_active_ms": row.get::<Option<i64>,_>("closed_active_ms"), "completion_encounter_id": row.get::<Option<String>,_>("completion_encounter_id"), "reason": row.get::<Option<String>,_>("reason")}));
        }
        Ok(items)
    }

    pub async fn inspect_goals(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let last: i64 = sqlx::query_scalar("SELECT last_tick_ms FROM lifecycle")
            .fetch_one(&mut *tx)
            .await?;
        let now = life.active_ms.saturating_add(if life.status == "running" {
            self.now().saturating_sub(last).max(0)
        } else {
            0
        });
        let items = Self::goal_records(&mut tx, now, false).await?;
        tx.commit().await?;
        Ok(json!({"items": items, "limit": 32}))
    }

    pub(super) async fn apply_goal(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        change: &GoalChange,
    ) -> Result<()> {
        Self::expire_goals(tx).await?;
        let now = state(tx).await?.active_ms;
        match change {
            GoalChange::SetReading {
                encounter_id,
                intention,
                expires_after_seconds,
            } => {
                if intention.trim().is_empty()
                    || intention.len() > 512
                    || !(1..=604800).contains(expires_after_seconds)
                    || !Self::eligible_goal_source(tx, encounter_id, now).await?
                {
                    return Err(Error::Invalid);
                }
                let count: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM goals WHERE status = 'active'")
                        .fetch_one(&mut **tx)
                        .await?;
                if count >= 8 {
                    return Err(Error::Overloaded);
                }
                let source: (String, String) = sqlx::query_as(
                    "SELECT work_id, revision FROM encounters WHERE encounter_id = ?",
                )
                .bind(encounter_id)
                .fetch_one(&mut **tx)
                .await?;
                let existing: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM goals WHERE work_id = ? AND status = 'active'",
                )
                .bind(&source.0)
                .fetch_one(&mut **tx)
                .await?;
                if existing != 0 {
                    return Err(Error::Conflict);
                }
                let latest: i64 = sqlx::query_scalar("SELECT MAX(rowid) FROM encounters")
                    .fetch_one(&mut **tx)
                    .await?;
                let expires = now.saturating_add((*expires_after_seconds * 1000) as i64);
                sqlx::query("INSERT INTO goals (goal_id, source_encounter_id, work_id, revision, intention, status, created_active_ms, expires_active_ms, max_encounter_rowid) VALUES (?, ?, ?, ?, ?, 'active', ?, ?, ?)")
                    .bind(receipt).bind(encounter_id).bind(&source.0).bind(&source.1).bind(intention).bind(now).bind(expires).bind(latest).execute(&mut **tx).await?;
                event(tx, "goal_created", "observer", receipt, json!({"goal_id": receipt, "kind": "reread", "source_encounter_id": encounter_id, "work_id": source.0, "revision": source.1, "intention": intention, "expires_active_ms": expires})).await?;
            }
            GoalChange::Complete {
                goal_id,
                encounter_id,
            } => {
                let row =
                    sqlx::query("SELECT * FROM goals WHERE goal_id = ? AND status = 'active'")
                        .bind(goal_id)
                        .fetch_optional(&mut **tx)
                        .await?
                        .ok_or(Error::Conflict)?;
                let matching: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM encounters WHERE encounter_id = ? AND work_id = ? AND revision = ? AND rowid > ?")
                    .bind(encounter_id).bind(row.get::<&str,_>("work_id")).bind(row.get::<&str,_>("revision")).bind(row.get::<i64,_>("max_encounter_rowid")).fetch_one(&mut **tx).await?;
                if matching != 1 || !Self::eligible_goal_source(tx, encounter_id, now).await? {
                    return Err(Error::Invalid);
                }
                Self::close_goal(
                    tx,
                    goal_id,
                    "completed",
                    "later read verified",
                    Some(encounter_id),
                    receipt,
                )
                .await?;
            }
            GoalChange::Abandon { goal_id, reason } => {
                if reason.trim().is_empty() || reason.len() > 512 {
                    return Err(Error::Invalid);
                }
                Self::close_goal(tx, goal_id, "abandoned", reason, None, receipt).await?;
            }
        }
        Ok(())
    }
}
