//! Bounded inference contract and deterministic provider. No effect execution.

use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::policy::Action;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub model: String,
    pub revision: String,
    pub template_version: String,
    pub temperature: f64,
    pub seed: u64,
    pub context_tokens: usize,
    pub max_output_tokens: usize,
    pub timeout_ms: u64,
}

impl Profile {
    pub fn validate(&self) -> Result<(), InferenceError> {
        if self.model.trim().is_empty()
            || self.revision.trim().is_empty()
            || self.template_version.trim().is_empty()
            || !self.temperature.is_finite()
            || self.temperature < 0.0
            || self.context_tokens == 0
            || self.max_output_tokens == 0
            || self.max_output_tokens >= self.context_tokens
            || self.timeout_ms == 0
        {
            return Err(InferenceError::InvalidRequest);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    pub text: bool,
    pub images: bool,
    pub structured_decisions: bool,
    pub separate_reasoning: bool,
    pub cancellation: bool,
    /// The provider can answer the engine's recall planning task.
    pub recall_planning: bool,
}

#[derive(Clone)]
pub struct Request {
    pub life_id: String,
    pub epoch: u64,
    pub prompt: String,
    pub profile: Profile,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Appraisal {
    pub encounter_id: String,
    pub valence_impulse: f64,
    pub arousal_impulse: f64,
    pub curiosity_delta: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoalChange {
    SetReading {
        encounter_id: String,
        intention: String,
        expires_after_seconds: u64,
    },
    Complete {
        goal_id: String,
        encounter_id: String,
    },
    Abandon {
        goal_id: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dream {
    pub cycle_id: String,
    pub evidence_ids: Vec<String>,
    pub scene: String,
    pub remembered: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SleepReview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Development>,
    pub cycle_id: String,
    pub ratings: Vec<MemoryRating>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraitTarget {
    Extraversion,
    Intuition,
    Thinking,
    Judging,
    Curiosity,
    Connection,
    Mastery,
    Expression,
    Autonomy,
    Rest,
}
impl TraitTarget {
    pub fn name(self) -> &'static str {
        match self {
            Self::Extraversion => "extraversion",
            Self::Intuition => "intuition",
            Self::Thinking => "thinking",
            Self::Judging => "judging",
            Self::Curiosity => "curiosity",
            Self::Connection => "connection",
            Self::Mastery => "mastery",
            Self::Expression => "expression",
            Self::Autonomy => "autonomy",
            Self::Rest => "rest",
        }
    }
    pub fn is_personality(self) -> bool {
        matches!(
            self,
            Self::Extraversion | Self::Intuition | Self::Thinking | Self::Judging
        )
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TraitChange {
    pub target: TraitTarget,
    pub delta: f64,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SelfImage {
    pub body: String,
    pub confidence: f64,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Development {
    pub supporting: Vec<String>,
    pub conflicting: Vec<String>,
    pub changes: Vec<TraitChange>,
    pub self_image: Option<SelfImage>,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRating {
    pub encounter_id: String,
    pub importance: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptionAppraisal {
    pub cycle_id: String,
    pub welcome: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelationshipEvidence {
    Message { receipt_id: String },
    Introduction { invitation_id: String },
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipAppraisal {
    pub participant_id: String,
    pub evidence: RelationshipEvidence,
    pub trust_delta: f64,
    pub affection_delta: f64,
    pub attachment_delta: f64,
    pub reason: String,
}

/// Search intent from the recall planning task. The engine validates it and
/// runs every search itself; the planner never sees memory content.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecallPlan {
    pub needed: bool,
    pub queries: Vec<RecallQuery>,
    pub entities: Vec<String>,
    pub time_scope: TimeScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecallQuery {
    pub text: String,
    pub sources: Vec<RecallSource>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "known_kinds"
    )]
    pub kinds: Vec<crate::continuity::RecallKind>,
}

/// Kinds only narrow a reading search. An unknown kind, such as a source name
/// put in the wrong list, is skipped, so the rest of the plan is kept.
fn known_kinds<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<crate::continuity::RecallKind>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?
        .into_iter()
        .filter_map(|k| serde_json::from_value(serde_json::Value::String(k)).ok())
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallSource {
    Reading,
    ConversationMemory,
    EarlierChat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeScope {
    Any,
    Recent,
    Older,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recall_plan: Option<RecallPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<RelationshipAppraisal>,
    #[serde(default)]
    pub request_dream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dream: Option<Dream>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<SleepReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interruption: Option<InterruptionAppraisal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appraisal: Option<Appraisal>,
    pub action: Action,
    #[serde(default)]
    pub note: String,
    pub next_wake_seconds: Option<u64>,
    /// The safe decode code of an optional relationship appraisal that was
    /// dropped because its shape was invalid. Never serialized.
    #[serde(skip)]
    pub relationship_dropped: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub input_tokens: usize,
    pub output_tokens: usize,
}

pub struct Response {
    pub life_id: String,
    pub epoch: u64,
    pub decision: Decision,
    pub usage: Usage,
}

/// A separately labelled private segment from a trusted provider transport.
/// Keep this out of decision serialization and ordinary diagnostics.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningSegment {
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

/// The longest kept model answer, the worker's existing output limit.
pub const MAX_REJECTED_OUTPUT_BYTES: usize = 48_000;

/// Model output from an attempt that failed to decode. A provider returns it
/// only when the engine asked for it. Never format, log or prompt with it.
#[derive(Clone)]
pub struct RejectedOutput {
    pub answer: ReasoningSegment,
    pub reasoning: Option<ReasoningSegment>,
}

impl ReasoningSegment {
    pub(crate) fn new(text: &str, truncated: bool) -> Self {
        Self {
            text: text.to_owned(),
            truncated,
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

/// Cap text at `MAX_REJECTED_OUTPUT_BYTES` on a character boundary.
pub(crate) fn capped_output(text: &str, truncated: bool) -> ReasoningSegment {
    let end = text.floor_char_boundary(MAX_REJECTED_OUTPUT_BYTES);
    ReasoningSegment {
        text: text[..end].to_owned(),
        truncated: truncated || end < text.len(),
    }
}

/// A recorded generation plus, when requested, the output of a failed decode.
pub type Attempt = (
    Result<(Response, Option<ReasoningSegment>), InferenceError>,
    Option<RejectedOutput>,
);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum InferenceError {
    #[error("invalid inference profile or request")]
    InvalidRequest,
    #[error("token budget exceeded")]
    Budget,
    #[error("inference cancelled")]
    Cancelled,
    #[error("inference deadline exceeded")]
    Timeout,
    #[error("inference provider temporarily unavailable")]
    Unavailable,
    #[error("no scripted response for this request")]
    ScriptMismatch,
    #[error("invalid structured decision; output withheld")]
    InvalidDecision,
    /// A decode failure with a safe reason code. The code names fields only; it
    /// never holds model values or text. An unknown key must look like a field.
    #[error("invalid structured decision ({0}); output withheld")]
    DecodeFailed(String),
    #[error("the engine rejected the proposed decision: {reason}")]
    RejectedDecision {
        reason: &'static str,
        rejection: Option<Rejection>,
    },
}

impl InferenceError {
    /// True for any output that could not become a decision.
    pub fn is_invalid_decision(&self) -> bool {
        matches!(self, Self::InvalidDecision | Self::DecodeFailed(_))
    }
}

/// A stable engine validation code and the engine field path it concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Rejection {
    pub code: &'static str,
    pub field: &'static str,
}

/// Reasons a worker can give for text that is not a decision object.
pub const DECODE_REASONS: &[&str] = &[
    "not_json",
    "code_fence",
    "trailing_text",
    "reasoning_after_answer",
    "output_limit",
    "think_tag",
    "empty",
];

/// Remove surrounding whitespace and one code fence that wraps the whole text.
pub fn strip_code_fence(text: &str) -> &str {
    let text = text.trim();
    let Some(inner) = text.strip_prefix("```").and_then(|t| t.strip_suffix("```")) else {
        return text;
    };
    let inner = inner.strip_prefix("json").unwrap_or(inner);
    if inner.contains("```") || !inner.starts_with(['\n', '\r', ' ', '{']) {
        return text;
    }
    inner.trim()
}

/// Decode an HTTP provider's answer. On failure, fill `rejected` (present
/// only when the engine asked for capture) with the raw answer and reasoning.
pub(crate) fn decode_answer(
    content: &str,
    reasoning: Option<&ReasoningSegment>,
    rejected: Option<&mut Option<RejectedOutput>>,
) -> Result<Decision, InferenceError> {
    decode_decision(content)
        .and_then(|decision| {
            let text =
                serde_json::to_string(&decision).map_err(|_| InferenceError::InvalidDecision)?;
            if text.contains("<think>") || text.contains("</think>") {
                return Err(InferenceError::DecodeFailed("think_tag".into()));
            }
            Ok(decision)
        })
        .inspect_err(|_| {
            if let Some(slot) = rejected {
                *slot = Some(RejectedOutput {
                    answer: capped_output(content, false),
                    reasoning: reasoning.cloned(),
                });
            }
        })
}

/// Decode model text into a decision, with a safe reason on failure.
pub fn decode_decision(text: &str) -> Result<Decision, InferenceError> {
    let text = strip_code_fence(text);
    let fail = |code: &str| Err(InferenceError::DecodeFailed(code.into()));
    if text.is_empty() {
        return fail("empty");
    }
    if text.contains("<think>") || text.contains("</think>") {
        return fail("think_tag");
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(value) => decision_from_value(value),
        Err(error) if error.to_string().starts_with("trailing characters") => {
            match without_extra_braces(text) {
                Some(value) => decision_from_value(value),
                None => fail("trailing_text"),
            }
        }
        Err(_) if text.contains("```") => fail("code_fence"),
        Err(_) => match close_object(text) {
            Some(value) => decision_from_value(value),
            None => fail("not_json"),
        },
    }
}

/// Parse an object that has one or more closing braces too many at its end.
/// Other text after the object is still an error.
fn without_extra_braces(text: &str) -> Option<serde_json::Value> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>();
    let value = values.next()?.ok()?;
    text[values.byte_offset()..]
        .chars()
        .all(|c| c == '}' || c.is_whitespace())
        .then_some(value)
}

/// Parse an object that is complete except for its last closing brace.
pub(crate) fn close_object(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str(&format!("{}}}", strip_code_fence(text))).ok()
}

/// Models sometimes close a nested object one brace too late or too early,
/// which puts a field one level away from its place. The moved names exist in
/// one place only, so the place is certain. A field already there wins.
fn lift_top_level_fields(value: &mut serde_json::Value) {
    for key in [
        "note",
        "next_wake_seconds",
        "relationship",
        "request_dream",
        "dream",
        "review",
        "goal",
        "interruption",
        "appraisal",
    ] {
        for parent in ["/action/operation", "/action", "/review"] {
            let moved = value
                .pointer_mut(parent)
                .and_then(|parent| parent.as_object_mut())
                .and_then(|parent| parent.remove(key));
            if let (Some(moved), Some(decision)) = (moved, value.as_object_mut()) {
                decision.entry(key).or_insert(moved);
            }
        }
    }
    let Some(decision) = value.as_object_mut() else {
        return;
    };
    if let Some(action) = decision
        .get_mut("review")
        .and_then(|review| review.as_object_mut())
        .and_then(|review| review.remove("action"))
    {
        decision.entry("action").or_insert(action);
    }
    for key in ["cycle_id", "ratings", "development"] {
        if decision
            .get("review")
            .is_some_and(|review| review.is_object())
            && let Some(moved) = decision.remove(key)
            && let Some(review) = decision["review"].as_object_mut()
        {
            review.entry(key).or_insert(moved);
        }
    }
}

/// A life can describe itself in plain text and propose no trait change. The
/// meaning is clear, so fill in the parts that it left out.
fn complete_development(value: &mut serde_json::Value) {
    let Some(development) = value
        .pointer_mut("/review/development")
        .and_then(|development| development.as_object_mut())
    else {
        return;
    };
    for key in ["changes", "conflicting"] {
        let list = development
            .entry(key)
            .or_insert_with(|| serde_json::json!([]));
        if list.is_null() {
            *list = serde_json::json!([]);
        }
    }
    if let Some(image) = development.get_mut("self_image") {
        if image.is_string() {
            *image = serde_json::json!({"body": image.take()});
        }
        if let Some(image) = image.as_object_mut() {
            // Neither sure nor unsure.
            image.entry("confidence").or_insert(0.5.into());
        }
    }
}

/// Decode a JSON value into a decision, naming the failing schema path.
pub fn decision_from_value(mut value: serde_json::Value) -> Result<Decision, InferenceError> {
    lift_top_level_fields(&mut value);
    complete_development(&mut value);
    let decode = |value: &serde_json::Value| {
        serde_path_to_error::deserialize::<_, Decision>(value)
            .map_err(|error| schema_reason(&error))
    };
    let decision = match decode(&value) {
        Ok(decision) => decision,
        // A malformed optional relationship appraisal must not discard the
        // rest of the decision. Drop it, keep the safe code, decode again.
        Err(code) if code.contains(":decision.relationship") => {
            if let Some(object) = value.as_object_mut() {
                object.remove("relationship");
            }
            let mut decision = decode(&value).map_err(InferenceError::DecodeFailed)?;
            decision.relationship_dropped = Some(code);
            decision
        }
        Err(code) => return Err(InferenceError::DecodeFailed(code)),
    };
    if !decision.note.is_empty() {
        return Err(InferenceError::DecodeFailed("note_not_empty".into()));
    }
    Ok(decision)
}

fn schema_name(name: &str) -> Option<&str> {
    (!name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then_some(name)
}

fn backticked(message: &str) -> Option<&str> {
    message.split('`').nth(1)
}

fn schema_reason(error: &serde_path_to_error::Error<serde_json::Error>) -> String {
    use serde_path_to_error::Segment;
    let message = error.inner().to_string();
    let mut segments: Vec<_> = error.path().iter().collect();
    // The message names an unknown field. Its key is model text, so report it
    // only when it looks like a field name.
    if message.starts_with("unknown field")
        && let Some(Segment::Map { key }) = segments.last()
        && Some(key.as_str()) == backticked(&message)
    {
        segments.pop();
    }
    let mut path = String::from("decision");
    for segment in segments {
        match segment {
            Segment::Map { key } => match schema_name(key) {
                Some(key) => {
                    path.push('.');
                    path.push_str(key);
                }
                None => break,
            },
            Segment::Seq { .. } => path.push_str("[]"),
            Segment::Enum { .. } => {}
            Segment::Unknown => break,
        }
    }
    // serde names the fields or values that fit there. They come from this
    // schema, not from the model, so they are safe to show.
    let expected = message
        .split_once("expected ")
        .map(|(_, list)| {
            list.split('`')
                .skip(1)
                .step_by(2)
                .filter_map(schema_name)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|names| !names.is_empty())
        .map(|names| format!("; expected {names}"))
        .unwrap_or_default();
    if message.starts_with("unknown field") {
        match backticked(&message).and_then(schema_name) {
            Some(name) => format!("unknown_field:{path}.{name}{expected}"),
            None => format!("unknown_field:{path}{expected}"),
        }
    } else if message.starts_with("missing field") {
        match backticked(&message).and_then(schema_name) {
            Some(name) => format!("missing_field:{path}.{name}"),
            None => format!("missing_field:{path}"),
        }
    } else if message.starts_with("unknown variant") {
        match backticked(&message).and_then(schema_name) {
            Some(name) => format!("invalid_variant:{path}={name}{expected}"),
            None => format!("invalid_variant:{path}{expected}"),
        }
    } else {
        format!("type_mismatch:{path}")
    }
}

pub trait Provider: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn count_tokens(&self, text: &str) -> usize;
    fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> impl Future<Output = Result<Response, InferenceError>> + Send;
    /// A generation with any separate reasoning segment. With `capture`, a
    /// provider that can also returns the model output of a failed decode.
    fn generate_attempt(
        &self,
        request: Request,
        cancellation: CancellationToken,
        capture: bool,
    ) -> impl Future<Output = Attempt> + Send {
        let _ = capture;
        async move {
            let result = self.generate(request, cancellation).await;
            (result.map(|response| (response, None)), None)
        }
    }
}

pub struct Script {
    pub life_id: String,
    pub prompt: String,
    pub output: String,
    pub delay: Duration,
}

pub struct ScriptedProvider {
    scripts: Mutex<VecDeque<Script>>,
    recall_planning: bool,
}

impl ScriptedProvider {
    pub fn new(scripts: impl IntoIterator<Item = Script>) -> Self {
        Self {
            scripts: Mutex::new(scripts.into_iter().collect()),
            recall_planning: false,
        }
    }
    /// Advertise the recall planning capability, so scripts must answer it.
    pub fn with_recall_planning(mut self) -> Self {
        self.recall_planning = true;
        self
    }
}

impl Provider for ScriptedProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            text: true,
            images: false,
            structured_decisions: true,
            separate_reasoning: false,
            cancellation: true,
            recall_planning: self.recall_planning,
        }
    }

    // Exact byte tokens for this fake provider only. A real provider must use
    // its checkpoint tokenizer, including template and image overhead.
    fn count_tokens(&self, text: &str) -> usize {
        text.len()
    }

    async fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<Response, InferenceError> {
        request.profile.validate()?;
        if request.life_id.is_empty() {
            return Err(InferenceError::InvalidRequest);
        }
        if cancellation.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        let input_tokens = self.count_tokens(&request.prompt);
        if input_tokens > request.profile.context_tokens - request.profile.max_output_tokens {
            return Err(InferenceError::Budget);
        }
        let script = {
            let mut scripts = self.scripts.lock().await;
            let next = scripts.front().ok_or(InferenceError::ScriptMismatch)?;
            if next.life_id != request.life_id || next.prompt != request.prompt {
                return Err(InferenceError::ScriptMismatch);
            }
            scripts.pop_front().expect("front checked")
        };
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(InferenceError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(request.profile.timeout_ms)) => return Err(InferenceError::Timeout),
            _ = tokio::time::sleep(script.delay) => {}
        }
        if cancellation.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        let output_tokens = self.count_tokens(&script.output);
        if output_tokens > request.profile.max_output_tokens {
            return Err(InferenceError::Budget);
        }
        // Parse errors never echo raw model output into an ordinary log.
        let decision =
            serde_json::from_str(&script.output).map_err(|_| InferenceError::InvalidDecision)?;
        Ok(Response {
            life_id: request.life_id,
            epoch: request.epoch,
            decision,
            usage: Usage {
                input_tokens,
                output_tokens,
            },
        })
    }
}

pub fn fixture_decision(recipient: &str) -> Decision {
    Decision {
        relationship: None,
        goal: None,
        appraisal: None,
        interruption: None,
        review: None,
        request_dream: false,
        recall_plan: None,
        dream: None,
        action: Action::Send {
            recipient: recipient.into(),
            body: "Scripted provider: I received your message.".into(),
        },
        note: String::new(),
        next_wake_seconds: None,
        relationship_dropped: None,
    }
}

/// Local deterministic adapter exercising the same contract as model providers.
pub struct FixtureProvider {
    pub delay: Duration,
}
impl Provider for FixtureProvider {
    fn capabilities(&self) -> Capabilities {
        ScriptedProvider::new([]).capabilities()
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len()
    }
    async fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<Response, InferenceError> {
        let context: serde_json::Value =
            serde_json::from_str(&request.prompt).map_err(|_| InferenceError::InvalidRequest)?;
        let creator = context
            .get("creator_id")
            .and_then(|v| v.as_str())
            .ok_or(InferenceError::InvalidRequest)?;
        let decision = if context["message_sender"]["kind"] == "replicant" {
            let peer = context["message_sender"]["id"]
                .as_str()
                .ok_or(InferenceError::InvalidRequest)?;
            let mut decision = fixture_decision(peer);
            decision.action = if context["message_sender"]["automatic_message_number"]
                .as_u64()
                .is_some_and(|n| n < 6)
            {
                Action::Send {
                    recipient: peer.into(),
                    body: crate::continuity::PEER_FIXTURE_MESSAGE.into(),
                }
            } else {
                Action::Wait {}
            };
            decision
        } else if context.get("wake").is_some() && context.get("message").is_none() {
            Decision {
                relationship: None,
                goal: None,
                appraisal: None,
                interruption: None,
                review: None,
                request_dream: false,
                recall_plan: None,
                dream: None,
                action: Action::Wait {},
                note: String::new(),
                next_wake_seconds: None,
                relationship_dropped: None,
            }
        } else {
            fixture_decision(creator)
        };
        let output =
            serde_json::to_string(&decision).map_err(|_| InferenceError::InvalidDecision)?;
        ScriptedProvider::new([Script {
            life_id: request.life_id.clone(),
            prompt: request.prompt.clone(),
            output,
            delay: self.delay,
        }])
        .generate(request, cancellation)
        .await
    }
}

impl<P: Provider> Provider for &P {
    fn capabilities(&self) -> Capabilities {
        (**self).capabilities()
    }
    fn count_tokens(&self, text: &str) -> usize {
        (**self).count_tokens(text)
    }
    async fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<Response, InferenceError> {
        (**self).generate(request, cancellation).await
    }
    async fn generate_attempt(
        &self,
        request: Request,
        cancellation: CancellationToken,
        capture: bool,
    ) -> Attempt {
        (**self)
            .generate_attempt(request, cancellation, capture)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capped_output_cuts_on_a_character_boundary() {
        let short = capped_output("abc", false);
        assert_eq!((short.text.as_str(), short.truncated), ("abc", false));
        let long = capped_output(
            &format!("{}é", "x".repeat(MAX_REJECTED_OUTPUT_BYTES - 1)),
            false,
        );
        assert_eq!(long.text.len(), MAX_REJECTED_OUTPUT_BYTES - 1);
        assert!(long.truncated);
    }

    #[test]
    fn malformed_relationship_appraisal_is_dropped_not_fatal() {
        let decision = decode_decision(
            r#"{"relationship":{"participant_id":"p","trust_delta":0,"affection_delta":0,"attachment_delta":0,"reason":"SECRET"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
        )
        .unwrap();
        assert!(decision.relationship.is_none());
        assert_eq!(
            decision.relationship_dropped.as_deref(),
            Some("missing_field:decision.relationship.evidence")
        );
        assert!(
            !serde_json::to_string(&decision)
                .unwrap()
                .contains("dropped")
        );
        let unknown = decode_decision(
            r#"{"relationship":{"participant_id":"p","evidence":{"kind":"message","receipt_id":"r","secret_x":1},"trust_delta":0,"affection_delta":0,"attachment_delta":0,"reason":"r"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
        )
        .unwrap();
        assert_eq!(
            unknown.relationship_dropped.as_deref(),
            Some("unknown_field:decision.relationship.evidence.secret_x; expected receipt_id")
        );
        // Other fields still fail the whole decision.
        assert_eq!(
            code(r#"{"relationship":{},"note":"","next_wake_seconds":null}"#),
            "missing_field:decision.action"
        );
    }

    fn code(text: &str) -> String {
        match decode_decision(text) {
            Err(InferenceError::DecodeFailed(code)) => code,
            other => panic!("{:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn a_misplaced_action_brace_is_repaired() {
        let open = r#"{"action":{"kind":"notebook","operation":{"kind":"write","body":"x"},"note":"","next_wake_seconds":7}"#;
        for text in [open.to_owned(), format!("{open}\n}}")] {
            let decision = decode_decision(&text).unwrap();
            assert!(matches!(decision.action, Action::Notebook { .. }));
            assert_eq!(decision.next_wake_seconds, Some(7));
        }
        let inside = r#"{"action":{"kind":"notebook","operation":{"kind":"write","body":"x","note":"","next_wake_seconds":7}}}"#;
        assert_eq!(decode_decision(inside).unwrap().next_wake_seconds, Some(7));
        assert_eq!(
            code(
                r#"{"action":{"kind":"notebook","operation":{"kind":"write","body":"x","mood":1}}}"#
            ),
            "unknown_field:decision.action.mood; expected body"
        );
        // The top-level value wins over a copy inside the action.
        let copy = r#"{"action":{"kind":"wait","next_wake_seconds":9},"note":"","next_wake_seconds":null}"#;
        assert_eq!(decode_decision(copy).unwrap().next_wake_seconds, None);
        // A moved note obeys the same rule, and a cut-off answer still fails.
        assert_eq!(
            code(r#"{"action":{"kind":"wait","note":"SECRET","next_wake_seconds":null}}"#),
            "note_not_empty"
        );
        assert_eq!(
            code(r#"{"action":{"kind":"notebook","operation":{"kind":"write","body":"x"#),
            "not_json"
        );
    }

    #[test]
    fn misplaced_review_fields_are_repaired() {
        let review = r#""cycle_id":"c","ratings":[]"#;
        let development = r#""development":{"supporting":[],"conflicting":[],"changes":[],"self_image":null,"reason":"r"}"#;
        let rest = r#""action":{"kind":"wait"},"note":"","next_wake_seconds":null"#;
        for text in [
            format!(r#"{{"review":{{{review}}},{development},{rest}}}"#),
            format!(r#"{{"review":{{{review},{development},{rest}}}}}"#),
            format!(r#"{{"review":{{{review},{development}}},{rest}}}"#),
        ] {
            let review = decode_decision(&text).unwrap().review.unwrap();
            assert_eq!(review.cycle_id, "c");
            assert_eq!(review.development.unwrap().reason, "r", "{text}");
        }
        // Without a review there is no place for it.
        assert_eq!(
            code(&format!("{{{development},{rest}}}")),
            "unknown_field:decision.development; expected recall_plan, relationship, request_dream, dream, review, goal, interruption, appraisal, action, note, next_wake_seconds"
        );
    }

    #[test]
    fn unknown_recall_kinds_are_skipped() {
        let d = decode_decision(r#"{"recall_plan":{"needed":true,"queries":[{"text":"t","sources":["reading"],"kinds":["message","opinion"]}],"entities":[],"time_scope":"any"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#).unwrap();
        assert_eq!(
            d.recall_plan.unwrap().queries[0].kinds,
            vec![crate::continuity::RecallKind::Opinion]
        );
    }

    #[test]
    fn extra_closing_braces_are_dropped() {
        let wait = r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#;
        assert!(decode_decision(&format!("{wait}}}")).is_ok());
        assert!(decode_decision(&format!("{wait}}}\n}} ")).is_ok());
        assert_eq!(code(&format!("{wait}}} and more")), "trailing_text");
        assert_eq!(code(&format!("{wait}{wait}")), "trailing_text");
    }

    #[test]
    fn a_plain_text_self_image_is_accepted() {
        let text = r#"{"review":{"cycle_id":"c","ratings":[],"development":{"supporting":["e"],
            "self_image":"I return to windows.","reason":"r"}},"action":{"kind":"wait"}}"#;
        let development = decode_decision(text)
            .unwrap()
            .review
            .unwrap()
            .development
            .unwrap();
        assert!(development.changes.is_empty() && development.conflicting.is_empty());
        let image = development.self_image.unwrap();
        assert_eq!(image.body, "I return to windows.");
        assert_eq!(image.confidence, 0.5);
    }

    #[test]
    fn decode_reasons_name_schema_paths_only() {
        let wait = r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#;
        assert!(decode_decision(wait).is_ok());
        // The note must be empty, so an answer without one is complete.
        assert_eq!(
            decode_decision(r#"{"action":{"kind":"wait"}}"#)
                .unwrap()
                .note,
            ""
        );
        assert!(decode_decision(&format!("  ```json\n{wait}\n```  ")).is_ok());
        assert!(decode_decision(&format!("```\n{wait}\n```")).is_ok());
        let cases = [
            ("", "empty"),
            ("   ", "empty"),
            ("<think>x</think>{}", "think_tag"),
            ("Sure! Here it is", "not_json"),
            (&format!("{wait} trailing words"), "trailing_text"),
            (&format!("```json\n{wait}\n``` and ```x```"), "code_fence"),
            (
                r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":null,"SECRET_KEY":1}"#,
                "unknown_field:decision; expected recall_plan, relationship, request_dream, dream, review, goal, interruption, appraisal, action, note, next_wake_seconds",
            ),
            (
                r#"{"appraisal":{"encounter_id":"e","valence_impulse":0,"arousal_impulse":0,"curiosity_delta":0,"secret_why":"x"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
                "unknown_field:decision.appraisal.secret_why; expected encounter_id, valence_impulse, arousal_impulse, curiosity_delta",
            ),
            (r#"{"note":""}"#, "missing_field:decision.action"),
            (
                r#"{"action":{"kind":"send","recipient":"a"},"note":"","next_wake_seconds":null}"#,
                "missing_field:decision.action.body",
            ),
            (
                r#"{"action":{"kind":"SECRET_VARIANT"},"note":"","next_wake_seconds":null}"#,
                "invalid_variant:decision.action.kind; expected wait, decline_reply, remember_conversation, research, introduce, respond_introduction, share, approach, contact_proactive, contact_mute, contact_boundary, create, revise, read, read_page, opinion, assess_reading, notebook, sleep, reflect, send, alert",
            ),
            (
                r#"{"recall_plan":{"needed":true,"queries":[],"entities":[],"time_scope":"soon"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
                "invalid_variant:decision.recall_plan.time_scope=soon; expected any, recent, older",
            ),
            (
                r#"{"action":{"kind":"notebook","operation":{"kind":"start_project","project_id":"p","aim":"a","done_when":"d","next_step":"n"}}}"#,
                "unknown_field:decision.action.project_id; expected aim, done_when, next_step, priority",
            ),
            (
                r#"{"action":{"kind":"notebook","operation":{"kind":"jot","body":"x"}}}"#,
                "invalid_variant:decision.action=jot; expected write, margin_note, search, open, list, revise, delete, open_question, resolve_question, set_commitment, revise_commitment, close_commitment, start_project, project_step, finish_project, show_draft, follow_feed, unfollow_feed, request_tool",
            ),
            (
                r#"{"action":{"kind":"notebook","operation":{"kind":"set_commitment","body":"x","priority":"medium"}}}"#,
                "invalid_variant:decision.action=medium; expected high, normal, low, rule",
            ),
            (
                r#"{"review":{"cycle_id":"c","ratings":[{"encounter_id":"e","importance":"SECRET_VALUE","reason":"r"}]},"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
                "type_mismatch:decision.review.ratings[].importance",
            ),
            (
                r#"{"action":{"kind":"send","recipient":5,"body":"x"},"note":"","next_wake_seconds":null}"#,
                "type_mismatch:decision.action",
            ),
            (
                r#"{"action":{"kind":"wait"},"note":"SECRET_NOTE","next_wake_seconds":null}"#,
                "note_not_empty",
            ),
        ];
        for (text, expected) in cases {
            let actual = code(text);
            assert_eq!(actual, expected, "{text}");
            assert!(!actual.contains("SECRET"));
        }
    }
}
