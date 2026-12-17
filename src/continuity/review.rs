//! Bounded, cycle-bound sleep reviews. Ratings never refresh memory strength.
use super::*;
use crate::inference::SleepReview;

/// A deferral counts only after this much active time since the encounter's
/// last review. Encounters reviewed more recently stay out of the next batch,
/// so rapid nap and wake cycles cannot use up deferrals and fade a memory.
pub(super) const MIN_DEFERRAL_GAP_MS: i64 = 6 * 3_600_000;

impl Store {
    pub(super) async fn review_status(tx: &mut Transaction<'_, Sqlite>) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT r.cycle_id, r.receipt_id, r.status, r.input_cutoff, (SELECT COUNT(*) FROM sleep_review_items i WHERE i.cycle_id = r.cycle_id) AS item_count FROM sleep_reviews r JOIN sleep_cycles s USING (cycle_id) ORDER BY s.started_active_ms DESC, s.rowid DESC LIMIT 1")
            .fetch_optional(&mut **tx).await?;
        Ok(row.map(|r| json!({"cycle_id": r.get::<String,_>("cycle_id"), "receipt_id": r.get::<String,_>("receipt_id"),
            "status": r.get::<String,_>("status"), "input_cutoff": r.get::<i64,_>("input_cutoff"),
            "item_count": r.get::<i64,_>("item_count"), "rule_version": "sleep-review-v1"})))
    }

