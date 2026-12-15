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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<crate::continuity::RecallKind>,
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
    pub note: String,
    pub next_wake_seconds: Option<u64>,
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReasoningSegment {
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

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
    #[error("the engine rejected the proposed decision: {0}")]
    RejectedDecision(&'static str),
}

pub trait Provider: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn count_tokens(&self, text: &str) -> usize;
    fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> impl Future<Output = Result<Response, InferenceError>> + Send;
    fn generate_recorded(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> impl Future<Output = Result<(Response, Option<ReasoningSegment>), InferenceError>> + Send
    {
        async move {
            self.generate(request, cancellation)
                .await
                .map(|response| (response, None))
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
    async fn generate_recorded(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<(Response, Option<ReasoningSegment>), InferenceError> {
        (**self).generate_recorded(request, cancellation).await
    }
}
