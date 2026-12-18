//! Safe feedback for failed decisions in the same private life.
use super::*;

/// Ask for the same decision again. The models run at temperature zero, so an
/// unchanged prompt would give the same malformed answer.
pub(crate) fn ask_again(
    request: &mut crate::inference::Request,
    error: &crate::inference::InferenceError,
) {
    if let Ok(mut prompt) = serde_json::from_str::<Value>(&request.prompt) {
        prompt["retry_instructions"] = json!(format!(
            "Your last answer for this turn was not accepted and had no effect: {error}. Answer this turn again with one complete JSON object. The fields note and next_wake_seconds go beside action, not inside it. When the error says expected, use only those names there."
        ));
        request.prompt = prompt.to_string();
    }
}

pub(crate) fn prompt_shape(request: &crate::inference::Request) -> Value {
    let Ok(Value::Object(prompt)) = serde_json::from_str(&request.prompt) else {
        return Value::Null;
    };
    let instructions: BTreeMap<_, _> = ["creator_chat", "conversation_memory_review"]
        .into_iter()
        .filter_map(|key| {
            prompt
                .get(key)
                .and_then(Value::as_str)
                .map(|value| (key, value))
        })
        .collect();
    json!({"sections": prompt.keys().collect::<Vec<_>>(), "task_instructions": instructions})
}

pub(crate) fn decision_shape(decision: &crate::inference::Decision) -> Value {
    json!({
        "action": serde_json::to_value(&decision.action).ok().and_then(|value| value.get("kind").cloned()),
        "has_relationship": decision.relationship.is_some(),
        "has_appraisal": decision.appraisal.is_some(),
        "has_goal": decision.goal.is_some(),
        "has_followup": decision.next_wake_seconds.is_some(),
        "has_review": decision.review.is_some(),
        "has_dream": decision.dream.is_some(),
        "has_development": decision.review.as_ref().is_some_and(|r| r.development.is_some()),
        "has_interruption": decision.interruption.is_some(),
        "request_dream": decision.request_dream,
        "has_note": !decision.note.is_empty(),
        "rating_count": decision.review.as_ref().map(|r| r.ratings.len()),
        "candidate_count": match &decision.action {
            Action::RememberConversation { memories } => Some(memories.len()),
            _ => None,
        },
    })
}

impl Store {
    pub(super) async fn recent_inference_errors(
        tx: &mut Transaction<'_, Sqlite>,
        review: bool,
    ) -> Result<Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM events WHERE (
                event_kind='inference_failed'
                OR event_kind IN ('appraisal_rejected','relationship_appraisal_rejected','conversation_memory_candidate_rejected')
             ) AND (?=0 OR event_kind='conversation_memory_candidate_rejected'
                 OR json_extract(payload,'$.task')='conversation_memory_review')
             ORDER BY event_seq DESC LIMIT 3",
        ).bind(review).fetch_all(&mut **tx).await?;
        Ok(json!(
            rows.iter()
                .map(|row| serde_json::from_str::<Value>(row))
                .collect::<std::result::Result<Vec<_>, _>>()?
        ))
    }
}
