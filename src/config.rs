//! Operator-owned limits, read before any store is opened. No model or policy overrides.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EngineConfig {
    pub brave_search: Option<BraveSearchConfig>,
    pub openai_fetch: Option<OpenAiFetchConfig>,
    pub proactive_creator_chat: Vec<String>,
    pub embedding: Option<crate::embedding::EmbeddingConfig>,
    pub recall_planning: RecallPlanningConfig,
    pub conversation_memory_review: ReviewLimits,
    pub reasoning: ReasoningConfig,
    // Read older config files and backup manifests without retaining reviewer settings.
    #[doc(hidden)]
    #[serde(skip_serializing, deserialize_with = "ignore_retired_review")]
    pub creator_chat_review: (),
    pub basalt: Option<crate::basalt::BasaltConfig>,
    pub ollama: Option<crate::ollama::OllamaConfig>,
    pub local_worker: Option<crate::local_worker::WorkerLaunch>,
    pub context_tokens: usize,
    pub max_output_tokens: usize,
    pub timeout_ms: u64,
    pub max_inference_attempts: u32,
    pub retry_backoff_ms: u64,
    pub max_pending_inputs: usize,
    pub life_tokens_per_active_hour: i64,
    pub host_tokens_per_wall_hour: i64,
    /// Wake an awake, idle life after this much active time without any
    /// queued work. 0 turns idle wakes off.
    pub idle_wake_seconds: u64,
}
/// Limits for the conversation-memory review task. Omitted values use the
/// main generation profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewLimits {
    pub timeout_ms: Option<u64>,
    pub max_output_tokens: Option<usize>,
}

/// Operator opt-ins for private model output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReasoningConfig {
    /// Keep the encrypted model output of attempts that did not commit.
    pub capture_rejected_decision: bool,
}

impl Default for ReasoningConfig {
    fn default() -> Self {
        Self {
            capture_rejected_decision: true,
        }
    }
}

/// Bounds for the search-intent pass that runs before chat and peer replies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecallPlanningConfig {
    pub enabled: bool,
    pub timeout_ms: u64,
    pub max_output_tokens: usize,
}

impl Default for RecallPlanningConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout_ms: 15000,
            max_output_tokens: 256,
        }
    }
}

/// Presence enables creator-requested research with persisted chat answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BraveSearchConfig {
    #[serde(default = "enabled_research_answers")]
    pub allow_persisted_answers: bool,
    #[serde(default, skip_serializing)]
    pub api_key: Option<ResearchApiKey>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub autonomous: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenAiFetchConfig {
    #[serde(default = "default_fetch_model")]
    pub model: String,
    #[serde(default = "enabled_research_answers")]
    pub allow_persisted_answers: bool,
    #[serde(default, skip_serializing)]
    pub api_key: Option<ResearchApiKey>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub autonomous: BTreeMap<String, Vec<String>>,
}

fn enabled_research_answers() -> bool {
    true
}

