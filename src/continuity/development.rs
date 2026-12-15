//! Slow, evidence-bound development; seeds and core values remain immutable.
use super::*;
use crate::inference::{Development, TraitTarget};
use std::collections::BTreeSet;

impl Store {
    pub(super) async fn initialize_traits(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
        let seed: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
            .fetch_one(&mut **tx)
            .await?;
        let seed: Value = serde_json::from_str(&seed)?;
        let axes = [
            TraitTarget::Extraversion,
            TraitTarget::Intuition,
            TraitTarget::Thinking,
            TraitTarget::Judging,
        ];
        let drives = [
            TraitTarget::Curiosity,
            TraitTarget::Connection,
            TraitTarget::Mastery,
            TraitTarget::Expression,
            TraitTarget::Autonomy,
            TraitTarget::Rest,
        ];
        for (i, target) in axes.into_iter().chain(drives).enumerate() {
            let value = if i < 4 {
                seed["personality"]["coordinates"][i].as_f64()
            } else {
                seed["drives"][target.name()].as_f64()
            }
            .ok_or(Error::Invalid)?;
            sqlx::query("INSERT OR IGNORE INTO trait_state (target, value) VALUES (?, ?)")
                .bind(target.name())
                .bind(value)
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }
    pub(super) async fn trait_value(
        tx: &mut Transaction<'_, Sqlite>,
        target: TraitTarget,
    ) -> Result<f64> {
        Ok(
            sqlx::query_scalar("SELECT value FROM trait_state WHERE target = ?")
                .bind(target.name())
                .fetch_one(&mut **tx)
                .await?,
        )
    }
    pub(super) async fn personality_context(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let e = Self::trait_value(tx, TraitTarget::Extraversion).await?;
        let n = Self::trait_value(tx, TraitTarget::Intuition).await?;
        let t = Self::trait_value(tx, TraitTarget::Thinking).await?;
        let j = Self::trait_value(tx, TraitTarget::Judging).await?;
        Ok(
            json!({"social_attention": if e < -0.2 {"quiet company or solitude"} else if e > 0.2 {"engagement with others"} else {"balanced"},
            "attention": if n < -0.2 {"concrete particulars"} else if n > 0.2 {"patterns and possibilities"} else {"balanced"},
            "evaluation": if t < -0.2 {"interpersonal implications"} else if t > 0.2 {"analytical consistency"} else {"balanced"},
            "planning": if j < -0.2 {"open to a change of plan"} else if j > 0.2 {"prefer continuity of plans"} else {"balanced"}}),
        )
    }
    pub(super) async fn development_status(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let rows =
            sqlx::query("SELECT target, value, last_changed_day FROM trait_state ORDER BY target")
                .fetch_all(&mut **tx)
                .await?;
        let values: Vec<Value> = rows.iter().map(|r| json!({"target": r.get::<String,_>("target"), "value": r.get::<f64,_>("value"), "last_changed_active_day": r.get::<Option<i64>,_>("last_changed_day")})).collect();
        Ok(
            json!({"rule_version": "development-v1", "traits": values, "core_values_mutable": false}),
        )
    }
    pub(super) async fn apply_development(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        proposal: &Development,
        context: &Value,
    ) -> Result<()> {
        let supporting: BTreeSet<_> = proposal.supporting.iter().collect();
        let conflicting: BTreeSet<_> = proposal.conflicting.iter().collect();
        let checks = [
            (
                supporting.is_empty() || supporting.len() > 8,
                "development.supporting_count",
                "review.development.supporting",
            ),
            (
                conflicting.len() > 8,
                "development.conflicting_count",
                "review.development.conflicting",
            ),
            (
                supporting.len() != proposal.supporting.len()
                    || conflicting.len() != proposal.conflicting.len(),
                "development.duplicate_evidence",
                "review.development.supporting",
            ),
            (
                !supporting.is_disjoint(&conflicting),
                "development.evidence_overlap",
                "review.development.conflicting",
            ),
            (
                proposal.changes.len() > 10,
                "development.too_many_changes",
                "review.development.changes",
            ),
            (
                proposal.changes.is_empty() && proposal.self_image.is_none(),
                "development.empty",
                "review.development.changes",
            ),
            (
                proposal.reason.trim().is_empty(),
                "development.reason_empty",
                "review.development.reason",
            ),
            (
                proposal.reason.len() > 512,
                "development.reason_too_long",
                "review.development.reason",
            ),
        ];
        if let Some((_, code, field)) = checks.into_iter().find(|(hit, _, _)| *hit) {
            return Err(reject(code, field));
        }
        if let Some(image) = &proposal.self_image {
            if image.body.trim().is_empty() || image.body.len() > 2048 {
                return Err(reject(
                    "development.self_image.body_length",
                    "review.development.self_image.body",
                ));
            }
            if !image.confidence.is_finite() || !(0.0..=1.0).contains(&image.confidence) {
                return Err(reject(
                    "development.self_image.confidence_out_of_range",
                    "review.development.self_image.confidence",
                ));
            }
        }
        let now = state(tx).await?.active_ms;
        let day = now / 86_400_000;
        let mut times = Vec::new();
        for id in supporting.union(&conflicting) {
            if !context["items"]
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .any(|i| i["encounter_id"] == **id)
            {
                return Err(reject(
                    "development.evidence_not_in_batch",
                    "review.development.supporting",
                ));
            }
            if Self::memory_strength(tx, id, now).await?.0 < 0.05 {
                return Err(reject(
                    "development.evidence_faded",
                    "review.development.supporting",
                ));
            }
            let at: i64 =
                sqlx::query_scalar("SELECT active_ms FROM encounters WHERE encounter_id = ?")
                    .bind(*id)
                    .fetch_one(&mut **tx)
                    .await?;
            if supporting.contains(id) {
                times.push(at);
            }
        }
        if !proposal.changes.is_empty() && times.len() < 3 {
            return Err(reject(
                "development.sources_insufficient",
                "review.development.supporting",
            ));
        }
        if !proposal.changes.is_empty()
            && times.iter().max().unwrap() - times.iter().min().unwrap() < 2 * 86_400_000
        {
            return Err(reject(
                "development.span_insufficient",
                "review.development.supporting",
            ));
        }
        let evidence_hash = digest(&serde_json::to_string(&supporting)?);
        let used: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM development_sets WHERE evidence_hash = ?)",
        )
        .bind(&evidence_hash)
        .fetch_one(&mut **tx)
        .await?;
        if used {
            return Err(Error::Conflict);
        }
        let mut targets = BTreeSet::new();
        let mut updates = Vec::new();
        for change in &proposal.changes {
            if !change.delta.is_finite() || change.delta == 0.0 || change.delta.abs() > 0.05 {
                return Err(reject(
                    "development.change.delta_out_of_range",
                    "review.development.changes[].delta",
                ));
            }
            if !targets.insert(change.target) {
                return Err(reject(
                    "development.change.duplicate_target",
                    "review.development.changes[].target",
                ));
            }
            let row =
                sqlx::query("SELECT value, last_changed_day FROM trait_state WHERE target = ?")
                    .bind(change.target.name())
                    .fetch_one(&mut **tx)
                    .await?;
            if row
                .get::<Option<i64>, _>("last_changed_day")
                .is_some_and(|last| last >= day)
            {
                return Err(Error::Conflict);
            }
            let before: f64 = row.get("value");
            let after = (before + change.delta).clamp(
                if change.target.is_personality() {
                    -1.0
                } else {
                    0.0
                },
                1.0,
            );
            sqlx::query("UPDATE trait_state SET value = ?, last_changed_day = ? WHERE target = ?")
                .bind(after)
                .bind(day)
                .bind(change.target.name())
                .execute(&mut **tx)
                .await?;
            updates.push(json!({"target": change.target, "before": before, "after": after}));
        }
        sqlx::query("INSERT INTO development_sets (evidence_hash, decision_id, supporting, conflicting, active_ms) VALUES (?, ?, ?, ?, ?)")
            .bind(evidence_hash).bind(receipt).bind(serde_json::to_string(&proposal.supporting)?).bind(serde_json::to_string(&proposal.conflicting)?).bind(now).execute(&mut **tx).await?;
        if let Some(image) = &proposal.self_image {
            sqlx::query("INSERT INTO self_images (self_image_id, body, confidence, supporting, conflicting, active_ms) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(receipt).bind(&image.body).bind(image.confidence).bind(serde_json::to_string(&proposal.supporting)?).bind(serde_json::to_string(&proposal.conflicting)?).bind(now).execute(&mut **tx).await?;
        }
        event(tx, "development_consolidated", "observer", receipt, json!({"updates": updates, "self_image": proposal.self_image,
            "supporting": proposal.supporting, "conflicting": proposal.conflicting, "reason": proposal.reason,
            "active_day": day, "core_values_changed": false, "origin": "provider_proposal", "rule_version": "development-v1"})).await?;
        Ok(())
    }

