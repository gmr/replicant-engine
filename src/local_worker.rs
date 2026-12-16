//! Private, bounded JSON-line transport for a reviewed local inference worker.
//! This module never dispatches model actions or persists prompts/worker output.
use crate::inference::{
    Attempt, Capabilities, InferenceError, Profile, Provider, ReasoningSegment, RejectedOutput,
    Request, Response, Usage,
};
use crate::private_worker::JsonWorker;
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;
pub const TEMPLATE_VERSION: &str = "visible-event-v25+mlx-worker-v8";
const MAX_REQUEST_BYTES: usize = 1_048_576;
const MAX_RESPONSE_BYTES: usize = 65_536;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkerLaunch {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub model: String,
    pub revision: String,
    #[serde(default)]
    pub thinking: bool,
}
impl WorkerLaunch {
    pub fn validate(&self) -> Result<(), InferenceError> {
        if !self.executable.is_absolute()
            || self.model.trim().is_empty()
            || self.revision.trim().is_empty()
            || self.model.len() > 256
            || self.revision.len() > 256
            || self.arguments.len() > 16
            || self
                .arguments
                .iter()
                .any(|a| a.len() > 4096 || a.contains('\0'))
        {
            return Err(InferenceError::InvalidRequest);
        }
        Ok(())
    }
}
#[derive(Serialize)]
struct WireRequest<'a> {
    protocol: u8,
    request_id: &'a str,
    life_id: &'a str,
    epoch: u64,
    prompt: &'a str,
    profile: &'a Profile,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    thinking: bool,
    /// Ask for the raw answer text on `invalid_decision`. Sent only when the
    /// operator enables `[reasoning] capture_rejected_decision`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    capture_rejected: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireResponse {
    protocol: u8,
    request_id: String,
    life_id: String,
    epoch: u64,
    model: String,
    revision: String,
    decision: serde_json::Value,
    input_tokens: usize,
    output_tokens: usize,
    #[serde(default)]
    error: Option<String>,
    /// A worker-side reason from `DECODE_REASONS` for an invalid decision.
    #[serde(default)]
    decode_reason: Option<String>,
    #[serde(default)]
    reasoning: Option<ReasoningSegment>,
    /// The raw answer of an invalid decision, only when the request asked.
    #[serde(default)]
    raw_output: Option<ReasoningSegment>,
}
pub struct LocalWorkerProvider {
    launch: WorkerLaunch,
    worker: JsonWorker,
}
impl LocalWorkerProvider {
    pub fn new(launch: WorkerLaunch) -> Result<Self, InferenceError> {
        launch.validate()?;
        Ok(Self {
            worker: JsonWorker::new(launch.clone()),
            launch,
        })
    }
    /// With `capture`, a decode failure fills `rejected` with the raw answer.
    async fn exchange(
        &self,
        request: Request,
        thinking: bool,
        capture: bool,
        rejected: &mut Option<RejectedOutput>,
    ) -> Result<(Response, Option<ReasoningSegment>), InferenceError> {
        let id = uuid::Uuid::new_v4().to_string();
        let mut bytes = serde_json::to_vec(&WireRequest {
            protocol: 1,
            request_id: &id,
            life_id: &request.life_id,
            epoch: request.epoch,
            prompt: &request.prompt,
            profile: &request.profile,
            thinking,
            capture_rejected: capture,
        })
        .map_err(|_| InferenceError::InvalidRequest)?;
        if bytes.len() >= MAX_REQUEST_BYTES {
            return Err(InferenceError::Budget);
        }
        bytes.push(b'\n');
        let valid_reasoning = |segment: &ReasoningSegment| {
            thinking && !segment.text.trim().is_empty() && segment.text.len() <= 8192
        };
        self.worker
            .exchange(bytes, MAX_RESPONSE_BYTES, |result| {
                let mut reply: WireResponse =
                    serde_json::from_slice(result).map_err(|_| InferenceError::InvalidDecision)?;
                if reply.protocol != 1
                    || reply.request_id != id
                    || reply.life_id != request.life_id
                    || reply.epoch != request.epoch
                    || reply.model != self.launch.model
                    || reply.revision != self.launch.revision
                {
                    return Err(InferenceError::InvalidDecision);
                }
                if reply.raw_output.is_some()
                    && (!capture || reply.error.as_deref() != Some("invalid_decision"))
                {
                    return Err(InferenceError::InvalidDecision);
                }
                // The worker parses strictly. Repair a missing last brace here.
                if reply.decode_reason.as_deref() == Some("not_json")
                    && let Some(raw) = reply.raw_output.as_ref().filter(|raw| !raw.truncated)
                    && let Some(decision) = crate::inference::close_object(&raw.text)
                {
                    reply.decision = decision;
                    reply.error = None;
                }
                if let Some(error) = reply.error {
                    if let Some(answer) = reply.raw_output {
                        let reasoning = reply.reasoning.filter(valid_reasoning);
                        *rejected = Some(RejectedOutput {
                            answer: crate::inference::capped_output(&answer.text, answer.truncated),
                            reasoning,
                        });
                    }
                    return Err(match error.as_str() {
                        "budget" => InferenceError::Budget,
                        "invalid_request" => InferenceError::InvalidRequest,
                        "invalid_decision" => match reply.decode_reason.as_deref() {
                            Some(reason) if crate::inference::DECODE_REASONS.contains(&reason) => {
                                InferenceError::DecodeFailed(reason.into())
                            }
                            _ => InferenceError::InvalidDecision,
                        },
                        _ => InferenceError::Unavailable,
                    });
                }
                if reply
                    .reasoning
                    .as_ref()
                    .is_some_and(|segment| !valid_reasoning(segment))
                {
                    return Err(InferenceError::InvalidDecision);
                }
                if reply.input_tokens == 0
                    || reply.input_tokens
                        > request.profile.context_tokens - request.profile.max_output_tokens
                    || reply.output_tokens > request.profile.max_output_tokens
                    || reply.output_tokens == 0
                {
                    return Err(InferenceError::Budget);
                }
                let decision = crate::inference::decode_answer(
                    &reply.decision.to_string(),
                    reply.reasoning.as_ref(),
                    capture.then_some(rejected),
                )?;
                Ok((
                    Response {
                        life_id: request.life_id,
                        epoch: request.epoch,
                        decision,
                        usage: Usage {
                            input_tokens: reply.input_tokens,
                            output_tokens: reply.output_tokens,
                        },
                    },
                    reply.reasoning,
                ))
            })
            .await
    }
    /// Load and prefill before claiming any life work. This synthetic request
    /// has no life state, receipt, or permission to dispatch an action.
    pub(crate) async fn warm_up(
        &self,
        cancellation: CancellationToken,
    ) -> Result<(), InferenceError> {
        let request = Request {
            life_id: "startup-warmup".into(),
            epoch: 0,
            prompt: r#"Synthetic startup warmup. Return exactly {"action":{"kind":"wait"},"note":"","next_wake_seconds":null}."#.into(),
            profile: Profile {
                model: self.launch.model.clone(),
                revision: self.launch.revision.clone(),
                template_version: TEMPLATE_VERSION.into(),
                temperature: 0.0,
                seed: 0,
                context_tokens: 8192,
                max_output_tokens: 64,
                timeout_ms: 300_000,
            },
        };
        self.generate(request, cancellation).await.map(|_| ())
    }

