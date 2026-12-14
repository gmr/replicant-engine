//! Private, bounded JSON-line transport for a reviewed local inference worker.
//! This module never dispatches model actions or persists prompts/worker output.
use crate::inference::{
    Capabilities, Decision, InferenceError, Profile, Provider, Request, Response, Usage,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;
pub const TEMPLATE_VERSION: &str = "visible-event-v19+mlx-worker-v2";
const MAX_REQUEST_BYTES: usize = 1_048_576;
const MAX_RESPONSE_BYTES: usize = 65_536;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WorkerLaunch {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub model: String,
    pub revision: String,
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
struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        // The child owns a separate process group. A dropped generation must not
        // leave work (including a worker helper) consuming the accelerator.
        if let Some(pid) = self.child.id() {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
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
}
pub struct LocalWorkerProvider {
    launch: WorkerLaunch,
    worker: Mutex<Option<Worker>>,
}
impl LocalWorkerProvider {
    pub fn new(launch: WorkerLaunch) -> Result<Self, InferenceError> {
        launch.validate()?;
        Ok(Self {
            launch,
            worker: Mutex::new(None),
        })
    }
    fn spawn(&self) -> Result<Worker, InferenceError> {
        use std::os::unix::process::CommandExt;
        let mut command = Command::new(&self.launch.executable);
        command
            .args(&self.launch.arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().map_err(|_| InferenceError::Unavailable)?;
        let input = child.stdin.take().ok_or(InferenceError::Unavailable)?;
        let output = BufReader::new(child.stdout.take().ok_or(InferenceError::Unavailable)?);
        Ok(Worker {
            child,
            input,
            output,
        })
    }
    async fn exchange(&self, request: Request) -> Result<Response, InferenceError> {
        let mut slot = self.worker.lock().await;
        // Taking ownership makes cancellation/drop kill the in-flight worker. Only
        // a completely validated response returns it to the reusable idle slot.
        let mut worker = match slot.take() {
            Some(worker) => worker,
            None => self.spawn()?,
        };
        let id = uuid::Uuid::new_v4().to_string();
        let mut bytes = serde_json::to_vec(&WireRequest {
            protocol: 1,
            request_id: &id,
            life_id: &request.life_id,
            epoch: request.epoch,
            prompt: &request.prompt,
            profile: &request.profile,
        })
        .map_err(|_| InferenceError::InvalidRequest)?;
        if bytes.len() >= MAX_REQUEST_BYTES {
            return Err(InferenceError::Budget);
        }
        bytes.push(b'\n');
        worker
            .input
            .write_all(&bytes)
            .await
            .map_err(|_| InferenceError::Unavailable)?;
        worker
            .input
            .flush()
            .await
            .map_err(|_| InferenceError::Unavailable)?;
        let mut result = Vec::new();
        loop {
            let buffer = worker
                .output
                .fill_buf()
                .await
                .map_err(|_| InferenceError::Unavailable)?;
            if buffer.is_empty() {
                return Err(InferenceError::Unavailable);
            }
            let newline = buffer.iter().position(|b| *b == b'\n');
            let count = newline.map_or(buffer.len(), |at| at + 1);
            if result.len() + count > MAX_RESPONSE_BYTES {
                return Err(InferenceError::InvalidDecision);
            }
            result.extend_from_slice(&buffer[..count]);
            worker.output.consume(count);
            if newline.is_some() {
                break;
            }
        }
        let reply: WireResponse =
            serde_json::from_slice(&result).map_err(|_| InferenceError::InvalidDecision)?;
        if reply.protocol != 1
            || reply.request_id != id
            || reply.life_id != request.life_id
            || reply.epoch != request.epoch
            || reply.model != self.launch.model
            || reply.revision != self.launch.revision
        {
            return Err(InferenceError::InvalidDecision);
        }
        if let Some(error) = reply.error {
            return Err(match error.as_str() {
                "budget" => InferenceError::Budget,
                "invalid_request" => InferenceError::InvalidRequest,
                "invalid_decision" => InferenceError::InvalidDecision,
                _ => InferenceError::Unavailable,
            });
        }
        if reply.input_tokens == 0
            || reply.input_tokens
                > request.profile.context_tokens - request.profile.max_output_tokens
            || reply.output_tokens > request.profile.max_output_tokens
            || reply.output_tokens == 0
        {
            return Err(InferenceError::Budget);
        }
        let decision_text = reply.decision.to_string();
        if decision_text.contains("<think>") || decision_text.contains("</think>") {
            return Err(InferenceError::InvalidDecision);
        }
        let decision: Decision =
            serde_json::from_value(reply.decision).map_err(|_| InferenceError::InvalidDecision)?;
        if !decision.note.is_empty() {
            return Err(InferenceError::InvalidDecision);
        }
        *slot = Some(worker);
        Ok(Response {
            life_id: request.life_id,
            epoch: request.epoch,
            decision,
            usage: Usage {
                input_tokens: reply.input_tokens,
                output_tokens: reply.output_tokens,
            },
        })
    }
    /// Called on orderly shutdown. Dropped provider/generation also kills workers.
    pub async fn shutdown(&self) {
        if let Some(mut worker) = self.worker.lock().await.take() {
            if let Some(pid) = worker.child.id() {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            let _ = worker.child.wait().await;
        }
    }
}
impl Provider for LocalWorkerProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            text: true,
            images: false,
            structured_decisions: true,
            separate_reasoning: false,
            cancellation: true,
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
            result=tokio::time::timeout(timeout,self.exchange(request))=>result.unwrap_or(Err(InferenceError::Timeout))
        }
    }
}
