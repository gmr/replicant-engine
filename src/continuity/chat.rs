//! Direct creator chat sees only the two-party conversation.
use super::*;

pub(super) async fn creator_turn(
    tx: &mut Transaction<'_, Sqlite>,
    life: &Life,
    receipt: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM unmuted_inbox
         WHERE receipt_id = ? AND sender_id = ? AND body <> ''
         AND EXISTS (SELECT 1 FROM events WHERE cause_id = unmuted_inbox.receipt_id
                     AND event_kind = 'message' AND audience = 'participant'
                     AND json_extract(payload, '$.sender_id') = unmuted_inbox.sender_id))",
    )
    .bind(receipt)
    .bind(&life.creator_id)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn transcript(
    tx: &mut Transaction<'_, Sqlite>,
    life: &Life,
    receipt: &str,
) -> Result<Vec<Value>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT json_extract(payload, '$.sender_id'), json_extract(payload, '$.body')
         FROM events WHERE event_kind = 'message' AND audience = 'participant'
         AND json_extract(payload, '$.sender_id') IN (?, ?)
         AND event_seq < (SELECT event_seq FROM events WHERE event_kind = 'message'
                          AND audience = 'participant' AND cause_id = ? LIMIT 1)
         ORDER BY event_seq DESC LIMIT 12",
    )
    .bind(&life.creator_id)
    .bind(&life.id)
    .bind(receipt)
    .fetch_all(&mut **tx)
    .await?;
    let mut used = 0;
    let mut messages = Vec::new();
    for (sender, body) in rows {
        used += body.len();
        if used > 8192 {
            break;
        }
        let role = if sender == life.id {
            "replicant"
        } else {
            "creator"
        };
        messages.push(json!({"role": role, "text": body}));
    }
    messages.reverse();
    Ok(messages)
}
