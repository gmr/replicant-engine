//! Durable rest intervals. Waking is a state transaction, never an inference effect.
use super::*;

impl Store {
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
