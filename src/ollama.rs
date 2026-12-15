//! Stateless chat over Ollama's native API on a loopback socket or an
//! operator's SSH tunnel. The native API sets the context window per request,
//! keeps thinking in a separate field and forces a JSON answer.
use crate::inference::{
    Attempt, Capabilities, InferenceError as Error, Provider, ReasoningSegment, RejectedOutput,
    Request, Response, Usage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio_util::sync::CancellationToken;

pub const TEMPLATE_VERSION: &str = "visible-event-v25+ollama-v1";
const SYSTEM: &str = include_str!("basalt_prompt.txt");
/// Bytes kept for the chat template's own tokens. A token is at least one
/// byte, so a prompt that fits in bytes cannot be truncated by the server.
const TEMPLATE_MARGIN: usize = 512;
const MAX_REASONING_BYTES: usize = 8192;
const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OllamaConfig {
    pub address: SocketAddr,
    /// The model name exactly as `ollama list` shows it, for example `qwen3:8b`.
    pub model: String,
    /// A prefix of the model digest from `ollama list`, at least 12 hex digits.
    /// The daemon checks it against the server before the first decision.
    pub revision: String,
    /// Ask the model to think and keep that text as private reasoning.
    #[serde(default)]
    pub thinking: bool,
    /// Allow a non-loopback address. Ollama has no authentication or TLS, so
    /// every life's private context crosses the network unencrypted.
    #[serde(default)]
    pub allow_network: bool,
}

impl OllamaConfig {
    pub fn valid(&self) -> bool {
        let ip = self.address.ip();
        (ip.is_loopback() || (self.allow_network && !ip.is_unspecified() && !ip.is_multicast()))
            && self.address.port() != 0
            && !self.model.trim().is_empty()
            && self.model.len() <= 256
            && (12..=64).contains(&self.revision.len())
            && self.revision.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

pub struct Ollama {
    config: OllamaConfig,
    client: reqwest::Client,
}

impl Ollama {
    pub fn new(config: OllamaConfig) -> Result<Self, Error> {
        if !config.valid() {
            return Err(Error::InvalidRequest);
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Unavailable)?;
        Ok(Self { config, client })
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.config.address)
    }

    async fn get_json(mut response: reqwest::Response) -> Result<Value, Error> {
        if !response.status().is_success() {
            return Err(Error::Unavailable);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if data.len() + chunk.len() > MAX_REPLY_BYTES {
                return Err(Error::Budget);
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| Error::InvalidDecision)
    }

    /// Check that the server holds the configured model with the configured
    /// digest. Call once before taking work.
    pub async fn verify(&self) -> Result<(), Error> {
        let response = self
            .client
            .get(self.url("/api/tags"))
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let tags = Self::get_json(response).await?;
        let wanted = &self.config.model;
        let found = tags["models"].as_array().into_iter().flatten().any(|m| {
            let name = m["name"].as_str().unwrap_or_default();
            (name == wanted || name.strip_suffix(":latest") == Some(wanted))
                && m["digest"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_start_matches("sha256:")
                    .starts_with(&self.config.revision)
        });
        if found {
            Ok(())
        } else {
            Err(Error::InvalidRequest)
        }
    }

    async fn exchange(
        &self,
        r: Request,
        rejected: Option<&mut Option<RejectedOutput>>,
    ) -> Result<(Response, Option<ReasoningSegment>), Error> {
        let profile = &r.profile;
        if SYSTEM.len() + r.prompt.len() + TEMPLATE_MARGIN
            > profile.context_tokens - profile.max_output_tokens
        {
            return Err(Error::Budget);
        }
        let body = json!({"model": profile.model, "stream": false, "format": "json",
            "think": self.config.thinking,
            "options": {"temperature": profile.temperature, "seed": profile.seed,
                "num_ctx": profile.context_tokens, "num_predict": profile.max_output_tokens},
            "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": r.prompt}]});
        let response = self
            .client
            .post(self.url("/api/chat"))
            .json(&body)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        let reply = Self::get_json(response).await?;
        let message = &reply["message"];
        if reply["model"] != self.config.model.as_str()
            || reply["done"] != true
            || message["role"] != "assistant"
            || message["tool_calls"]
                .as_array()
                .is_some_and(|c| !c.is_empty())
        {
            return Err(Error::InvalidDecision);
        }
        let content = message["content"].as_str().ok_or(Error::InvalidDecision)?;
        let thinking = message["thinking"].as_str().unwrap_or_default();
        if !self.config.thinking && !thinking.trim().is_empty() {
            return Err(Error::InvalidDecision);
        }
        let reasoning = (!thinking.trim().is_empty()).then(|| {
            let end = thinking.floor_char_boundary(MAX_REASONING_BYTES);
            ReasoningSegment::new(&thinking[..end], end < thinking.len())
        });
        if reply["done_reason"] != "stop" {
            // The output limit cut the answer; keep it when capture is on.
            if let Some(slot) = rejected {
                *slot = Some(RejectedOutput {
                    answer: crate::inference::capped_output(content, true),
                    reasoning,
                });
            }
            return Err(Error::DecodeFailed("output_limit".into()));
        }
        let usage = Usage {
            // Ollama omits prompt tokens it served from its cache.
            input_tokens: reply["prompt_eval_count"].as_u64().unwrap_or(0) as usize,
            output_tokens: reply["eval_count"].as_u64().unwrap_or(0) as usize,
        };
        if usage.output_tokens == 0
            || usage.output_tokens > profile.max_output_tokens
            || usage.input_tokens > profile.context_tokens - profile.max_output_tokens
        {
            return Err(Error::Budget);
        }
        let decision = crate::inference::decode_answer(content, reasoning.as_ref(), rejected)?;
        Ok((
            Response {
                life_id: r.life_id,
                epoch: r.epoch,
                decision,
                usage,
            },
            reasoning,
        ))
    }
}

impl Provider for Ollama {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            text: true,
            images: false,
            structured_decisions: true,
            separate_reasoning: self.config.thinking,
            cancellation: true,
            recall_planning: true,
        }
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len()
    }
    async fn generate(&self, r: Request, cancel: CancellationToken) -> Result<Response, Error> {
        self.generate_attempt(r, cancel, false)
            .await
            .0
            .map(|(response, _)| response)
    }
    async fn generate_attempt(
        &self,
        r: Request,
        cancel: CancellationToken,
        capture: bool,
    ) -> Attempt {
        let mut rejected = None;
        let result = async {
            r.profile.validate()?;
            if r.life_id.is_empty()
                || r.profile.model != self.config.model
                || r.profile.revision != self.config.revision
                || r.profile.template_version != TEMPLATE_VERSION
            {
                return Err(Error::InvalidRequest);
            }
            let timeout = Duration::from_millis(r.profile.timeout_ms);
            let slot = capture.then_some(&mut rejected);
            tokio::select! {biased;
                _=cancel.cancelled()=>Err(Error::Cancelled),
                result=tokio::time::timeout(timeout,self.exchange(r, slot))=>result.unwrap_or(Err(Error::Timeout))
            }
        }
        .await;
        (result, rejected)
    }
}
