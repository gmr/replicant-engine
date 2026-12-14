//! Versioned current needs, separate from learned sensitivity and immutable seed.
use super::*;
use crate::inference::{Decision, GoalChange, TraitTarget};

const RULE: &str = "current-drives-v1";
const NEEDS: [(TraitTarget, f64); 4] = [
    (TraitTarget::Connection, 72.0),
    (TraitTarget::Mastery, 48.0),
    (TraitTarget::Expression, 48.0),
    (TraitTarget::Autonomy, 96.0),
];
impl Store {
    pub(super) async fn initialize_drives(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
        for (target, _) in NEEDS {
            sqlx::query("INSERT OR IGNORE INTO current_needs (target, unmet_need, updated_active_ms) SELECT ?, 0.5, active_ms FROM lifecycle")
                .bind(target.name()).execute(&mut **tx).await?;
        }
        Ok(())
    }
    pub(super) async fn drives_snapshot(
        tx: &mut Transaction<'_, Sqlite>,
        active_ms: i64,
    ) -> Result<Value> {
        let mut drives = serde_json::Map::new();
        for (target, full_hours) in NEEDS {
            let row = sqlx::query(
                "SELECT unmet_need, updated_active_ms FROM current_needs WHERE target = ?",
            )
            .bind(target.name())
            .fetch_one(&mut **tx)
            .await?;
            let updated: i64 = row.get("updated_active_ms");
            let need = (row.get::<f64, _>("unmet_need")
                + active_ms.saturating_sub(updated).max(0) as f64 / (full_hours * 3_600_000.0))
                .clamp(0.0, 1.0);
            let sensitivity = Self::trait_value(tx, target).await?;
            drives.insert(target.name().into(), json!({"sensitivity": sensitivity, "unmet_need": need, "pressure": sensitivity * need}));
        }
        drives.insert(
            "curiosity".into(),
            Self::affect_snapshot(tx, active_ms).await?["curiosity"].clone(),
        );
        let rest = Self::rest_snapshot(tx, active_ms).await?;
        let need = rest["pressure"].as_f64().ok_or(Error::Invalid)?;
        let sensitivity = Self::trait_value(tx, TraitTarget::Rest).await?;
        drives.insert(
            "rest".into(),
            json!({"sensitivity": sensitivity, "unmet_need": need, "pressure": sensitivity * need}),
        );
        Ok(json!({"rule_version": RULE, "projected_active_ms": active_ms, "needs": drives}))
    }
    pub(super) fn felt_drives(snapshot: &Value) -> Value {
        snapshot["needs"]
            .as_object()
            .expect("typed needs")
            .iter()
            .map(|(key, value)| {
                let pressure = value["pressure"].as_f64().expect("typed drive");
                (
                    key.clone(),
                    json!(if pressure < 0.25 {
                        "low"
                    } else if pressure > 0.5 {
                        "strong"
                    } else {
                        "present"
                    }),
                )
            })
            .collect::<serde_json::Map<String, Value>>()
            .into()
    }
    // Called only after an allowed action and its source/goal updates commit in
    // the same transaction. The receipt/attempt fences also protect these changes.
    pub(super) async fn apply_drive_outcome(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        decision: &Decision,
    ) -> Result<()> {
        let life = state(tx).await?;
        let mut deltas = BTreeMap::<&str, f64>::new();
        let mut rest_delta = 0.0;
        match &decision.action {
            Action::Create { .. } => {
                deltas.insert("expression", -0.20);
            }
            Action::Revise { .. } => {
                deltas.insert("expression", -0.10);
                deltas.insert("mastery", -0.10);
            }
            Action::Reflect { .. } => {
                deltas.insert("expression", -0.10);
            }
            Action::Send { recipient, .. } => {
                let exchange: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE receipt_id = ? AND sender_id = ? AND sender_id != ? AND body != '' AND EXISTS (SELECT 1 FROM events WHERE cause_id = inbox.receipt_id AND event_kind = 'message' AND json_extract(payload, '$.sender_id') = (SELECT life_id FROM identity))")
                    .bind(receipt).bind(recipient).bind(&life.id).fetch_one(&mut **tx).await?;
                if exchange == 1 {
                    deltas.insert("connection", -0.20);
                    rest_delta = 0.05;
                }
            }
            _ => {}
        }
        if matches!(decision.goal, Some(GoalChange::Complete { .. })) {
            *deltas.entry("mastery").or_default() -= 0.15;
        }
        if matches!(
            decision.action,
            Action::Read { .. }
                | Action::ReadPage { .. }
                | Action::Opinion { .. }
                | Action::AssessReading { .. }
                | Action::Reflect { .. }
                | Action::Create { .. }
                | Action::Revise { .. }
        ) {
            let self_directed: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM inbox WHERE receipt_id = ? AND sender_id = ? AND body = ''",
            )
            .bind(receipt)
            .bind(&life.id)
            .fetch_one(&mut **tx)
            .await?;
            if self_directed == 1 {
                deltas.insert("autonomy", -0.10);
            }
        }
        if deltas.is_empty() {
            return Ok(());
        }
        let now = life.active_ms;
        let before = Self::drives_snapshot(tx, now).await?;
        for (name, delta) in &deltas {
            let need = (before["needs"][name]["unmet_need"]
                .as_f64()
                .ok_or(Error::Invalid)?
                + delta)
                .clamp(0.0, 1.0);
            sqlx::query(
                "UPDATE current_needs SET unmet_need = ?, updated_active_ms = ? WHERE target = ?",
            )
            .bind(need)
            .bind(now)
            .bind(name)
            .execute(&mut **tx)
            .await?;
        }
        if rest_delta != 0.0 {
            let need = (before["needs"]["rest"]["unmet_need"]
                .as_f64()
                .ok_or(Error::Invalid)?
                + rest_delta)
                .clamp(0.0, 1.0);
            sqlx::query("UPDATE rest SET pressure = ?, updated_active_ms = ?")
                .bind(need)
                .bind(now)
                .execute(&mut **tx)
                .await?;
        }
        let after = Self::drives_snapshot(tx, now).await?;
        event(
            tx,
            "drives_updated",
            "observer",
            receipt,
            json!({"rule_version": RULE,
            "origin": "completed_activity", "deltas": deltas, "rest_delta": rest_delta,
            "before": before, "after": after, "sensitivities_changed": false}),
        )
        .await?;
        Ok(())
    }
}