    /// Called on orderly shutdown. Dropped provider/generation also kills workers.
    pub async fn shutdown(&self) {
        self.worker.shutdown().await;
    }
    async fn generate_mode(
        &self,
        request: Request,
        cancellation: CancellationToken,
        thinking: bool,
        capture: bool,
    ) -> Attempt {
        let mut rejected = None;
        let result = async {
            request.profile.validate()?;
            if request.life_id.is_empty()
                || request.prompt.len() > MAX_REQUEST_BYTES
                || request.profile.model != self.launch.model
                || request.profile.revision != self.launch.revision
            {
                return Err(InferenceError::InvalidRequest);
            }
            let timeout = Duration::from_millis(request.profile.timeout_ms);
            tokio::select! {biased;
                _=cancellation.cancelled()=>Err(InferenceError::Cancelled),
                result=tokio::time::timeout(timeout,self.exchange(request, thinking, capture, &mut rejected))=>result.unwrap_or(Err(InferenceError::Timeout))
            }
        }
        .await;
        (result, rejected)
    }
}
impl Provider for LocalWorkerProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            text: true,
            images: false,
            structured_decisions: true,
            separate_reasoning: self.launch.thinking,
            cancellation: true,
            recall_planning: true,
        }
    }
    // This is a conservative byte bound, not a checkpoint tokenizer result. The
    // worker MUST count the full templated input before starting generation.
    fn count_tokens(&self, text: &str) -> usize {
        text.len()
    }
    async fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<Response, InferenceError> {
        self.generate_mode(request, cancellation, false, false)
            .await
            .0
            .map(|(response, _)| response)
    }
    async fn generate_attempt(
        &self,
        request: Request,
        cancellation: CancellationToken,
        capture: bool,
    ) -> Attempt {
        self.generate_mode(request, cancellation, self.launch.thinking, capture)
            .await
    }
}
