//! Outcome events for evidence-bound optional state changes.
use super::*;
use crate::inference::Decision;
use sqlx::Acquire;

impl Store {
    pub(super) async fn commit_appraisals(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        active_now: i64,
        decision: &Decision,
        allowed: bool,
        creator_chat: bool,
    ) -> Result<Option<Error>> {
        let reading = Self::reading_appraisal_input(tx, receipt).await?;
        let social = Self::relationship_opportunities(tx, receipt, active_now).await?;
        let mut effects = tx.begin().await?;
        let mood_rejection = match &decision.appraisal {
            Some(proposal) if allowed => {
                Self::apply_appraisal(&mut effects, receipt, proposal).await?
            }
            _ => None,
        };
        let social_rejection = match &decision.relationship {
            Some(proposal) if allowed => {
                Self::apply_relationship(&mut effects, receipt, proposal).await?
            }
            _ => None,
        };
        let rejection = mood_rejection.or(social_rejection);
        let abort = !creator_chat && rejection.is_some();
        if abort {
            effects.rollback().await?;
        } else {
            effects.commit().await?;
        }

        if let Some(reason) = mood_rejection {
            event(
                tx,
                "appraisal_rejected",
                "observer",
                receipt,
                json!({"reason":reason}),
            )
            .await?;
        } else if reading.is_some() || decision.appraisal.is_some() {
            let reason = match (reading.as_ref(), decision.appraisal.as_ref()) {
                _ if !allowed => Some("action_denied_by_policy"),
                _ if abort => Some("decision_rejected"),
                (Some((_, false)), None) => Some("reading_incomplete"),
                (Some((_, true)), None) => Some("provider_omitted_appraisal"),
                (Some((encounter, true)), Some(proposal))
                    if encounter != &proposal.encounter_id =>
                {
                    Some("provider_appraised_another_encounter")
                }
                _ => None,
            };
            if let Some(reason) = reason {
                event(
                    tx,
                    "appraisal_skipped",
                    "observer",
                    receipt,
                    json!({"reason":reason,"encounter_id":reading.as_ref().map(|(id, _)| id)}),
                )
                .await?;
            }
        }
        if let Some(reason) = social_rejection {
            event(
                tx,
                "relationship_appraisal_rejected",
                "observer",
                receipt,
                json!({"reason":reason}),
            )
            .await?;
        } else if decision.relationship.is_some()
            || decision.relationship_dropped.is_some()
            || social.as_array().is_some_and(|items| !items.is_empty())
        {
            let reason = if decision.relationship_dropped.is_some() {
                Some("invalid_appraisal_shape")
            } else if !allowed {
                Some("action_denied_by_policy")
            } else if abort {
                Some("decision_rejected")
            } else if decision.relationship.is_none() {
                Some("provider_omitted_appraisal")
            } else {
                None
            };
            if let Some(reason) = reason {
                event(
                    tx,
                    "relationship_appraisal_skipped",
                    "observer",
                    receipt,
                    json!({"reason":reason, "decode_reason":decision.relationship_dropped}),
                )
                .await?;
            }
        }
        Ok(match (abort, mood_rejection, social_rejection) {
            (false, _, _) => None,
            _ if rejection == Some("encounter_already_appraised") => Some(Error::Conflict),
            (_, Some(code), _) => Some(reject(code, "appraisal")),
            (_, None, Some(code)) => Some(reject(code, "relationship")),
            _ => Some(Error::Invalid),
        })
    }
}
