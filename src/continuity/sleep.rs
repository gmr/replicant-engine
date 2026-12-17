//! Durable rest intervals. Waking is a state transaction, never an inference effect.
use super::*;
use chrono::{DateTime, Timelike};

impl Store {
    pub(super) async fn offer_bedtime(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        wall_ms: i64,
    ) -> Result<()> {
        let context = Self::bedtime_context(tx, wall_ms).await?;
        let local =
            DateTime::parse_from_rfc3339(context["local_time"].as_str().ok_or(Error::Invalid)?)
                .map_err(|_| Error::Invalid)?;
        let bedtime = context["preferred_bedtime"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let time =
            chrono::NaiveTime::parse_from_str(bedtime, "%H:%M").map_err(|_| Error::Invalid)?;
        let since = (i64::from(local.hour() * 60 + local.minute())
            - i64::from(time.hour() * 60 + time.minute()))
        .rem_euclid(1440);
        if since >= 60 {
            return Ok(());
        }
        // Anchor a bedtime crossing midnight to the date on which it began.
        let date = if local.time() < time {
            local.date_naive().pred_opt().ok_or(Error::Invalid)?
        } else {
            local.date_naive()
        }
        .to_string();
        let last: Option<String> =
            sqlx::query_scalar("SELECT local_date FROM bedtime_opportunities")
                .fetch_optional(&mut **tx)
                .await?;
        if last.is_some_and(|last| last >= date) {
            return Ok(());
        }
        let pending: Option<String> = sqlx::query_scalar("SELECT receipt_id FROM unmuted_inbox WHERE job_status = 'pending' ORDER BY created_at, receipt_id LIMIT 1")
            .fetch_optional(&mut **tx).await?;
        let merged = pending.is_some();
        let receipt = pending.unwrap_or_else(|| Uuid::new_v4().to_string());
        if !merged {
            sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'pending')")
                .bind(&receipt).bind(&life.id).execute(&mut **tx).await?;
            sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
                .bind(&receipt)
                .bind(&receipt)
                .execute(&mut **tx)
                .await?;
        }
        sqlx::query("INSERT INTO bedtime_opportunities (life_id, local_date, receipt_id) VALUES (?, ?, ?) ON CONFLICT(life_id) DO UPDATE SET local_date = excluded.local_date, receipt_id = excluded.receipt_id")
            .bind(&life.id).bind(&date).bind(&receipt).execute(&mut **tx).await?;
        event(
            tx,
            "bedtime_opportunity",
            "observer",
            &receipt,
            json!({"local_date": date, "merged_with_input": merged, "daily_routine": context}),
        )
        .await?;
        if !merged {
            event(
                tx,
                "wake",
                "observer",
                &receipt,
                json!({"kind": "bedtime", "cause_id": receipt}),
            )
            .await?;
        }
        Ok(())
    }

    pub(super) async fn bedtime_context(
        tx: &mut Transaction<'_, Sqlite>,
        wall_ms: i64,
    ) -> Result<Value> {
        let seed: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
            .fetch_one(&mut **tx)
            .await?;
        let seed: Value = serde_json::from_str(&seed)?;
        let sleep = &seed["sleep"];
        let zone: chrono_tz::Tz = sleep["timezone"]
            .as_str()
            .ok_or(Error::Invalid)?
            .parse()
            .map_err(|_| Error::Invalid)?;
        let local = DateTime::from_timestamp_millis(wall_ms)
            .ok_or(Error::Invalid)?
            .with_timezone(&zone);
        let bedtime = sleep["preferred_bedtime"].as_str().ok_or(Error::Invalid)?;
        let (hour, minute) = bedtime.split_once(':').ok_or(Error::Invalid)?;
        let bedtime_minutes: i64 = hour.parse::<i64>().map_err(|_| Error::Invalid)? * 60
            + minute.parse::<i64>().map_err(|_| Error::Invalid)?;
        let since =
            (i64::from(local.hour() * 60 + local.minute()) - bedtime_minutes).rem_euclid(1440);
        let target = sleep["target_hours"].as_f64().ok_or(Error::Invalid)?;
        Ok(
            json!({"rule_version": "local-bedtime-v1", "timezone": zone.name(),
            "local_time": local.to_rfc3339(), "preferred_bedtime": bedtime,
            "target_hours": target,
            "tendency": if (since as f64) < target * 60.0 {"usual_rest_window"}
                else if since >= 1380 {"approaching_bedtime"} else {"outside_rest_window"}}),
        )
    }

