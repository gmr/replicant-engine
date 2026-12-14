//! Operator-owned limits, read before any store is opened. No model or policy overrides.
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    pub embedding: Option<crate::embedding::EmbeddingConfig>,
    pub creator_chat_review: Option<crate::basalt::BasaltConfig>,
    pub basalt: Option<crate::basalt::BasaltConfig>,
    pub local_worker: Option<crate::local_worker::WorkerLaunch>,
    pub context_tokens: usize,
    pub max_output_tokens: usize,
    pub timeout_ms: u64,
    pub max_inference_attempts: u32,
    pub retry_backoff_ms: u64,
    pub max_pending_inputs: usize,
    pub life_tokens_per_active_hour: i64,
    pub host_tokens_per_wall_hour: i64,
}
impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            embedding: None,
            creator_chat_review: None,
            basalt: None,
            local_worker: None,
            context_tokens: 32768,
            max_output_tokens: 1024,
            timeout_ms: 61000,
            max_inference_attempts: 3,
            retry_backoff_ms: 1000,
            max_pending_inputs: 64,
            life_tokens_per_active_hour: 262144,
            host_tokens_per_wall_hour: 524288,
        }
    }
}
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read engine configuration")]
    Io(#[from] std::io::Error),
    #[error("engine configuration exceeds 64 KiB")]
    TooLarge,
    #[error("invalid engine TOML configuration (check field names and value types)")]
    Syntax,
    #[error(
        "context_tokens must be between 2 and 1048576; max_output_tokens must be positive and smaller than context_tokens"
    )]
    Tokens,
    #[error(
        "local_worker requires an absolute executable path, model identity, revision and bounded arguments"
    )]
    Worker,
    #[error(
        "basalt requires a loopback socket, model and revision and cannot coexist with local_worker"
    )]
    Basalt,
    #[error(
        "creator_chat_review requires a valid loopback reviewer and a different configured generation model"
    )]
    ChatReview,
    #[error("invalid local embedding worker configuration")]
    Embedding,
    #[error("timeout_ms must be between 1 and 300000")]
    Timeout,
    #[error("max_pending_inputs must be between 1 and 1024")]
    Queue,
    #[error(
        "max_inference_attempts must be between 1 and 10; retry_backoff_ms between 1 and 60000"
    )]
    Retry,
    #[error("hourly token limits must each fit one context reservation and be at most 1000000000")]
    Budget,
}
impl EngineConfig {
    pub fn parse(source: &str) -> Result<Self, ConfigError> {
        if source.len() > 65536 {
            return Err(ConfigError::TooLarge);
        }
        let config: Self = toml::from_str(source).map_err(|_| ConfigError::Syntax)?;
        config.validate()?;
        Ok(config)
    }
    pub fn read(path: &Path) -> Result<Self, ConfigError> {
        let file = std::fs::File::open(path)?;
        let mut source = String::new();
        file.take(65537).read_to_string(&mut source)?;
        Self::parse(&source)
    }
    pub fn load(root: &Path) -> Result<Self, ConfigError> {
        match Self::read(&root.join("engine.toml")) {
            Err(ConfigError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(Self::default())
            }
            result => result,
        }
    }
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(review) = &self.creator_chat_review {
            let generator = self
                .basalt
                .as_ref()
                .map(|b| (&b.model, &b.revision))
                .or_else(|| self.local_worker.as_ref().map(|w| (&w.model, &w.revision)));
            if !review.valid()
                || !generator.is_some_and(|(model, revision)| {
                    *model != review.model && *revision != review.revision
                })
            {
                return Err(ConfigError::ChatReview);
            }
        }
        if let Some(config) = &self.basalt
            && (self.local_worker.is_some() || !config.valid())
        {
            return Err(ConfigError::Basalt);
        }
        if self
            .embedding
            .as_ref()
            .is_some_and(|encoder| encoder.validate().is_err())
        {
            return Err(ConfigError::Embedding);
        }
        if self
            .local_worker
            .as_ref()
            .is_some_and(|worker| worker.validate().is_err())
        {
            return Err(ConfigError::Worker);
        }
        if !(2..=1048576).contains(&self.context_tokens)
            || self.max_output_tokens == 0
            || self.max_output_tokens >= self.context_tokens
        {
            return Err(ConfigError::Tokens);
        }
        if !(1..=300000).contains(&self.timeout_ms) {
            return Err(ConfigError::Timeout);
        }
        if !(1..=10).contains(&self.max_inference_attempts)
            || !(1..=60000).contains(&self.retry_backoff_ms)
        {
            return Err(ConfigError::Retry);
        }
        if !(1..=1024).contains(&self.max_pending_inputs) {
            return Err(ConfigError::Queue);
        }
        if ![
            self.life_tokens_per_active_hour,
            self.host_tokens_per_wall_hour,
        ]
        .iter()
        .all(|limit| (self.context_tokens as i64..=1000000000).contains(limit))
        {
            return Err(ConfigError::Budget);
        }
        Ok(())
    }
    pub(crate) fn reservation(&self) -> i64 {
        self.context_tokens as i64
    }
}
