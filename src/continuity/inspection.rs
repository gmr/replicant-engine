//! Read-only operational views. Never expose provider notes or private reasoning.
use super::*;

impl Store {
    pub async fn inspect_status(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let last_tick: i64 = sqlx::query_scalar("SELECT last_tick_ms FROM lifecycle")
            .fetch_one(&mut *tx)
            .await?;
        // Project elapsed time without ticking or appending any event.
        let active_ms = life.active_ms.saturating_add(if life.status == "running" {
            self.now().saturating_sub(last_tick).max(0)
        } else {
            0
        });
        let active_hour = active_ms / 3_600_000;
        let reserved: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(reserved_tokens), 0) FROM work_reservations WHERE active_hour = ?",
        )
        .bind(active_hour)
        .fetch_one(&mut *tx)
        .await?;
        let pending: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM unmuted_inbox WHERE job_status = 'pending'")
                .fetch_one(&mut *tx)
                .await?;
        let processing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE job_status = 'processing'")
                .fetch_one(&mut *tx)
                .await?;
        let delayed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM unmuted_inbox JOIN inbox_attempts USING (receipt_id) WHERE job_status = 'pending' AND failure_count > 0 AND retry_after_active_ms > ?")
            .bind(active_ms).fetch_one(&mut *tx).await?;
        let next_retry: Option<i64> = sqlx::query_scalar("SELECT MIN(retry_after_active_ms) FROM unmuted_inbox JOIN inbox_attempts USING (receipt_id) WHERE job_status = 'pending' AND failure_count > 0 AND retry_after_active_ms > ?")
            .bind(active_ms).fetch_one(&mut *tx).await?;
        let followup_due: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(a.retry_after_active_ms) FROM unmuted_inbox i JOIN inbox_attempts a USING(receipt_id)
             JOIN wake_inputs w USING(receipt_id)
             WHERE i.job_status='pending' AND i.body='' AND i.sender_id=?",
        ).bind(&life.creator_id).fetch_one(&mut *tx).await?;
        let next_wake: Option<i64> =
            sqlx::query_scalar("SELECT due_active_ms FROM scheduled_wakes")
                .fetch_optional(&mut *tx)
                .await?;
        let sleep = Self::latest_sleep(&mut tx, active_ms).await?;
        let asleep = sleep.as_ref().is_some_and(|s| s["state"] == "asleep");
        let wake_due = next_wake.is_some_and(|due| due <= active_ms);
        let remaining = (self.config.life_tokens_per_active_hour - reserved).max(0);
        let host_budget = self.host_budget_snapshot().await?;
        let host_exhausted =
            host_budget["remaining"].as_i64().ok_or(Error::Invalid)? < self.config.reservation();
        let work_state = if life.status == "paused" {
            "paused"
        } else if asleep {
            "asleep"
        } else if processing > 0 {
            "processing"
        } else if (pending > 0 || wake_due) && remaining < self.config.reservation() {
            "budget_exhausted"
        } else if (pending > 0 || wake_due) && host_exhausted {
            "host_budget_exhausted"
        } else if !wake_due && pending > 0 && delayed == pending {
            "retry_backoff"
        } else if !wake_due
            && followup_due.is_some_and(|due| due > active_ms)
            && pending == delayed + 1
        {
            "awaiting_followup"
        } else if pending > 0 || wake_due {
            "queued"
        } else {
            "idle"
        };
        let latest = sqlx::query(
            "SELECT event_kind, event_seq, observed_at, payload FROM events
             WHERE event_kind IN ('policy_audit', 'inference_failed') ORDER BY event_seq DESC LIMIT 1",
        ).fetch_optional(&mut *tx).await?;
        let latest_outcome = latest
            .map(|row| -> Result<Value> {
                Ok(json!({"kind": row.get::<String, _>("event_kind"),
                "sequence": row.get::<i64, _>("event_seq"),
                "observed_at": row.get::<String, _>("observed_at"),
                "result": serde_json::from_str::<Value>(row.get("payload"))?}))
            })
            .transpose()?;
        let creator_turn = sqlx::query(
            "SELECT e.observed_at, i.job_status, json_extract(d.decision, '$.action.kind') AS action_kind,
                COALESCE(json_extract(e.payload, '$.queued_behind'),0) AS queued_behind,
                EXISTS(SELECT 1 FROM events reply WHERE (reply.cause_id=e.cause_id OR reply.cause_id IN (
                      SELECT receipt_id FROM wake_inputs WHERE cause_id=e.cause_id))
                    AND reply.event_kind='message' AND reply.audience='participant'
                    AND json_extract(reply.payload, '$.sender_id')=?2) AS replied,
                (SELECT json_extract(a.payload, '$.creator_response') FROM events a
                    WHERE a.event_kind='policy_audit' AND (a.cause_id=e.cause_id OR a.cause_id IN (
                      SELECT receipt_id FROM wake_inputs WHERE cause_id=e.cause_id))
                    ORDER BY a.event_seq DESC LIMIT 1) AS creator_response,
                (SELECT json_extract(a.payload, '$.verdict') FROM events a
                    WHERE a.cause_id=e.cause_id AND a.event_kind='policy_audit'
                    ORDER BY a.event_seq DESC LIMIT 1) AS verdict,
                (SELECT json_extract(f.payload, '$.error') FROM events f
                    WHERE f.cause_id=e.cause_id AND f.event_kind='inference_failed'
                    ORDER BY f.event_seq DESC LIMIT 1) AS error
             FROM events e JOIN inbox i ON i.receipt_id=e.cause_id
             LEFT JOIN decisions d ON d.decision_id=e.cause_id
             WHERE e.event_kind='message' AND e.audience='participant'
               AND json_extract(e.payload, '$.sender_id')=?1
             ORDER BY e.event_seq DESC LIMIT 1",
        )
        .bind(&life.creator_id)
        .bind(&life.id)
        .fetch_optional(&mut *tx)
        .await?
        .map(|r| json!({
            "observed_at": r.get::<String,_>("observed_at"),
            "job_status": r.get::<String,_>("job_status"),
            "action_kind": r.get::<Option<String>,_>("action_kind"),
            "creator_response": r.get::<Option<String>,_>("creator_response"),
            "replied": r.get::<bool,_>("replied"),
            "verdict": r.get::<Option<String>,_>("verdict"),
            "error": r.get::<Option<String>,_>("error"),
            "queued_behind": r.get::<i64,_>("queued_behind"),
        }));
        let contact_waiting = Self::contact_waiting(&mut tx).await?;
        let tool_requests: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tool_requests WHERE status='waiting'")
                .fetch_one(&mut *tx)
                .await?;
        let relationships = Self::relationship_records(&mut tx, active_ms).await?;
        let contacts = Self::contact_context(&mut tx, &life).await?;
        let graph = Self::graph_progress(&mut tx, life.sequence).await?;
        let development = Self::development_status(&mut tx).await?;
        let dream = Self::dream_status(&mut tx).await?;
        let sleep_review = Self::review_status(&mut tx).await?;
        let daily_routine = Self::bedtime_context(&mut tx, self.now()).await?;
        let rest = Self::rest_snapshot(&mut tx, active_ms).await?;
        let affect = Self::affect_snapshot(&mut tx, active_ms).await?;
        let drives = Self::drives_snapshot(&mut tx, active_ms).await?;
        tx.commit().await?;
        Ok(
            json!({"life_id": id, "name": life.name, "lifecycle_status": life.status,
            "epoch": life.epoch, "sequence": life.sequence, "active_ms": active_ms,
            "next_wake_active_ms": next_wake, "next_creator_followup_active_ms":followup_due, "sleep": sleep, "sleep_review": sleep_review, "dream": dream, "development": development, "graph": graph, "contacts": contacts, "relationships": relationships, "contact_waiting": contact_waiting, "tool_requests_waiting": tool_requests, "drives": drives, "affect": affect, "rest": rest, "daily_routine": daily_routine,
            "work_state": work_state, "queue": {"pending": pending, "processing": processing, "delayed": delayed, "next_retry_active_ms": next_retry},
            "budget": {"unit": self.token_unit(), "limit": self.config.life_tokens_per_active_hour,
                "reserved": reserved, "remaining": remaining, "reservation_per_attempt": self.config.reservation(),
                "active_hour": active_hour, "next_window_active_ms": (active_hour + 1) * 3_600_000},
            "inference_limits": {"context_tokens": self.config.context_tokens, "max_output_tokens": self.config.max_output_tokens, "timeout_ms": self.config.timeout_ms, "max_inference_attempts": self.config.max_inference_attempts, "retry_backoff_ms": self.config.retry_backoff_ms, "max_pending_inputs": self.config.max_pending_inputs},
            "latest_outcome": latest_outcome, "last_creator_turn": creator_turn}),
        )
    }

    /// Pages are bounded by the journal sequence shared with policy/failure events.
    pub async fn inspect_decisions(
        &self,
        p: &Principal,
        id: &str,
        after: i64,
    ) -> Result<Vec<Value>> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let rows = sqlx::query(
            "SELECT e.event_seq, e.observed_at, e.cause_id, e.event_kind, e.payload,
                    d.epoch, d.decision, d.usage
             FROM events AS e LEFT JOIN decisions AS d ON d.decision_id = e.cause_id AND e.event_kind = 'policy_audit'
             WHERE e.event_seq > ? AND e.event_kind IN ('policy_audit', 'inference_failed')
             ORDER BY e.event_seq LIMIT 100",
        )
        .bind(after)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        rows.into_iter().map(|row| {
            let decision: Option<Value> = row.get::<Option<&str>, _>("decision")
                .map(serde_json::from_str).transpose()?;
            let usage: Option<Value> = row.get::<Option<&str>, _>("usage")
                .map(serde_json::from_str).transpose()?;
            Ok(json!({"decision_id": row.get::<String, _>("cause_id"),
                "sequence": row.get::<i64, _>("event_seq"), "observed_at": row.get::<String, _>("observed_at"),
                "kind": row.get::<String, _>("event_kind"), "epoch": row.get::<Option<i64>, _>("epoch"),
                "action_kind": decision.as_ref().and_then(|d| d["action"]["kind"].as_str()),
                "usage": usage, "result": serde_json::from_str::<Value>(row.get("payload"))?}))
        }).collect()
    }
}
