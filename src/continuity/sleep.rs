//! Durable rest intervals. Waking is a state transaction, never an inference effect.
use super::*;

impl Store {
    /// Project from a durable anchor without mutating observations. Integrate
    /// awake, sleeping, then overdue-awake segments in order, clamping each.
    pub(super) async fn rest_snapshot(
        tx: &mut Transaction<'_, Sqlite>,
        active_ms: i64,
    ) -> Result<Value> {
        let row = sqlx::query("SELECT pressure, updated_active_ms, expanded_seed FROM rest JOIN identity USING (life_id)")
            .fetch_one(&mut **tx).await?;
        let seed: Value = serde_json::from_str(row.get("expanded_seed"))?;
        let hours = seed["sleep"]["target_hours"]
            .as_f64()
            .ok_or(Error::Invalid)?;
        let anchor: i64 = row.get("updated_active_ms");
        let now = active_ms.max(anchor);
        let awake_ms = (24.0 - hours) * 3_600_000.0;
        let sleep_ms = hours * 3_600_000.0;
        let mut pressure: f64 = row.get("pressure");
        if let Some((_, start, due)) = Self::open_sleep(tx).await? {
            let before = now.min(start).saturating_sub(anchor).max(0);
            let sleeping = now.min(due).saturating_sub(anchor.max(start)).max(0);
            let after = now.saturating_sub(anchor.max(due)).max(0);
            pressure = (pressure + before as f64 / awake_ms).clamp(0.0, 1.0);
            pressure = (pressure - sleeping as f64 / sleep_ms).clamp(0.0, 1.0);
            pressure = (pressure + after as f64 / awake_ms).clamp(0.0, 1.0);
        } else {
            pressure = (pressure + (now - anchor) as f64 / awake_ms).clamp(0.0, 1.0);
        }
        Ok(
            json!({"rule_version": "rest-pressure-v1", "pressure": pressure,
            "target_hours": hours, "updated_active_ms": anchor, "projected_active_ms": now,
            "felt": if pressure < 0.35 {"rested"} else if pressure < 0.75 {"tired"} else {"exhausted"}}),
        )
    }

    async fn anchor_rest(tx: &mut Transaction<'_, Sqlite>, active_ms: i64) -> Result<()> {
        let snapshot = Self::rest_snapshot(tx, active_ms).await?;
        sqlx::query("UPDATE rest SET pressure = ?, updated_active_ms = ?")
            .bind(snapshot["pressure"].as_f64().ok_or(Error::Invalid)?)
            .bind(active_ms)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(super) async fn open_sleep(
        tx: &mut Transaction<'_, Sqlite>,
    ) -> Result<Option<(String, i64, i64)>> {
        Ok(sqlx::query_as("SELECT cycle_id, started_active_ms, due_active_ms FROM sleep_cycles WHERE ended_active_ms IS NULL")
            .fetch_optional(&mut **tx).await?)
    }

    pub(super) async fn start_sleep(
        tx: &mut Transaction<'_, Sqlite>,
        decision: &str,
        seconds: u64,
    ) -> Result<()> {
        // A message accepted during inference must not be stranded by a later
        // sleep commit. The provider can choose again on that pending input.
        let messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inbox WHERE job_status = 'pending' AND body != ''",
        )
        .fetch_one(&mut **tx)
        .await?;
        if messages > 0 || Self::open_sleep(tx).await?.is_some() {
            return Err(Error::Conflict);
        }
        let life = state(tx).await?;
        Self::anchor_rest(tx, life.active_ms).await?;
        let cycle = Uuid::new_v4().to_string();
        let due = life.active_ms.saturating_add((seconds * 1000) as i64);
        sqlx::query("INSERT INTO sleep_cycles (cycle_id, decision_id, started_active_ms, due_active_ms) VALUES (?, ?, ?, ?)")
            .bind(&cycle).bind(decision).bind(life.active_ms).bind(due).execute(&mut **tx).await?;
        sqlx::query("UPDATE lifecycle SET epoch = epoch + 1")
            .execute(&mut **tx)
            .await?;
        event(
            tx,
            "sleep_started",
            "observer",
            decision,
            json!({"cycle_id": cycle, "started_active_ms": life.active_ms, "due_active_ms": due}),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn end_sleep(
        tx: &mut Transaction<'_, Sqlite>,
        message: Option<&str>,
        reason: &str,
    ) -> Result<()> {
        let Some((cycle, started, due)) = Self::open_sleep(tx).await? else {
            return Ok(());
        };
        let life = state(tx).await?;
        Self::anchor_rest(tx, life.active_ms).await?;
        // A late worker credits only the intended sleep interval; no missed
        // dreams or extra rest are invented while the host was unavailable.
        let ended = life.active_ms.min(due).max(started);
        let reason = if reason == "message" && life.active_ms >= due {
            "completed"
        } else {
            reason
        };
        sqlx::query("UPDATE sleep_cycles SET ended_active_ms = ?, wake_reason = ?, ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE cycle_id = ?")
            .bind(ended).bind(reason).bind(&cycle).execute(&mut **tx).await?;
        sqlx::query("UPDATE lifecycle SET epoch = epoch + 1")
            .execute(&mut **tx)
            .await?;
        event(tx, "sleep_ended", "observer", &cycle,
            json!({"cycle_id": cycle, "reason": reason, "rest_ms": ended - started, "ended_active_ms": ended})).await?;
        if let Some(receipt) = message {
            sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
                .bind(receipt)
                .bind(&cycle)
                .execute(&mut **tx)
                .await?;
            event(tx, "wake", "observer", receipt,
                json!({"kind": if reason == "message" {"interrupted_sleep"} else {"sleep_completed"}, "cause_id": cycle})).await?;
        } else if reason != "removed" {
            Self::schedule_wake(tx, &cycle, 0).await?;
        }
        Ok(())
    }

    pub(super) async fn latest_sleep(
        tx: &mut Transaction<'_, Sqlite>,
        active_ms: i64,
    ) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT cycle_id, started_active_ms, due_active_ms, ended_active_ms, wake_reason FROM sleep_cycles ORDER BY started_active_ms DESC, rowid DESC LIMIT 1")
            .fetch_optional(&mut **tx).await?;
        Ok(row.map(|row| {
            let start: i64 = row.get("started_active_ms");
            let due: i64 = row.get("due_active_ms");
            let ended: Option<i64> = row.get("ended_active_ms");
            json!({"cycle_id": row.get::<String, _>("cycle_id"), "state": if ended.is_none() {"asleep"} else {"awake"},
                "started_active_ms": start, "due_active_ms": due, "ended_active_ms": ended,
                "rest_ms": ended.unwrap_or(active_ms.min(due)).saturating_sub(start).max(0),
                "remaining_ms": if ended.is_none() {due.saturating_sub(active_ms).max(0)} else {0},
                "wake_reason": row.get::<Option<String>, _>("wake_reason")})
        }))
    }
}
