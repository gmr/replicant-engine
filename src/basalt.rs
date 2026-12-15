//! Stateless Chat Completions over a local connection or an operator's SSH tunnel.
use crate::inference::{
    Attempt, Capabilities, InferenceError as Error, Provider, RejectedOutput, Request, Response,
    Usage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio_util::sync::CancellationToken;
pub const TEMPLATE_VERSION: &str = "visible-event-v25+basalt-v4";
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BasaltConfig {
    pub address: SocketAddr,
    pub model: String,
    pub revision: String,
}
impl BasaltConfig {
    pub fn valid(&self) -> bool {
        self.address.ip().is_loopback()
            && self.address.port() != 0
            && [&self.model, &self.revision]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 256)
    }
}
pub struct Basalt {
    config: BasaltConfig,
    client: reqwest::Client,
}
impl Basalt {
    pub fn new(config: BasaltConfig) -> Result<Self, Error> {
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
    /// With a slot, a decode failure fills it with the raw answer.
    async fn exchange(
        &self,
        r: Request,
        rejected: Option<&mut Option<RejectedOutput>>,
    ) -> Result<Response, Error> {
        let profile = &r.profile;
        let body = json!({"model":profile.model,"temperature":profile.temperature,"seed":profile.seed,
            "max_tokens":profile.max_output_tokens,"stream":false,"chat_template_kwargs":{"enable_thinking":false},
            "messages":[{"role":"system","content":include_str!("basalt_prompt.txt")},{"role":"user","content":r.prompt}]});
        let (content, usage) = self
            .complete(body, profile.context_tokens, profile.max_output_tokens)
            .await?;
        let decision = crate::inference::decode_decision(&content)
            .and_then(|decision| {
                let text = serde_json::to_string(&decision).map_err(|_| Error::InvalidDecision)?;
                if text.contains("<think>") || text.contains("</think>") {
                    return Err(Error::DecodeFailed("think_tag".into()));
                }
                Ok(decision)
            })
            .inspect_err(|_| {
                if let Some(slot) = rejected {
                    *slot = Some(RejectedOutput {
                        answer: crate::inference::capped_output(&content, false),
                        reasoning: None,
                    });
                }
            })?;
        Ok(Response {
            life_id: r.life_id,
            epoch: r.epoch,
            decision,
            usage,
        })
    }
    async fn complete(
        &self,
        body: Value,
        context: usize,
        max_output: usize,
    ) -> Result<(String, Usage), Error> {
        let bytes = serde_json::to_vec(&body).map_err(|_| Error::InvalidRequest)?;
        if bytes.len() > 1_048_576 {
            return Err(Error::Budget);
        }
        let mut response = self
            .client
            .post(format!(
                "http://{}/v1/chat/completions",
                self.config.address
            ))
            .header("Content-Type", "application/json")
            .body(bytes)
            .send()
            .await
            .map_err(|_| Error::Unavailable)?;
        if !response.status().is_success() {
            return Err(Error::Unavailable);
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unavailable)? {
            if data.len() + chunk.len() > 65536 {
                return Err(Error::Budget);
            }
            data.extend_from_slice(&chunk);
        }
        let reply: Value = serde_json::from_slice(&data).map_err(|_| Error::InvalidDecision)?;
        let choice = &reply["choices"][0];
        let msg = &choice["message"];
        if reply["model"] != self.config.model
            || reply["choices"].as_array().is_none_or(|a| a.len() != 1)
            || choice["finish_reason"] != "stop"
            || msg["role"] != "assistant"
            || !msg["tool_calls"].is_null()
            || ["reasoning", "reasoning_content"]
                .iter()
                .any(|k| !msg[*k].is_null() && msg[*k] != "")
        {
            return Err(Error::InvalidDecision);
        }
        let tokens = |key: &str| {
            reply["usage"][key]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or(Error::Budget)
        };
        let usage = Usage {
            input_tokens: tokens("prompt_tokens")?,
            output_tokens: tokens("completion_tokens")?,
        };
        if usage.input_tokens > context - max_output || usage.output_tokens > max_output {
            return Err(Error::Budget);
        }

        Ok((
            msg["content"]
                .as_str()
                .ok_or(Error::InvalidDecision)?
                .to_owned(),
            usage,
        ))
    }
}
impl Provider for Basalt {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            text: true,
            images: false,
            structured_decisions: true,
            separate_reasoning: false,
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
        (result.map(|response| (response, None)), rejected)
    }
}
