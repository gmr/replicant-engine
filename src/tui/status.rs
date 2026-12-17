//! Compact summaries of the operational state available to the operator.
use super::{sanitize, timeline};
use serde_json::Value;

fn duration(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => "less than a second".into(),
        1..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m {}s", seconds / 60, seconds % 60),
        3600..=86399 => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
        _ => format!("{}d {}h", seconds / 86400, seconds / 3600 % 24),
    }
}

fn deadline(target: &Value, now: u64, paused: bool) -> Option<String> {
    let target = target.as_u64()?;
    Some(if target <= now {
        if paused {
            "due on resume".into()
        } else {
            "due now".into()
        }
    } else {
        let wait = duration(target - now);
        if paused {
            format!("{wait} of active time after resume")
        } else {
            format!("in {wait}")
        }
    })
}

pub fn summarize(status: &Value) -> String {
    let name = sanitize(status["name"].as_str().unwrap_or("Replicant"));
    let state = status["work_state"].as_str().unwrap_or("");
    let now = status["active_ms"].as_u64().unwrap_or(0);
    let paused = status["lifecycle_status"] == "paused";
    let activity = match state {
        "paused" => "Paused. Work and active time are on hold.",
        "asleep" => "Asleep.",
        "processing" => "Processing a message or a scheduled activity.",
        "queued" => "Work is queued and waiting for the worker.",
        "awaiting_followup" => "Waiting for a planned creator follow-up.",
        "retry_backoff" => "Waiting to retry after an inference failure.",
        "budget_exhausted" => "Waiting for this replicant’s inference budget to renew.",
        "host_budget_exhausted" => "Waiting for the shared inference budget to renew.",
        "idle" => "Idle. No work is ready to run.",
        _ => "Current activity is unavailable.",
    };

    let q = &status["queue"];
    let pending = q["pending"].as_u64().unwrap_or(0);
    let processing = q["processing"].as_u64().unwrap_or(0);
    let delayed = q["delayed"].as_u64().unwrap_or(0);
    let contact = &status["contact_waiting"];
    let muted = contact["muted_inputs"].as_u64().unwrap_or(0);
    let outgoing = contact["outgoing_pending"].as_u64().unwrap_or(0);
    let mut lines = vec![format!("{name} · {activity}"), String::new()];
    if let Some(job) = status["last_creator_turn"]["job_status"].as_str() {
        let turn = &status["last_creator_turn"];
        let at = timeline::time(
            turn["observed_at"].as_str().unwrap_or(""),
            "%m-%d %H:%M:%S %Z",
        );
        let action = turn["action_kind"].as_str();
        let outcome = match (
            job,
            action,
            turn["verdict"].as_str(),
            turn["error"].as_str(),
        ) {
            _ if turn["replied"] == true => "Reply delivered.".into(),
            ("pending", _, _, Some(error)) => format!("Waiting to retry · {error}"),
            ("pending", _, _, _) => "Waiting in the inbox.".into(),
            ("processing", _, _, _) => "Processing this message.".into(),
            ("cancelled", _, _, _) => "Processing was cancelled.".into(),
            ("done", None, _, Some(error)) => format!("Inference failed · {error}"),
            ("done", Some(_), Some("deny" | "hold_for_review"), _) => {
                "The proposed action was withheld by policy.".into()
            }
            _ if turn["creator_response"] == "deferred" => {
                "Deferred the reply for reconsideration.".into()
            }
            _ if turn["creator_response"] == "declined" => "Chose not to reply.".into(),
            ("done", Some("wait"), _, _) => "Chose to wait.".into(),
            ("done", Some("read" | "read_page"), _, _) => {
                "Read from the library without sending a reply.".into()
            }
            ("done", Some("reflect"), _, _) => "Saved a reflection without sending a reply.".into(),
            ("done", Some(action), _, _) => format!(
                "Completed a “{}” action without sending a reply.",
                timeline::label(action)
            ),
            _ => "No reply recorded.".into(),
        };
        lines.push(format!("Creator message  {at} · {outcome}"));
    } else if status.get("last_creator_turn").is_some() {
        lines.push("Creator message  None received.".into());
    }
    lines.push(format!(
        "Work queue    {pending} pending · {processing} in progress · {delayed} waiting to retry"
    ));
    lines.push(format!(
        "Contact       {muted} held by mute · {outgoing} outgoing pending"
    ));
    let requests = status["tool_requests_waiting"].as_u64().unwrap_or(0);
    if requests > 0 {
        lines.push(format!("Tool requests {requests} waiting · type requests"));
    }
    if let Some(retry) = deadline(&q["next_retry_active_ms"], now, paused) {
        lines.push(format!("Next retry    {retry}"));
    }
    if status["sleep"]["state"] == "asleep"
        && let Some(wake) = deadline(&status["sleep"]["due_active_ms"], now, paused)
    {
        lines.push(format!("Sleep ends    {wake}"));
    }
    if let Some(followup) = deadline(&status["next_creator_followup_active_ms"], now, paused) {
        lines.push(format!("Creator follow-up  {followup}"));
    }
    let wake = deadline(&status["next_wake_active_ms"], now, paused);
    lines.push(format!(
        "Next wake     {}",
        wake.as_deref().unwrap_or("None scheduled")
    ));
    if let Some(felt) = status["rest"]["felt"].as_str() {
        lines.push(format!("Rest          {}", timeline::label(felt)));
    }
    if now > 0 {
        lines.push(format!("Active time   {}", duration(now)));
    }
    let budget = &status["budget"];
    if let (Some(remaining), Some(limit)) = (budget["remaining"].as_u64(), budget["limit"].as_u64())
    {
        let unit = timeline::label(budget["unit"].as_str().unwrap_or("tokens"));
        lines.push(format!(
            "Inference     {remaining} of {limit} {unit} available this active hour"
        ));
    }
    if let Some(kind) = status["latest_outcome"]["kind"].as_str() {
        let latest = &status["latest_outcome"];
        let result = &latest["result"];
        let summary = match kind {
            "policy_audit" => format!(
                "Decision {} · {}",
                timeline::label(result["verdict"].as_str().unwrap_or("recorded")),
                result["reason"].as_str().unwrap_or("No reason recorded"),
            ),
            "inference_failed" => format!(
                "Inference failed · {}{}",
                result["error"].as_str().unwrap_or("Unknown error"),
                if result["retry_scheduled"] == true {
                    " · Retry scheduled"
                } else {
                    ""
                },
            ),
            _ => timeline::label(kind),
        };
        let at = timeline::time(
            latest["observed_at"].as_str().unwrap_or(""),
            "%m-%d %H:%M:%S %Z",
        );
        lines.extend([String::new(), format!("Last outcome  {at} · {summary}")]);
    }
    sanitize(&lines.join("\n"))
}

