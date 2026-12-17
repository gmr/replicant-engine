//! One coalesced follow-up per life, measured in authoritative active time.
use super::*;

impl Store {
    pub(super) async fn wake_kind(
        tx: &mut Transaction<'_, Sqlite>,
        cause: &str,
    ) -> Result<&'static str> {
        let invitation: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM invitations WHERE invitation_id = ?")
                .bind(cause)
                .fetch_one(&mut **tx)
                .await?;
        if invitation > 0 {
            return Ok("introduction");
        }
        let dream: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM dream_jobs WHERE receipt_id = ?")
            .bind(cause)
            .fetch_one(&mut **tx)
            .await?;
        if dream > 0 {
            return Ok("dream");
        }
        let review: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sleep_reviews WHERE receipt_id = ?")
                .bind(cause)
                .fetch_one(&mut **tx)
                .await?;
        if review > 0 {
            return Ok("sleep_review");
        }
        let bedtime: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE event_kind = 'bedtime_opportunity' AND json_extract(payload, '$.merged_with_input') = 0 AND cause_id = ?",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if bedtime > 0 {
            return Ok("bedtime");
        }
        let created: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE event_kind = 'created' AND cause_id = ?",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if created > 0 {
            return Ok("created");
        }
        let read: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM encounters WHERE encounter_id = ?")
                .bind(cause)
                .fetch_one(&mut **tx)
                .await?;
        if read > 0 {
            return Ok("read_completed");
        }
        let draft: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM draft_revisions WHERE decision_id = ?)",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if draft {
            return Ok("draft_completed");
        }
        let agenda: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE event_kind = 'agenda_offered' AND cause_id = ?)",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if agenda {
            return Ok("agenda");
        }
        let news: Option<String> = sqlx::query_scalar(
            "SELECT event_kind FROM events WHERE cause_id = ?
             AND event_kind IN ('tool_request_answered', 'feed_updated')",
        )
        .bind(cause)
        .fetch_optional(&mut **tx)
        .await?;
        match news.as_deref() {
            Some("feed_updated") => return Ok("feed_updated"),
            Some(_) => return Ok("tool_request_answered"),
            None => {}
        }
        let idle: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE event_kind = 'idle_offered' AND cause_id = ?)",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if idle {
            return Ok("idle");
        }
        let lookup: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM decisions WHERE decision_id = ?
             AND json_extract(decision,'$.action.kind')='notebook'
             AND json_extract(decision,'$.action.operation.kind') IN ('search','open','list'))",
        )
        .bind(cause)
        .fetch_one(&mut **tx)
        .await?;
        if lookup {
            return Ok("notebook_result");
        }
        let sleep: Option<String> =
            sqlx::query_scalar("SELECT wake_reason FROM sleep_cycles WHERE cycle_id = ?")
                .bind(cause)
                .fetch_optional(&mut **tx)
                .await?;
        Ok(match sleep.as_deref() {
            Some("message") => "interrupted_sleep",
            Some("completed") => "sleep_completed",
            _ => "scheduled",
        })
    }

    // A message arriving before the first claim supplies the first decision's
    // context. Merge only the initial wake, never a later independent intention.
    pub(super) async fn merge_first_wake(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<()> {
        let cause: Option<String> = sqlx::query_scalar("SELECT cause_id FROM scheduled_wakes WHERE EXISTS (SELECT 1 FROM events WHERE event_kind = 'created' AND events.cause_id = scheduled_wakes.cause_id)")
            .fetch_optional(&mut **tx).await?;
        if let Some(cause) = cause {
            sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
                .bind(receipt)
                .bind(&cause)
                .execute(&mut **tx)
                .await?;
            sqlx::query("DELETE FROM scheduled_wakes")
                .execute(&mut **tx)
                .await?;
            event(
                tx,
                "wake",
                "observer",
                receipt,
                json!({"kind": "created", "cause_id": cause, "merged_with_message": true}),
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn schedule_wake(
        tx: &mut Transaction<'_, Sqlite>,
        cause: &str,
        seconds: u64,
    ) -> Result<()> {
        let life = state(tx).await?;
        let due = life.active_ms.saturating_add((seconds * 1000) as i64);
        let changed = sqlx::query(
            "INSERT INTO scheduled_wakes (life_id, wake_id, cause_id, due_active_ms)
             VALUES (?, ?, ?, ?)
             ON CONFLICT(life_id) DO UPDATE SET due_active_ms = excluded.due_active_ms,
                 cause_id = excluded.cause_id
             WHERE excluded.due_active_ms < scheduled_wakes.due_active_ms",
        )
        .bind(&life.id)
        .bind(Uuid::new_v4().to_string())
        .bind(cause)
        .bind(due)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if changed > 0 {
            event(
                tx,
                "wake_scheduled",
                "observer",
                cause,
                json!({"due_active_ms": due}),
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn enqueue_due_wake(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<()> {
        let wake: Option<(String, String)> = sqlx::query_as(
            "SELECT wake_id, cause_id FROM scheduled_wakes WHERE due_active_ms <= ?",
        )
        .bind(life.active_ms)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((receipt, cause)) = wake else {
            return Ok(());
        };
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM unmuted_inbox WHERE job_status IN ('pending', 'processing')",
        )
        .fetch_one(&mut **tx)
        .await?;
        if count >= self.config.max_pending_inputs as i64 {
            return Ok(());
        }
        sqlx::query("DELETE FROM scheduled_wakes")
            .execute(&mut **tx)
            .await?;
        Self::enqueue_wake(tx, life, &receipt, &cause).await
    }

    /// Queue a wake now. The life's own scheduled wake is not changed.
    pub(super) async fn enqueue_wake(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        cause: &str,
    ) -> Result<()> {
        sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'pending')")
            .bind(receipt).bind(&life.id).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
            .bind(receipt)
            .bind(cause)
            .execute(&mut **tx)
            .await?;
        let kind = Self::wake_kind(tx, cause).await?;
        event(
            tx,
            "wake",
            "observer",
            receipt,
            json!({"kind": kind, "cause_id": cause}),
        )
        .await?;
        Ok(())
    }

    /// True when work can run now. A wake or a deferred reply that is due
    /// later does not count: it must not stop the life until then.
    pub(super) async fn has_work_now(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM unmuted_inbox i LEFT JOIN inbox_attempts a USING (receipt_id)
                 WHERE i.job_status='processing'
                    OR (i.job_status='pending' AND COALESCE(a.retry_after_active_ms,0)<=?1))
                 OR EXISTS (SELECT 1 FROM scheduled_wakes WHERE due_active_ms<=?1)",
        )
        .bind(life.active_ms)
        .fetch_one(&mut **tx)
        .await?)
    }
}
