use serde_json::Value;

pub(crate) struct CreatorMessage<'a> {
    pub sequence: i64,
    pub observed_at: &'a str,
    pub from_creator: bool,
    pub body: &'a str,
}

/// Operational credentials can see a wider journal. A conversation consists
/// only of participant-visible messages between this life and its creator.
pub(crate) fn creator_message<'a>(
    event: &'a Value,
    life: &str,
    creator: &str,
) -> Option<CreatorMessage<'a>> {
    if event["life_id"] != life || event["kind"] != "message" || event["audience"] != "participant"
    {
        return None;
    }
    let payload = &event["payload"];
    let sender = payload["sender_id"].as_str()?;
    if sender != creator && sender != life {
        return None;
    }
    if payload["recipient_id"]
        .as_str()
        .is_some_and(|recipient| recipient != creator && recipient != life)
    {
        return None;
    }
    Some(CreatorMessage {
        sequence: event["sequence"].as_i64()?,
        observed_at: event["observed_at"].as_str().unwrap_or(""),
        from_creator: sender == creator,
        body: payload["body"].as_str()?,
    })
}