    pub(super) async fn self_image_records(
        tx: &mut Transaction<'_, Sqlite>,
        now: Option<i64>,
    ) -> Result<Vec<Value>> {
        let rows =
            sqlx::query("SELECT * FROM self_images ORDER BY active_ms DESC, rowid DESC LIMIT ?")
                .bind(if now.is_some() { 1 } else { 32 })
                .fetch_all(&mut **tx)
                .await?;
        let mut items = Vec::new();
        for r in rows {
            let supporting: Vec<String> = serde_json::from_str(r.get("supporting"))?;
            let conflicting: Vec<String> = serde_json::from_str(r.get("conflicting"))?;
            let mut eligible = true;
            for id in supporting.iter().chain(&conflicting) {
                let granted: bool = sqlx::query_scalar("SELECT w.granted FROM encounters e JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE e.encounter_id = ?")
                    .bind(id).fetch_one(&mut **tx).await?;
                if !granted
                    || (now.is_some()
                        && Self::memory_strength(tx, id, now.unwrap()).await?.0 < 0.05)
                {
                    eligible = false;
                }
            }
            if eligible {
                items.push(json!({"self_image_id": r.get::<String,_>("self_image_id"), "body": r.get::<String,_>("body"),
                "confidence": r.get::<f64,_>("confidence"), "supporting": supporting, "conflicting": conflicting,
                "active_ms": r.get::<i64,_>("active_ms"), "origin": "self_account", "independent_evidence": false}));
            }
        }
        Ok(items)
    }
    pub async fn inspect_self_image(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let items = Self::self_image_records(&mut tx, None).await?;
        tx.commit().await?;
        Ok(json!({"items": items, "limit": 32}))
    }
}
