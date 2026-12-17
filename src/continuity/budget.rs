//! Conservative host reservations: committed before the authoritative life claim.
use super::*;

impl Store {
    pub(super) async fn host_budget_snapshot(&self) -> Result<Value> {
        let mut tx = self.host.begin().await?;
        let last: i64 =
            sqlx::query_scalar("SELECT last_reserved_ms FROM budget_clock WHERE clock_id = 'host'")
                .fetch_one(&mut *tx)
                .await?;
        let hour = self.now().max(last) / 3_600_000;
        let reserved: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(reserved_tokens), 0) FROM token_reservations WHERE wall_hour = ?",
        )
        .bind(hour)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(
            json!({"unit": self.token_unit(), "limit": self.config.host_tokens_per_wall_hour,
            "reserved": reserved, "remaining": (self.config.host_tokens_per_wall_hour - reserved).max(0),
            "reservation_per_attempt": self.config.reservation(), "wall_hour": hour,
            "next_window_unix_ms": (hour + 1) * 3_600_000}),
        )
    }
    pub async fn inspect_host_budget(&self, p: &Principal) -> Result<Value> {
        if p.role != Role::Operator || p.life_scope != "*" {
            return Err(Error::Denied);
        }
        self.host_budget_snapshot().await
    }
    pub(super) async fn reserve_host_tokens(&self, reservation_id: &str) -> Result<bool> {
        let mut tx = self.host.begin().await?;
        let last: i64 =
            sqlx::query_scalar("SELECT last_reserved_ms FROM budget_clock WHERE clock_id = 'host'")
                .fetch_one(&mut *tx)
                .await?;
        let now = self.now().max(last);
        let reserved: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(reserved_tokens), 0) FROM token_reservations WHERE wall_hour = ?",
        )
        .bind(now / 3_600_000)
        .fetch_one(&mut *tx)
        .await?;
        if reserved + self.config.reservation() > self.config.host_tokens_per_wall_hour {
            return Ok(false);
        }
        sqlx::query("INSERT INTO token_reservations (reservation_id, wall_hour, reserved_tokens) VALUES (?, ?, ?)")
            .bind(reservation_id).bind(now / 3_600_000).bind(self.config.reservation()).execute(&mut *tx).await?;
        sqlx::query("UPDATE budget_clock SET last_reserved_ms = ? WHERE clock_id = 'host'")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }
    /// Record a malformed answer and reserve tokens to ask for it once more.
    pub(crate) async fn reserve_decision_retry(
        &self,
        job: &Job,
        error: &crate::inference::InferenceError,
        captured: Option<crate::inference::RejectedOutput>,
    ) -> Result<String> {
        let pool = self.pool(&job.life_id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        let claimed: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM inbox JOIN inbox_attempts USING (receipt_id)
             WHERE receipt_id = ? AND job_status = 'processing' AND claim_epoch = ?
             AND reservation_id = ?)",
        )
        .bind(&job.receipt_id)
        .bind(job.epoch)
        .bind(&job.reservation_id)
        .fetch_one(&mut *tx)
        .await?;
        if life.status != "running" || life.epoch != job.epoch || !claimed {
            return Err(Error::Stale);
        }
        tick(&mut tx, self.now()).await?;
        let active_hour = state(&mut tx).await?.active_ms / 3_600_000;
        let reservation = self.reserve_followup(&mut tx, job, active_hour).await?;
        let attempt = self
            .record_failed_attempt(&mut tx, job, error, captured)
            .await?;
        event(
            &mut tx,
            "inference_retried",
            "observer",
            &job.receipt_id,
            json!({"error": error.to_string(), "attempt_id": attempt}),
        )
        .await?;
        tx.commit().await?;
        Ok(reservation)
    }

    pub(super) async fn reserve_followup(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        job: &Job,
        active_hour: i64,
    ) -> Result<String> {
        let reserved: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(reserved_tokens), 0) FROM work_reservations WHERE active_hour = ?",
        )
        .bind(active_hour)
        .fetch_one(&mut **tx)
        .await?;
        let reservation_id = Uuid::new_v4().to_string();
        if reserved + self.config.reservation() > self.config.life_tokens_per_active_hour
            || !self.reserve_host_tokens(&reservation_id).await?
        {
            return Err(Error::Overloaded);
        }
        sqlx::query("INSERT INTO work_reservations (reservation_id, receipt_id, epoch, active_hour, reserved_tokens) VALUES (?, ?, ?, ?, ?)")
            .bind(&reservation_id).bind(&job.receipt_id).bind(job.epoch).bind(active_hour)
            .bind(self.config.reservation()).execute(&mut **tx).await?;
        Ok(reservation_id)
    }

    /// Only the built-in local worker supplies checked tokenizer usage. Failed,
    /// interrupted, and unverified calls keep their full reservation.
    pub(crate) async fn settle_local_usage(
        &self,
        job: &Job,
        reservation_id: &str,
        usage: crate::inference::Usage,
    ) -> Result<()> {
        let Some(actual) = usage
            .input_tokens
            .checked_add(usage.output_tokens)
            .and_then(|total| i64::try_from(total).ok())
        else {
            return Err(Error::Invalid);
        };
        let limit = self.config.reservation();
        if usage.input_tokens == 0 || usage.output_tokens == 0 || actual > limit {
            return Err(Error::Invalid);
        }
        if actual == limit {
            return Ok(());
        }

        let pool = self.pool(&job.life_id).await?;
        let mut tx = pool.begin().await?;
        let changed = sqlx::query(
            "UPDATE work_reservations SET reserved_tokens = ?
             WHERE reservation_id = ? AND receipt_id = ? AND epoch = ? AND reserved_tokens = ?
               AND EXISTS (SELECT 1 FROM lifecycle WHERE lifecycle_status = 'running' AND epoch = ?)
               AND EXISTS (SELECT 1 FROM inbox JOIN inbox_attempts USING (receipt_id)
                           WHERE receipt_id = ? AND job_status = 'processing' AND claim_epoch = ?
                             AND reservation_id = ?)",
        )
        .bind(actual)
        .bind(reservation_id)
        .bind(&job.receipt_id)
        .bind(job.epoch)
        .bind(limit)
        .bind(job.epoch)
        .bind(&job.receipt_id)
        .bind(job.epoch)
        .bind(&job.reservation_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed == 0 {
            return Ok(());
        }
        // Commit verified usage to the host first. A crash before the life
        // commit conservatively leaves the life charged the original amount.
        let host = sqlx::query(
            "UPDATE token_reservations SET reserved_tokens = ?
             WHERE reservation_id = ? AND reserved_tokens IN (?, ?)",
        )
        .bind(actual)
        .bind(reservation_id)
        .bind(limit)
        .bind(actual)
        .execute(&self.host)
        .await?
        .rows_affected();
        if host != 1 {
            return Err(Error::Invalid);
        }
        event(
            &mut tx, "work_usage_settled", "observer", &job.receipt_id,
            json!({"reservation_id": reservation_id, "reserved_tokens":limit, "charged_tokens":actual}),
        ).await?;
        tx.commit().await?;
        Ok(())
    }
}