    pub(super) async fn interruption_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        active_ms: i64,
    ) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT s.cycle_id, s.started_active_ms, s.due_active_ms, s.ended_active_ms FROM wake_inputs w JOIN sleep_cycles s ON s.cycle_id = w.cause_id JOIN inbox i ON i.receipt_id = w.receipt_id WHERE w.receipt_id = ? AND s.wake_reason = 'message' AND i.body != ''")
            .bind(receipt).fetch_optional(&mut **tx).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let extraversion =
            Self::trait_value(tx, crate::inference::TraitTarget::Extraversion).await?;
        let judging = Self::trait_value(tx, crate::inference::TraitTarget::Judging).await?;
        let ended: i64 = row.get("ended_active_ms");
        let started: i64 = row.get("started_active_ms");
        let due: i64 = row.get("due_active_ms");
        let rest = Self::rest_snapshot(tx, active_ms).await?;
        let felt = Self::felt_state(&Self::affect_snapshot(tx, active_ms).await?);
        Ok(Some(json!({"rule_version": "interruption-context-v1",
            "cycle_id": row.get::<String, _>("cycle_id"), "rest_ms": ended - started,
            "remaining_sleep_ms": due.saturating_sub(active_ms).max(0),
            "rest": rest["felt"], "mood": {"valence": felt["valence"], "arousal": felt["arousal"]},
            "social_pull": if extraversion < -0.2 {"quiet company or solitude"} else if extraversion > 0.2 {"engagement with others"} else {"balanced"},
            "routine_pull": if judging < -0.2 {"open to a change of plan"} else if judging > 0.2 {"prefer continuity of plans"} else {"balanced"}})))
    }

    pub(super) async fn apply_interruption(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        appraisal: &crate::inference::InterruptionAppraisal,
    ) -> Result<()> {
        if !appraisal.welcome.is_finite() || !(-1.0..=1.0).contains(&appraisal.welcome) {
            return Err(Error::Invalid);
        }
        let now = state(tx).await?.active_ms;
        let inputs = Self::interruption_context(tx, receipt, now)
            .await?
            .ok_or(Error::Invalid)?;
        if inputs["cycle_id"] != appraisal.cycle_id {
            return Err(Error::Invalid);
        }
        let used: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM interruption_appraisals WHERE cycle_id = ?")
                .bind(&appraisal.cycle_id)
                .fetch_one(&mut **tx)
                .await?;
        if used != 0 {
            return Err(Error::Conflict);
        }
        sqlx::query("INSERT INTO interruption_appraisals (cycle_id, decision_id, welcome, active_ms, inputs) VALUES (?, ?, ?, ?, ?)")
            .bind(&appraisal.cycle_id).bind(receipt).bind(appraisal.welcome).bind(now).bind(inputs.to_string())
            .execute(&mut **tx).await?;
        event(tx, "interruption_appraised", "observer", receipt,
            json!({"cycle_id": appraisal.cycle_id, "welcome": appraisal.welcome, "inputs": inputs,
                "origin": "provider_appraisal", "trust_changed": false, "stable_traits_changed": false})).await?;
        Ok(())
    }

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

    /// Remove all tiredness at the operator's request. A sleeping life wakes.
    pub async fn refresh(&self, p: &Principal, id: &str, key: &str) -> Result<Life> {
        p.allows(id, &[Role::Operator])?;
        let cid = command_id(p, key)?;
        let hash = digest("refresh");
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(serde_json::from_value(value)?);
        }
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        tick(&mut tx, self.now()).await?;
        Self::end_sleep(&mut tx, None, "refreshed_by_creator").await?;
        let life = state(&mut tx).await?;
        sqlx::query("UPDATE rest SET pressure = 0, updated_active_ms = ?")
            .bind(life.active_ms)
            .execute(&mut *tx)
            .await?;
        event(
            &mut tx,
            "rest_refreshed",
            "observer",
            &cid,
            json!({"actor_id": p.actor_id}),
        )
        .await?;
        let life = state(&mut tx).await?;
        save_command(&mut tx, &cid, &hash, &serde_json::to_value(&life)?).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(life)
    }

    /// Put an awake life to sleep at the operator's request, with a dream. The
    /// usual length is a nap by day and a full night near or in the night.
    pub async fn put_to_sleep(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        seconds: Option<u64>,
    ) -> Result<Life> {
        p.allows(id, &[Role::Operator])?;
        if seconds.is_some_and(|seconds| !(1..86400).contains(&seconds)) {
            return Err(Error::Invalid);
        }
        let cid = command_id(p, key)?;
        let hash = digest(&format!("sleep:{seconds:?}"));
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(serde_json::from_value(value)?);
        }
        let life = state(&mut tx).await?;
        match life.status.as_str() {
            "running" => {}
            "removed" => return Err(Error::NotFound),
            _ => return Err(Error::Conflict),
        }
        tick(&mut tx, self.now()).await?;
        let routine = Self::bedtime_context(&mut tx, self.now()).await?;
        let usual = if routine["tendency"] == "outside_rest_window" {
            1800
        } else {
            28800
        };
        let seconds = seconds.unwrap_or(usual);
        // Interrupt the current turn. If it answers a message, `start_sleep`
        // finds that message and refuses, and nothing changes.
        sqlx::query("UPDATE inbox SET job_status = 'pending', claim_epoch = NULL WHERE job_status = 'processing'")
            .execute(&mut *tx)
            .await?;
        // A sleep belongs to an input. This one never gets a turn.
        let receipt = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'cancelled')")
            .bind(&receipt)
            .bind(&life.id)
            .execute(&mut *tx)
            .await?;
        event(
            &mut tx,
            "sleep_requested",
            "observer",
            &receipt,
            json!({"actor_id": p.actor_id, "duration_seconds": seconds}),
        )
        .await?;
        Self::start_sleep(&mut tx, &receipt, seconds, true).await?;
        let life = state(&mut tx).await?;
        save_command(&mut tx, &cid, &hash, &serde_json::to_value(&life)?).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(life)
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
        request_dream: bool,
    ) -> Result<()> {
        // A message accepted during inference must not be stranded by a later
        // sleep commit. The provider can choose again on that pending input.
        let messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM unmuted_inbox WHERE job_status = 'pending' AND body != ''",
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
        Self::prepare_review(tx, &cycle).await?;
        if request_dream {
            Self::prepare_dream(tx, &cycle).await?;
        }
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
        Self::defer_review(tx, &cycle).await?;
        Self::cancel_dream(tx, &cycle).await?;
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
        let row = sqlx::query("SELECT cycle_id, started_active_ms, due_active_ms, ended_active_ms, wake_reason, EXISTS(SELECT 1 FROM events WHERE cause_id=decision_id AND event_kind='sleep_requested') AS by_creator FROM sleep_cycles ORDER BY started_active_ms DESC, rowid DESC LIMIT 1")
            .fetch_optional(&mut **tx).await?;
        Ok(row.map(|row| {
            let start: i64 = row.get("started_active_ms");
            let due: i64 = row.get("due_active_ms");
            let ended: Option<i64> = row.get("ended_active_ms");
            json!({"cycle_id": row.get::<String, _>("cycle_id"), "state": if ended.is_none() {"asleep"} else {"awake"},
                "started_active_ms": start, "due_active_ms": due, "ended_active_ms": ended,
                "rest_ms": ended.unwrap_or(active_ms.min(due)).saturating_sub(start).max(0),
                "remaining_ms": if ended.is_none() {due.saturating_sub(active_ms).max(0)} else {0},
                "started_by": if row.get("by_creator") {"creator"} else {"self"},
                "wake_reason": row.get::<Option<String>, _>("wake_reason")})
        }))
    }
}
