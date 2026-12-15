//! Opt-in progress lines on stdout (`serve --verbose`): each step with its
//! codes, IDs, counts and timings, plus the incoming message, the committed
//! decision and the raw output of a rejected or undecodable answer.
use crate::inference::{Decision, InferenceError};
use std::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

pub fn enable() {
    ON.store(true, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Print one line when verbose mode is on.
pub(crate) fn line(life: &str, step: &str, detail: &str) {
    if on() {
        let now = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
        println!("{} {life:<12} {step:<9} {detail}", now.format("%H:%M:%SZ"));
    }
}

/// Print text under the previous line, indented, when verbose mode is on.
pub(crate) fn text(label: &str, body: &str) {
    if on() {
        println!(
            "           {label}: {}",
            body.replace('\n', "\n             ")
        );
    }
}

/// The first 8 characters of an engine ID.
pub(crate) fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// The engine's action tag, for example `send_reply`. Never field values.
pub(crate) fn action_kind(decision: &Decision) -> String {
    serde_json::to_value(&decision.action)
        .ok()
        .and_then(|value| value["kind"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

/// An error's safe display text with its reason code, if any. Error text
/// holds only engine strings and codes.
pub(crate) fn describe(error: &InferenceError) -> String {
    match error {
        InferenceError::RejectedDecision {
            rejection: Some(r), ..
        } => format!("rejected {} at {}", r.code, r.field),
        error => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_codes_and_kinds_never_model_text() {
        let mut decision = crate::inference::fixture_decision("creator");
        decision.action = crate::policy::Action::Send {
            recipient: "creator".into(),
            body: "PRIVATE_REPLY_CANARY".into(),
        };
        let kind = action_kind(&decision);
        assert!(!kind.contains("CANARY"));
        assert!(!kind.is_empty() && kind != "unknown");
        let error = InferenceError::DecodeFailed("trailing_text".into());
        assert!(describe(&error).contains("trailing_text"));
        let rejected = InferenceError::RejectedDecision {
            reason: "action failed validation",
            rejection: Some(crate::inference::Rejection {
                code: "review.cycle_mismatch",
                field: "review.cycle_id",
            }),
        };
        assert_eq!(
            describe(&rejected),
            "rejected review.cycle_mismatch at review.cycle_id"
        );
        assert_eq!(short("48d30683-aaaa"), "48d30683");
    }
}
