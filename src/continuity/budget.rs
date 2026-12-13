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
            json!({"unit": "fixture_byte_tokens", "limit": self.config.host_tokens_per_wall_hour,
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
}
