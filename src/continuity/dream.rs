//! Optional imagined scenes, isolated from observed evidence and external effects.
use super::*;
use crate::inference::Dream;

impl Store {
    pub(super) async fn dream_status(tx: &mut Transaction<'_, Sqlite>) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT d.cycle_id, d.receipt_id, d.status, EXISTS (SELECT 1 FROM dreams m WHERE m.dream_id = d.receipt_id AND m.remembered IS NOT NULL) AS retained FROM dream_jobs d JOIN sleep_cycles s USING (cycle_id) ORDER BY s.started_active_ms DESC, s.rowid DESC LIMIT 1")
            .fetch_optional(&mut **tx).await?;
        Ok(row.map(|r| json!({"cycle_id": r.get::<String,_>("cycle_id"), "receipt_id": r.get::<String,_>("receipt_id"),
            "status": r.get::<String,_>("status"), "remembered_fragment": r.get::<bool,_>("retained"), "rule_version": "dream-v1"})))
    }

    pub(super) async fn prepare_dream(tx: &mut Transaction<'_, Sqlite>, cycle: &str) -> Result<()> {
        let life = state(tx).await?;
        let ids: Vec<String> = sqlx::query_scalar("SELECT e.encounter_id FROM encounters e JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision JOIN memory_state m USING (encounter_id) WHERE w.granted = 1 AND m.stage != 'faded' ORDER BY e.active_ms DESC, e.rowid DESC LIMIT 64")
            .fetch_all(&mut **tx).await?;
        let receipt = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO inbox (receipt_id, sender_id, body, job_status) VALUES (?, ?, '', 'pending')")
            .bind(&receipt).bind(&life.id).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO dream_jobs (cycle_id, receipt_id) VALUES (?, ?)")
            .bind(cycle)
            .bind(&receipt)
            .execute(&mut **tx)
            .await?;
        let mut count = 0;
        for id in ids {
            if Self::memory_strength(tx, &id, life.active_ms).await?.0 < 0.05 {
                continue;
            }
            sqlx::query("INSERT INTO dream_inputs (cycle_id, encounter_id) VALUES (?, ?)")
                .bind(cycle)
                .bind(id)
                .execute(&mut **tx)
                .await?;
            count += 1;
            if count == 8 {
                break;
            }
        }
        sqlx::query("INSERT INTO wake_inputs (receipt_id, cause_id) VALUES (?, ?)")
            .bind(&receipt)
            .bind(&receipt)
            .execute(&mut **tx)
            .await?;
        event(
            tx,
            "dream_requested",
            "observer",
            cycle,
            json!({"receipt_id": receipt, "input_count": count}),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn dream_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        now: i64,
    ) -> Result<Option<Value>> {
        let cycle: Option<String> = sqlx::query_scalar("SELECT d.cycle_id FROM dream_jobs d JOIN sleep_cycles s USING (cycle_id) WHERE d.receipt_id = ? AND d.status = 'pending' AND s.ended_active_ms IS NULL AND NOT EXISTS (SELECT 1 FROM sleep_reviews r WHERE r.cycle_id = d.cycle_id AND r.status = 'pending')")
            .bind(receipt).fetch_optional(&mut **tx).await?;
        let Some(cycle) = cycle else {
            return Ok(None);
        };
        let rows = sqlx::query("SELECT e.encounter_id, w.title, e.work_id, e.revision, (SELECT assessment FROM opinions o WHERE o.encounter_id = e.encounter_id ORDER BY o.active_ms DESC, o.rowid DESC LIMIT 1) AS assessment FROM dream_inputs d JOIN encounters e USING (encounter_id) JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE d.cycle_id = ? AND w.granted = 1 ORDER BY e.rowid")
            .bind(&cycle).fetch_all(&mut **tx).await?;
        let mut items = Vec::new();
        for r in rows {
            let id: String = r.get("encounter_id");
            if Self::memory_strength(tx, &id, now).await?.0 < 0.05 {
                continue;
            }
            let mut item = json!({"encounter_id": id, "title": r.get::<String,_>("title"), "work_id": r.get::<String,_>("work_id"),
                "revision": r.get::<String,_>("revision"), "assessment": r.get::<Option<String>,_>("assessment")});
            super::reading::excerpt_assessment(&mut item);
            items.push(item);
        }
        Ok(Some(
            json!({"cycle_id": cycle, "sources": items, "origin": "dream", "independent_evidence": false, "rule_version": "dream-v1"}),
        ))
    }

    pub(super) async fn apply_dream(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        dream: Option<&Dream>,
    ) -> Result<()> {
        let now = state(tx).await?.active_ms;
        let context = Self::dream_context(tx, receipt, now)
            .await?
            .ok_or(Error::Stale)?;
        if let Some(dream) = dream {
            let distinct = dream
                .evidence_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let sources = context["sources"].as_array().expect("sources array");
            let checks = [
                (
                    context["cycle_id"] != dream.cycle_id,
                    "dream.cycle_mismatch",
                    "dream.cycle_id",
                ),
                (
                    dream.scene.trim().is_empty() || dream.scene.len() > 2048,
                    "dream.scene_length",
                    "dream.scene",
                ),
                (
                    dream
                        .remembered
                        .as_ref()
                        .is_some_and(|s| s.trim().is_empty() || s.len() > 1024),
                    "dream.remembered_length",
                    "dream.remembered",
                ),
                (
                    dream.evidence_ids.is_empty() || dream.evidence_ids.len() > 8,
                    "dream.evidence_count",
                    "dream.evidence_ids",
                ),
                (
                    distinct != dream.evidence_ids.len(),
                    "dream.duplicate_evidence",
                    "dream.evidence_ids",
                ),
                (
                    dream
                        .evidence_ids
                        .iter()
                        .any(|id| !sources.iter().any(|s| s["encounter_id"] == *id)),
                    "dream.evidence_not_in_sources",
                    "dream.evidence_ids",
                ),
            ];
            if let Some((_, code, field)) = checks.into_iter().find(|(hit, _, _)| *hit) {
                return Err(reject(code, field));
            }
            sqlx::query("INSERT INTO dreams (dream_id, cycle_id, scene, remembered, active_ms) VALUES (?, ?, ?, ?, ?)")
                .bind(receipt).bind(&dream.cycle_id).bind(&dream.scene).bind(&dream.remembered).bind(now).execute(&mut **tx).await?;
            for id in &dream.evidence_ids {
                sqlx::query("INSERT INTO dream_sources (dream_id, encounter_id) VALUES (?, ?)")
                    .bind(receipt)
                    .bind(id)
                    .execute(&mut **tx)
                    .await?;
            }
            event(tx, "dream_recorded", "observer", receipt, json!({"cycle_id": dream.cycle_id, "origin": "dream",
                "scene": dream.scene, "remembered": dream.remembered, "evidence_ids": dream.evidence_ids, "independent_evidence": false,
                "belief_changed": false, "trust_changed": false, "rule_version": "dream-v1"})).await?;
        }
        sqlx::query("UPDATE dream_jobs SET status = ? WHERE receipt_id = ?")
            .bind(if dream.is_some() {
                "completed"
            } else {
                "declined"
            })
            .bind(receipt)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(super) async fn cancel_dream(tx: &mut Transaction<'_, Sqlite>, cycle: &str) -> Result<()> {
        sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE receipt_id IN (SELECT receipt_id FROM dream_jobs WHERE cycle_id = ? AND status = 'pending') AND job_status IN ('pending', 'processing')")
            .bind(cycle).execute(&mut **tx).await?;
        sqlx::query(
            "UPDATE dream_jobs SET status = 'cancelled' WHERE cycle_id = ? AND status = 'pending'",
        )
        .bind(cycle)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    pub(super) async fn recalled_dreams(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
    ) -> Result<Vec<Value>> {
        let rows = sqlx::query("SELECT d.dream_id, d.remembered, d.active_ms, json_group_array(ds.encounter_id) AS evidence_ids FROM dreams d JOIN sleep_cycles s USING (cycle_id) JOIN dream_sources ds USING (dream_id) JOIN encounters e USING (encounter_id) JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE s.ended_active_ms IS NOT NULL AND d.remembered IS NOT NULL GROUP BY d.dream_id HAVING MIN(w.granted) = 1 ORDER BY d.active_ms DESC, d.rowid DESC LIMIT 64")
            .fetch_all(&mut **tx).await?;
        let f = Self::forgetfulness(tx).await?;
        let mut items = Vec::new();
        for r in rows {
            let ids: Vec<String> = serde_json::from_str(r.get("evidence_ids"))?;
            let mut strength = Self::strength(f, now, r.get("active_ms"));
            for id in &ids {
                strength = strength.min(Self::memory_strength(tx, id, now).await?.0);
            }
            if strength < 0.05 {
                continue;
            }
            items.push(json!({"memory_id": r.get::<String,_>("dream_id"), "title": "Remembered dream", "origin": "dream",
                "assessment": r.get::<String,_>("remembered"), "active_ms": r.get::<i64,_>("active_ms"), "evidence_ids": ids,
                "strength": strength, "stage": "short_term", "independent_evidence": false}));
        }
        Ok(items)
    }
}