fn default_fetch_model() -> String {
    "gpt-5.4".into()
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct ResearchApiKey(String);

impl std::fmt::Debug for ResearchApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

impl ResearchApiKey {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn valid(&self) -> bool {
        !self.0.is_empty() && self.0.len() <= 512 && self.0.bytes().all(|b| b.is_ascii_graphic())
    }
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            brave_search: None,
            openai_fetch: None,
            proactive_creator_chat: Vec::new(),
            embedding: None,
            recall_planning: RecallPlanningConfig::default(),
            conversation_memory_review: ReviewLimits::default(),
            reasoning: ReasoningConfig::default(),
            creator_chat_review: (),
            basalt: None,
            ollama: None,
            local_worker: None,
            context_tokens: 32768,
            max_output_tokens: 1024,
            timeout_ms: 61000,
            max_inference_attempts: 3,
            retry_backoff_ms: 1000,
            max_pending_inputs: 64,
            life_tokens_per_active_hour: 262144,
            host_tokens_per_wall_hour: 524288,
            idle_wake_seconds: 300,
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
    #[error("invalid research API key, model, or autonomous grant")]
    Research,
    #[error("proactive_creator_chat requires up to 32 life UUIDs")]
    ProactiveChat,
    #[error(
        "context_tokens must be between 2 and 1048576; max_output_tokens must be positive and smaller than context_tokens"
    )]
    Tokens,
    #[error(
        "local_worker requires an absolute executable path, model identity, revision and bounded arguments"
    )]
    Worker,
    #[error(
        "basalt requires a unicast socket address, model and revision and cannot coexist with local_worker"
    )]
    Basalt,
    #[error(
        "ollama requires a unicast socket address, model and a 12 to 64 digit hex digest revision and cannot coexist with basalt or local_worker"
    )]
    Ollama,
    #[error("invalid local embedding worker configuration")]
    Embedding,
    #[error("timeout_ms must be between 1 and 300000")]
    Timeout,
    #[error(
        "recall_planning timeout_ms must be between 1 and 300000; max_output_tokens must be positive and smaller than context_tokens"
    )]
    RecallPlanning,
    #[error(
        "conversation_memory_review timeout_ms must be between 1 and 300000; max_output_tokens must be positive and smaller than context_tokens"
    )]
    ReviewLimits,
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
        if self.proactive_creator_chat.len() > 32
            || self
                .proactive_creator_chat
                .iter()
                .any(|id| uuid::Uuid::parse_str(id).is_err())
        {
            return Err(ConfigError::ProactiveChat);
        }
        let valid_grants = |grants: &BTreeMap<String, Vec<String>>,
                            valid_input: fn(&str) -> bool| {
            grants.len() <= 32
                && grants.iter().all(|(id, inputs)| {
                    uuid::Uuid::parse_str(id).is_ok()
                        && inputs.len() <= 8
                        && inputs.iter().all(|input| valid_input(input))
                })
        };
        if self
            .brave_search
            .as_ref()
            .is_some_and(|c| !valid_grants(&c.autonomous, crate::continuity::valid_public_query))
            || self.openai_fetch.as_ref().is_some_and(|c| {
                !valid_grants(&c.autonomous, |input| {
                    crate::openai_fetch::public_url(input).is_some()
                })
            })
        {
            return Err(ConfigError::Research);
        }
        if self
            .brave_search
            .as_ref()
            .and_then(|c| c.api_key.as_ref())
            .is_some_and(|k| !k.valid())
            || self.openai_fetch.as_ref().is_some_and(|c| {
                c.model.trim().is_empty()
                    || c.model.len() > 128
                    || c.model.chars().any(char::is_control)
                    || c.api_key.as_ref().is_some_and(|k| !k.valid())
            })
        {
            return Err(ConfigError::Research);
        }

        if let Some(config) = &self.basalt
            && (self.local_worker.is_some() || !config.valid())
        {
            return Err(ConfigError::Basalt);
        }
        if let Some(config) = &self.ollama
            && (self.local_worker.is_some() || self.basalt.is_some() || !config.valid())
        {
            return Err(ConfigError::Ollama);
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
        let review = &self.conversation_memory_review;
        if review
            .timeout_ms
            .is_some_and(|t| !(1..=300000).contains(&t))
            || review
                .max_output_tokens
                .is_some_and(|n| n == 0 || n >= self.context_tokens)
        {
            return Err(ConfigError::ReviewLimits);
        }
        let planning = &self.recall_planning;
        if !(1..=300000).contains(&planning.timeout_ms)
            || planning.max_output_tokens == 0
            || planning.max_output_tokens >= self.context_tokens
        {
            return Err(ConfigError::RecallPlanning);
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

fn ignore_retired_review<'de, D: serde::Deserializer<'de>>(input: D) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(input).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_planning_table_is_optional_and_bounded() {
        assert_eq!(
            EngineConfig::parse("").unwrap().recall_planning,
            RecallPlanningConfig::default()
        );
        assert!(
            EngineConfig::parse("")
                .unwrap()
                .reasoning
                .capture_rejected_decision
        );
        let no = EngineConfig::parse("[reasoning]\ncapture_rejected_decision=false\n").unwrap();
        assert!(!no.reasoning.capture_rejected_decision);
        let off = EngineConfig::parse("[recall_planning]\nenabled=false\n").unwrap();
        assert!(!off.recall_planning.enabled);
        assert_eq!(off.recall_planning.timeout_ms, 15000);
        for bad in [
            "[recall_planning]\ntimeout_ms=0\n",
            "[recall_planning]\ntimeout_ms=300001\n",
            "[recall_planning]\nmax_output_tokens=0\n",
            "[recall_planning]\nmax_output_tokens=32768\n",
            "[recall_planning]\nunknown=1\n",
            "[conversation_memory_review]\ntimeout_ms=0\n",
            "[conversation_memory_review]\nmax_output_tokens=32768\n",
            "[reasoning]\ncapture_rejected_decision=1\n",
            "[reasoning]\nunknown=true\n",
        ] {
            assert!(EngineConfig::parse(bad).is_err(), "{bad}");
        }
    }
}
