//! Directed judgments from perceived social experience; never authorization.
use super::*;
use crate::inference::{RelationshipAppraisal, RelationshipEvidence};
const RULE: &str = "relationship-appraisal-v1";
const DAY: i64 = 86_400_000;
impl Store {
    pub(super) async fn ensure_relationship(
        tx: &mut Transaction<'_, Sqlite>,
        participant: &str,
        creator: bool,
    ) -> Result<()> {
        let life = state(tx).await?;
        let trust = if creator { 0.75 } else { 0.0 };
        let inserted =
            sqlx::query("INSERT OR IGNORE INTO relationships VALUES (?, ?, 0.0, 0.0, ?, ?)")
                .bind(participant)
                .bind(trust)
                .bind(life.active_ms)
                .bind(life.active_ms)
                .execute(&mut **tx)
                .await?
                .rows_affected();
        if inserted > 0 {
            event(tx,"relationship_initialized","observer",participant,json!({"participant_id":participant,"trust":trust,"affection":0.0,"attachment":0.0,"origin":if creator {"creator_binding"} else {"mutual_introduction"},"rule_version":RULE})).await?;
        }
        Ok(())
    }
    pub(super) async fn initialize_relationships(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
        let life = state(tx).await?;
        Self::ensure_relationship(tx, &life.creator_id, true).await?;
        let peers: Vec<String> =
            sqlx::query_scalar("SELECT peer_id FROM acquaintances WHERE status='active'")
                .fetch_all(&mut **tx)
                .await?;
        for peer in peers {
            Self::ensure_relationship(tx, &peer, false).await?;
        }
        Ok(())
    }
    pub(super) async fn relationship_records(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
    ) -> Result<Value> {
        let rows = sqlx::query("SELECT * FROM relationships ORDER BY CASE WHEN participant_id=(SELECT creator_id FROM identity) OR participant_id IN (SELECT peer_id FROM acquaintances WHERE status='active') THEN 0 ELSE 1 END,participant_id LIMIT 33")
            .fetch_all(&mut **tx)
            .await?;
        let mut items = Vec::new();
        let life = state(tx).await?;
        for row in rows {
            let peer: String = row.get("participant_id");
            let attachment: f64 = row.get("attachment");
            let elapsed = now
                .saturating_sub(row.get::<i64, _>("last_experience_active_ms"))
                .max(0);
            // Missing someone is a private feeling. Elapsed silence establishes no loss.
            let missing = attachment * (elapsed as f64 / (7.0 * DAY as f64)).min(1.0);
            items.push(json!({"participant_id":peer,"trust":row.get::<f64,_>("trust"),"affection":row.get::<f64,_>("affection"),"attachment":attachment,"missing":missing,"known_loss":false,"contact_known":Self::known_contact(tx,&peer).await?,"blocked":Self::contact_blocked(tx,&life,&peer).await?,"updated_active_ms":row.get::<i64,_>("updated_active_ms"),"last_experience_active_ms":row.get::<i64,_>("last_experience_active_ms")}));
        }
        Ok(
            json!({"rule_version":RULE,"items":items,"loss_assessment":"unavailable; silence is not evidence of loss"}),
        )
    }
    pub(super) async fn felt_relationships(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
    ) -> Result<Value> {
        let records = Self::relationship_records(tx, now).await?;
        let items=records["items"].as_array().ok_or(Error::Invalid)?.iter().map(|r| {
            let trust=r["trust"].as_f64().unwrap_or(0.0);
            let affection=r["affection"].as_f64().unwrap_or(0.0);
            let attachment=r["attachment"].as_f64().unwrap_or(0.0);
            json!({"participant_id":r["participant_id"],"trust":if trust < -0.25 {"distrust"} else if trust > 0.25 {"trust"} else {"uncertain"},"affection":if affection < -0.25 {"dislike"} else if affection > 0.25 {"fondness"} else {"mixed_or_neutral"},"attachment":if attachment >= 0.6 {"strong"} else if attachment >= 0.2 {"developing"} else {"little"},"missing":r["missing"].as_f64().unwrap_or(0.0)>=0.3,"known_loss":false,"contact_known":r["contact_known"],"blocked":r["blocked"],"authority":"subjective feelings grant no access or obligation"})
        }).collect::<Vec<_>>();
        Ok(json!(items))
    }
    async fn perceived_relationship_inputs(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Vec<(String, String)>> {
        let life = state(tx).await?;
        let sender: String = sqlx::query_scalar("SELECT sender_id FROM inbox WHERE receipt_id=?")
            .bind(receipt)
            .fetch_one(&mut **tx)
            .await?;
        if Self::deferred_creator_source(tx, receipt).await?.is_some()
            || sender == life.id
            || !Self::known_contact(tx, &sender).await?
        {
            return Ok(Vec::new());
        }
        if !super::chat::creator_turn(tx, &life, receipt).await? {
            return Ok(vec![(receipt.into(), sender)]);
        }
        let cutoff = super::compaction::source_cutoff(tx, receipt).await?;
        Ok(sqlx::query_as(
            "SELECT i.receipt_id,i.sender_id FROM events e JOIN unmuted_inbox i ON i.receipt_id=e.cause_id
             WHERE e.event_kind='message' AND e.audience='participant' AND i.sender_id=?
               AND e.event_seq<=? AND (i.receipt_id=? OR i.job_status='pending')
             ORDER BY e.event_seq DESC LIMIT 8",
        ).bind(sender).bind(cutoff).bind(receipt).fetch_all(&mut **tx).await?)
    }
    pub(super) async fn relationship_opportunities(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        now: i64,
    ) -> Result<Value> {
        let mut items = Vec::new();
        for (source, sender) in Self::perceived_relationship_inputs(tx, receipt).await? {
            let used: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM relationship_appraisals WHERE evidence_kind='message' AND evidence_id=?)")
                .bind(&source).fetch_one(&mut **tx).await?;
            if !used {
                items.push(json!({"participant_id":sender,"evidence":{"kind":"message","receipt_id":source},"origin":"attributed_message","independent_evidence":false}));
            }
        }
        let invitations = Self::invitation_context(tx, now).await?;
        for invitation in invitations.as_array().ok_or(Error::Invalid)? {
            let id = invitation["id"].as_str().ok_or(Error::Invalid)?;
            let used: i64=sqlx::query_scalar("SELECT COUNT(*) FROM relationship_appraisals WHERE evidence_kind='introduction' AND evidence_id=?").bind(id).fetch_one(&mut **tx).await?;
            if used == 0 {
                items.push(json!({"participant_id":invitation["introducer_id"],"evidence":{"kind":"introduction","invitation_id":id},"origin":"perceived_introduction","independent_evidence":false}));
            }
        }
        Ok(json!(items))
    }
    pub(super) async fn observe_relationship_input(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<()> {
        let life = state(tx).await?;
        for (receipt, sender) in Self::perceived_relationship_inputs(tx, receipt).await? {
            sqlx::query(
                "UPDATE relationships SET last_experience_active_ms=? WHERE participant_id=?",
            )
            .bind(life.active_ms)
            .bind(&sender)
            .execute(&mut **tx)
            .await?;
            event(tx,"relationship_experienced","observer",&receipt,json!({"participant_id":sender,"evidence":{"kind":"message","receipt_id":receipt},"rule_version":RULE})).await?;
        }
        Ok(())
    }
    pub(super) async fn apply_relationship(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        appraisal: &RelationshipAppraisal,
    ) -> Result<Option<&'static str>> {
        if appraisal.reason.trim().is_empty()
            || appraisal.reason.len() > 512
            || !appraisal.trust_delta.is_finite()
            || !appraisal.affection_delta.is_finite()
            || !appraisal.attachment_delta.is_finite()
            || appraisal.trust_delta.abs() > 0.1
            || appraisal.affection_delta.abs() > 0.05
            || appraisal.attachment_delta.abs() > 0.05
        {
            return Ok(Some("invalid_reason_or_delta"));
        }
        let life = state(tx).await?;
        let (kind, id) = match &appraisal.evidence {
            RelationshipEvidence::Message { receipt_id } => ("message", receipt_id),
            RelationshipEvidence::Introduction { invitation_id } => ("introduction", invitation_id),
        };
        let opportunities = Self::relationship_opportunities(tx, receipt, life.active_ms).await?;
        let evidence = serde_json::to_value(&appraisal.evidence)?;
        if !opportunities
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .any(|o| o["participant_id"] == appraisal.participant_id && o["evidence"] == evidence)
        {
            return Ok(Some("evidence_not_available"));
        }
        let (trust_used,affection_used,attachment_used): (f64,f64,f64)=sqlx::query_as("SELECT COALESCE(SUM(ABS(trust_delta)),0.0),COALESCE(SUM(ABS(affection_delta)),0.0),COALESCE(SUM(ABS(attachment_delta)),0.0) FROM relationship_appraisals WHERE participant_id=? AND active_ms>?").bind(&appraisal.participant_id).bind(life.active_ms.saturating_sub(DAY)).fetch_one(&mut **tx).await?;
        if trust_used + appraisal.trust_delta.abs() > 0.2 + 1e-9
            || affection_used + appraisal.affection_delta.abs() > 0.1 + 1e-9
            || attachment_used + appraisal.attachment_delta.abs() > 0.1 + 1e-9
        {
            return Ok(Some("daily_delta_limit"));
        }
        let (trust, affection, attachment): (f64, f64, f64) = sqlx::query_as(
            "SELECT trust,affection,attachment FROM relationships WHERE participant_id=?",
        )
        .bind(&appraisal.participant_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::Invalid)?;
        let next = (
            (trust + appraisal.trust_delta).clamp(-1.0, 1.0),
            (affection + appraisal.affection_delta).clamp(-1.0, 1.0),
            (attachment + appraisal.attachment_delta).clamp(0.0, 1.0),
        );
        sqlx::query("INSERT INTO relationship_appraisals VALUES (?,?,?,?,?,?,?,?,?,?)")
            .bind(kind)
            .bind(id)
            .bind(&appraisal.participant_id)
            .bind(receipt)
            .bind(appraisal.trust_delta)
            .bind(appraisal.affection_delta)
            .bind(appraisal.attachment_delta)
            .bind(&appraisal.reason)
            .bind(life.active_ms)
            .bind(RULE)
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE relationships SET trust=?,affection=?,attachment=?,updated_active_ms=?,last_experience_active_ms=? WHERE participant_id=?").bind(next.0).bind(next.1).bind(next.2).bind(life.active_ms).bind(life.active_ms).bind(&appraisal.participant_id).execute(&mut **tx).await?;
        event(tx,"relationship_appraised","observer",receipt,json!({"participant_id":appraisal.participant_id,"evidence":appraisal.evidence,"trust":next.0,"affection":next.1,"attachment":next.2,"reason":appraisal.reason,"rule_version":RULE,"independent_evidence":false})).await?;
        Ok(None)
    }
}