/// Tool requests as text, with the command that answers each waiting one.
pub fn tool_requests(list: &Value) -> String {
    let mut text = String::new();
    for request in list.as_array().into_iter().flatten() {
        let field = |name: &str| request[name].as_str().unwrap_or("");
        let id = field("request_id").get(..8).unwrap_or("");
        text.push_str(&format!(
            "{} · {}\nWhy      {}\nExample  {}\n",
            timeline::label(field("status")),
            field("capability"),
            field("reason"),
            field("example")
        ));
        if field("status") == "waiting" {
            text.push_str(&format!(
                "Answer   approve {id} <note>  or  decline {id} <note>\n"
            ));
        } else if !field("answer").is_empty() {
            text.push_str(&format!("Answer   {}\n", field("answer")));
        }
        text.push('\n');
    }
    if text.is_empty() {
        text.push_str("No tool requests yet.");
    }
    sanitize(&text)
}

/// The optional hours of the sleep command, in seconds.
pub fn sleep_seconds(hours: &str) -> Result<Option<u64>, String> {
    if hours.is_empty() {
        return Ok(None);
    }
    hours
        .parse::<f64>()
        .ok()
        .map(|hours| (hours * 3600.0).round())
        .filter(|seconds| (1.0..86400.0).contains(seconds))
        .map(|seconds| Some(seconds as u64))
        .ok_or_else(|| "Use sleep, or sleep <hours> with less than 24 hours.".into())
}

/// How a life describes itself, newest first.
pub fn self_image(list: &Value) -> String {
    let mut text = String::new();
    for (position, image) in list["items"].as_array().into_iter().flatten().enumerate() {
        text.push_str(&format!(
            "{} · {} · {:.0}% sure · from {} readings\n{}\n\n",
            if position == 0 { "Newest" } else { "Earlier" },
            timeline::time(
                image["observed_at"].as_str().unwrap_or(""),
                "%Y-%m-%d %H:%M %Z"
            ),
            image["confidence"].as_f64().unwrap_or(0.0) * 100.0,
            image["supporting"].as_array().map_or(0, Vec::len),
            image["body"].as_str().unwrap_or("")
        ));
    }
    if text.is_empty() {
        text.push_str("No self-image yet. One can come from a sleep review.");
    }
    sanitize(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_takes_optional_hours() {
        assert_eq!(sleep_seconds(""), Ok(None));
        assert_eq!(sleep_seconds("0.5"), Ok(Some(1800)));
        for bad in ["0", "24", "-1", "NaN", "long"] {
            assert!(sleep_seconds(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_self_image_is_readable_text() {
        let none = self_image(&serde_json::json!({"items": []}));
        assert!(none.starts_with("No self-image yet."));
        let text = self_image(&serde_json::json!({"items": [{
            "body": "I keep returning to windows.", "confidence": 0.7,
            "supporting": ["a", "b"], "observed_at": "2026-12-17T12:00:00.000Z"
        }]}));
        assert!(text.contains("2026-12-17"));
        assert!(text.contains("70% sure · from 2 readings\nI keep returning to windows."));
    }
}
