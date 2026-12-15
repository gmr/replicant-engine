//! Evidence-bound mood and curiosity updates. Observation only projects time.
use super::*;
use crate::inference::Appraisal;

const RULE: &str = "reading-affect-v1";

impl Store {
    pub(super) async fn initialize_affect(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO affect (life_id, valence, arousal, curiosity_need, updated_active_ms) SELECT life_id, json_extract(expanded_seed, '$.mood.baseline_valence'), json_extract(expanded_seed, '$.mood.baseline_arousal'), 0.5, active_ms FROM identity JOIN lifecycle USING (life_id)")
            .execute(&mut **tx).await?;
        Ok(())
    }

    pub(super) async fn affect_snapshot(
        tx: &mut Transaction<'_, Sqlite>,
        active_ms: i64,
    ) -> Result<Value> {
        let row = sqlx::query("SELECT a.valence, a.arousal, a.curiosity_need, a.updated_active_ms, i.expanded_seed FROM affect AS a JOIN identity AS i USING (life_id)")
            .fetch_one(&mut **tx).await?;
        let seed: Value = serde_json::from_str(row.get("expanded_seed"))?;
        let mood: crate::seed::Mood = serde_json::from_value(seed["mood"].clone())?;
        let sensitivity = Self::trait_value(tx, crate::inference::TraitTarget::Curiosity).await?;
        let updated: i64 = row.get("updated_active_ms");
        let elapsed = active_ms.saturating_sub(updated).max(0) as f64;
        let decay = 2.0_f64.powf(-elapsed / (mood.recovery_half_life_minutes * 60_000.0));
        let valence =
            mood.baseline_valence + (row.get::<f64, _>("valence") - mood.baseline_valence) * decay;
        let arousal =
            mood.baseline_arousal + (row.get::<f64, _>("arousal") - mood.baseline_arousal) * decay;
        let need: f64 = row.get("curiosity_need");
        Ok(
            json!({"rule_version": RULE, "mood": {"valence": valence, "arousal": arousal},
            "curiosity": {"sensitivity": sensitivity, "unmet_need": need, "pressure": sensitivity * need},
            "updated_active_ms": updated, "projected_active_ms": active_ms}),
        )
    }

    pub(super) fn felt_state(snapshot: &Value) -> Value {
        let valence = snapshot["mood"]["valence"].as_f64().expect("typed mood");
        let arousal = snapshot["mood"]["arousal"].as_f64().expect("typed mood");
        let curiosity = snapshot["curiosity"]["pressure"]
            .as_f64()
            .expect("typed drive");
        json!({"valence": if valence < -0.1 {"unpleasant"} else if valence > 0.1 {"pleasant"} else {"neutral"},
            "arousal": if arousal < 0.33 {"settled"} else if arousal > 0.66 {"activated"} else {"moderate"},
            "curiosity": if curiosity < 0.25 {"low"} else if curiosity > 0.5 {"strong"} else {"present"}})
    }

    pub(super) async fn reading_appraisal_input(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Option<(String, bool)>> {
        Ok(sqlx::query_as(
            "SELECT e.encounter_id, COALESCE(p.page = p.page_count, 1)
             FROM wake_inputs i JOIN encounters e ON e.encounter_id=i.cause_id
             LEFT JOIN encounter_pages p USING (encounter_id) WHERE i.receipt_id=?",
        )
        .bind(receipt)
        .fetch_optional(&mut **tx)
        .await?)
    }

    pub(super) async fn apply_appraisal(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        appraisal: &Appraisal,
    ) -> Result<Option<&'static str>> {
        if [
            &appraisal.valence_impulse,
            &appraisal.arousal_impulse,
            &appraisal.curiosity_delta,
        ]
        .iter()
        .any(|v| !v.is_finite() || !(-0.25..=0.25).contains(*v))
        {
            return Ok(Some("impulse_out_of_bounds"));
        }
        let source: Option<(String, String, bool)> =
            sqlx::query_as("SELECT e.work_id, e.revision, COALESCE(p.page = p.page_count, 1)
                FROM encounters e LEFT JOIN encounter_pages p USING (encounter_id) WHERE e.encounter_id = ?")
                .bind(&appraisal.encounter_id)
                .fetch_optional(&mut **tx)
                .await?;
        let Some((work_id, revision, complete)) = source else {
            return Ok(Some("unknown_encounter"));
        };
        if !complete {
            return Ok(Some("reading_incomplete"));
        }
        // Reuse the exact grant, provenance and expiry gate for subjective opinions.
        if Self::reading_evidence(
            tx,
            &Action::Opinion {
                work_id,
                revision,
                encounter_id: appraisal.encounter_id.clone(),
                assessment: "appraisal".into(),
            },
        )
        .await?
        .is_none()
        {
            return Ok(Some("source_revoked_or_expired"));
        }
        let used: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM appraisals WHERE encounter_id = ?")
                .bind(&appraisal.encounter_id)
                .fetch_one(&mut **tx)
                .await?;
        if used != 0 {
            return Ok(Some("encounter_already_appraised"));
        }
        let now = state(tx).await?.active_ms;
        let before = Self::affect_snapshot(tx, now).await?;
        let seed: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
            .fetch_one(&mut **tx)
            .await?;
        let reactivity = serde_json::from_str::<Value>(&seed)?["mood"]["reactivity"]
            .as_f64()
            .ok_or(Error::Invalid)?;
        let valence = (before["mood"]["valence"].as_f64().ok_or(Error::Invalid)?
            + appraisal.valence_impulse * reactivity)
            .clamp(-1.0, 1.0);
        let arousal = (before["mood"]["arousal"].as_f64().ok_or(Error::Invalid)?
            + appraisal.arousal_impulse * reactivity)
            .clamp(0.0, 1.0);
        let need = (before["curiosity"]["unmet_need"]
            .as_f64()
            .ok_or(Error::Invalid)?
            + appraisal.curiosity_delta)
            .clamp(0.0, 1.0);
        sqlx::query(
            "UPDATE affect SET valence = ?, arousal = ?, curiosity_need = ?, updated_active_ms = ?",
        )
        .bind(valence)
        .bind(arousal)
        .bind(need)
        .bind(now)
        .execute(&mut **tx)
        .await?;
        sqlx::query("INSERT INTO appraisals (encounter_id, decision_id, active_ms, appraisal, rule_version) VALUES (?, ?, ?, ?, ?)")
            .bind(&appraisal.encounter_id).bind(receipt).bind(now).bind(serde_json::to_string(appraisal)?).bind(RULE).execute(&mut **tx).await?;
        let after = Self::affect_snapshot(tx, now).await?;
        event(tx, "appraisal_applied", "observer", receipt,
            json!({"encounter_id": appraisal.encounter_id, "appraisal": appraisal, "before": before, "after": after,
                "origin": "provider_appraisal", "stable_traits_changed": false})).await?;
        Ok(None)
    }
}