    pub(super) async fn memory_strength(
        tx: &mut Transaction<'_, Sqlite>,
        id: &str,
        now: i64,
    ) -> Result<(f64, String)> {
        let row = sqlx::query(
            "SELECT stage, strength, strength_active_ms FROM memory_state WHERE encounter_id = ?",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
        let stage: String = row.get("stage");
        if stage == "faded" {
            return Ok((0.0, stage));
        }
        let f = Self::forgetfulness(tx).await?;
        let hours = now.saturating_sub(row.get("strength_active_ms")).max(0) as f64 / 3_600_000.0;
        let half_life = if stage == "long_term" { 720.0 } else { 12.0 };
        Ok((
            row.get::<f64, _>("strength") * 2.0_f64.powf(-2.0 * f * hours / half_life),
            stage,
        ))
    }

    pub(super) async fn prepare_review(
        tx: &mut Transaction<'_, Sqlite>,
        cycle: &str,
    ) -> Result<()> {
        let now = state(tx).await?.active_ms;
        let rows: Vec<String> = sqlx::query_scalar("SELECT m.encounter_id FROM memory_state m JOIN encounters e USING (encounter_id) JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE m.stage = 'short_term' AND w.granted = 1 AND (m.last_review_active_ms IS NULL OR m.last_review_active_ms <= ?) ORDER BY COALESCE(m.last_review_active_ms, -1), e.rowid LIMIT 8")
            .bind(now - MIN_DEFERRAL_GAP_MS).fetch_all(&mut **tx).await?;
        if rows.is_empty() {
            return Ok(());
        }
        let life = state(tx).await?;
        let receipt = Uuid::new_v4().to_string();
        let cutoff: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(rowid), 0) FROM encounters")
            .fetch_one(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'pending')")
            .bind(&receipt).bind(&life.id).execute(&mut **tx).await?;
        sqlx::query(
            "INSERT INTO sleep_reviews (cycle_id, receipt_id, input_cutoff) VALUES (?, ?, ?)",
        )
        .bind(cycle)
        .bind(&receipt)
        .bind(cutoff)
        .execute(&mut **tx)
        .await?;
        for id in rows {
            sqlx::query("INSERT INTO sleep_review_items (cycle_id, encounter_id) VALUES (?, ?)")
                .bind(cycle)
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
            .bind(&receipt)
            .bind(&receipt)
            .execute(&mut **tx)
            .await?;
        event(
            tx,
            "sleep_review_pending",
            "observer",
            cycle,
            json!({"receipt_id": receipt, "input_cutoff": cutoff}),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn review_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Option<Value>> {
        let cycle: Option<String> = sqlx::query_scalar("SELECT r.cycle_id FROM sleep_reviews r JOIN sleep_cycles s USING (cycle_id) WHERE r.receipt_id = ? AND r.status = 'pending' AND s.ended_active_ms IS NULL")
            .bind(receipt).fetch_optional(&mut **tx).await?;
        let Some(cycle) = cycle else {
            return Ok(None);
        };
        let rows = sqlx::query("SELECT e.encounter_id, e.work_id, e.revision, e.active_ms, w.title, m.deferrals, (SELECT assessment FROM opinions o WHERE o.encounter_id = e.encounter_id ORDER BY o.active_ms DESC, o.rowid DESC LIMIT 1) AS assessment FROM sleep_review_items i JOIN encounters e USING (encounter_id) JOIN memory_state m USING (encounter_id) JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE i.cycle_id = ? AND w.granted = 1 AND m.stage = 'short_term' ORDER BY e.rowid")
            .bind(&cycle).fetch_all(&mut **tx).await?;
        let items: Vec<Value> = rows.iter().map(|r| { let mut item = json!({"encounter_id": r.get::<String,_>("encounter_id"),
            "work_id": r.get::<String,_>("work_id"), "revision": r.get::<String,_>("revision"),
            "title": r.get::<String,_>("title"), "active_ms": r.get::<i64,_>("active_ms"),
            "assessment": r.get::<Option<String>,_>("assessment"), "prior_deferrals": r.get::<i64,_>("deferrals")}); super::reading::excerpt_assessment(&mut item); item }).collect();
        let mut context =
            json!({"cycle_id": cycle, "items": items, "rule_version": "sleep-review-v1"});
        context["development"] = Self::development_opportunity(tx, &cycle).await?;
        Ok(Some(context))
    }

    pub(super) async fn apply_review(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        review: &SleepReview,
    ) -> Result<()> {
        let context = Self::review_context(tx, receipt)
            .await?
            .ok_or(Error::Stale)?;
        if context["cycle_id"] != review.cycle_id {
            return Err(reject("review.cycle_mismatch", "review.cycle_id"));
        }
        if review.ratings.is_empty() && review.development.is_none() {
            return Err(reject("review.empty", "review.ratings"));
        }
        if review.ratings.len() > 8 {
            return Err(reject("review.too_many_ratings", "review.ratings"));
        }
        if let Some(development) = &review.development {
            Self::apply_development(tx, receipt, development, &context).await?;
        }
        let items = context["items"].as_array().ok_or(Error::Invalid)?;
        let mut seen = std::collections::BTreeSet::new();
        let now = state(tx).await?.active_ms;
        for rating in &review.ratings {
            if !rating.importance.is_finite() || !(0.0..=1.0).contains(&rating.importance) {
                return Err(reject(
                    "review.rating.importance_out_of_range",
                    "review.ratings[].importance",
                ));
            }
            if rating.reason.trim().is_empty() {
                return Err(reject(
                    "review.rating.reason_empty",
                    "review.ratings[].reason",
                ));
            }
            if rating.reason.len() > 512 {
                return Err(reject(
                    "review.rating.reason_too_long",
                    "review.ratings[].reason",
                ));
            }
            if !seen.insert(&rating.encounter_id) {
                return Err(reject(
                    "review.rating.duplicate_encounter",
                    "review.ratings[].encounter_id",
                ));
            }
            if !items
                .iter()
                .any(|item| item["encounter_id"] == rating.encounter_id)
            {
                return Err(reject(
                    "review.rating.encounter_not_in_batch",
                    "review.ratings[].encounter_id",
                ));
            }
            let (deferrals, last_review): (i64, Option<i64>) = sqlx::query_as(
                "SELECT deferrals, last_review_active_ms FROM memory_state WHERE encounter_id = ?",
            )
            .bind(&rating.encounter_id)
            .fetch_one(&mut **tx)
            .await?;
            let counts = last_review.is_none_or(|last| now - last >= MIN_DEFERRAL_GAP_MS);
            let (strength, prior) = Self::memory_strength(tx, &rating.encounter_id, now).await?;
            let stage = if rating.importance >= 0.7 {
                "long_term"
            } else if rating.importance >= 0.3 && deferrals < 3 {
                "short_term"
            } else {
                "faded"
            };
            sqlx::query("UPDATE memory_state SET stage = ?, strength = ?, strength_active_ms = ?, importance = ?, deferrals = ?, last_review_active_ms = ? WHERE encounter_id = ?")
                .bind(stage).bind(strength).bind(now).bind(rating.importance).bind(if stage == "short_term" && counts {deferrals + 1} else {deferrals})
                .bind(now).bind(&rating.encounter_id).execute(&mut **tx).await?;
            event(tx, "memory_reviewed", "observer", receipt,
                json!({"cycle_id": review.cycle_id, "encounter_id": rating.encounter_id, "prior_stage": prior,
                    "stage": stage, "strength": strength, "importance": rating.importance, "reason": rating.reason,
                    "rule_version": "sleep-review-v1", "origin": "provider_rating", "reinforced": false})).await?;
        }
        sqlx::query("UPDATE sleep_reviews SET status = 'completed' WHERE receipt_id = ?")
            .bind(receipt)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(super) async fn defer_review(tx: &mut Transaction<'_, Sqlite>, cycle: &str) -> Result<()> {
        sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE receipt_id IN (SELECT receipt_id FROM sleep_reviews WHERE cycle_id = ? AND status = 'pending') AND job_status IN ('pending', 'processing')")
            .bind(cycle).execute(&mut **tx).await?;
        sqlx::query("UPDATE sleep_reviews SET status = 'deferred' WHERE cycle_id = ? AND status = 'pending'")
            .bind(cycle).execute(&mut **tx).await?;
        Ok(())
    }
}
