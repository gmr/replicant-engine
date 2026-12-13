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
            sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE job_status = 'pending'")
                .fetch_one(&mut *tx)
                .await?;
        let processing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE job_status = 'processing'")
                .fetch_one(&mut *tx)
                .await?;
        let remaining = (WORK_TOKEN_LIMIT - reserved).max(0);
        let work_state = if life.status == "paused" {
            "paused"
        } else if processing > 0 {
            "processing"
        } else if pending > 0 && remaining < WORK_RESERVATION {
            "budget_exhausted"
        } else if pending > 0 {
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
        tx.commit().await?;
        Ok(
            json!({"life_id": id, "name": life.name, "lifecycle_status": life.status,
            "epoch": life.epoch, "sequence": life.sequence, "active_ms": active_ms,
            "work_state": work_state, "queue": {"pending": pending, "processing": processing},
            "budget": {"unit": "fixture_byte_tokens", "limit": WORK_TOKEN_LIMIT,
                "reserved": reserved, "remaining": remaining, "reservation_per_attempt": WORK_RESERVATION,
                "active_hour": active_hour, "next_window_active_ms": (active_hour + 1) * 3_600_000},
            "latest_outcome": latest_outcome}),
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
             FROM events AS e LEFT JOIN decisions AS d ON d.decision_id = e.cause_id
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
