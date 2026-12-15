//! Separately configured local retrieval encoder. No SQL, effects or prompt logs.
use crate::{inference::InferenceError, local_worker::WorkerLaunch, private_worker::JsonWorker};
use serde::{Deserialize, Serialize};
use std::{future::Future, path::PathBuf, time::Duration};
use tokio_util::sync::CancellationToken;
pub const MODE_VERSION: &str = "qwen3-last-token-v1";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EncoderProfile {
    pub encoder_id: String,
    pub revision: String,
    pub dimension: usize,
    pub mode_version: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EmbeddingConfig {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub encoder_id: String,
    pub revision: String,
    pub dimension: usize,
    pub timeout_ms: u64,
}
impl EmbeddingConfig {
    fn launch(&self) -> WorkerLaunch {
        WorkerLaunch {
            executable: self.executable.clone(),
            arguments: self.arguments.clone(),
            model: self.encoder_id.clone(),
            revision: self.revision.clone(),
            thinking: false,
        }
    }
    pub fn validate(&self) -> Result<(), InferenceError> {
        self.launch().validate()?;
        if !(1..=4096).contains(&self.dimension) || !(1..=300000).contains(&self.timeout_ms) {
            return Err(InferenceError::InvalidRequest);
        }
        Ok(())
    }
    pub fn profile(&self) -> EncoderProfile {
        EncoderProfile {
            encoder_id: self.encoder_id.clone(),
            revision: self.revision.clone(),
            dimension: self.dimension,
            mode_version: MODE_VERSION.into(),
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Document,
    Query,
}
pub struct EmbeddingRequest {
    pub life_id: String,
    pub generation: String,
    pub mode: Mode,
    pub texts: Vec<String>,
}
pub trait Encoder: Send + Sync {
    fn profile(&self) -> EncoderProfile;
    fn embed(
        &self,
        request: EmbeddingRequest,
        cancel: CancellationToken,
    ) -> impl Future<Output = Result<Vec<Vec<f32>>, InferenceError>> + Send;
}
pub fn validate_vectors(
    vectors: &[Vec<f32>],
    count: usize,
    dimension: usize,
) -> Result<(), InferenceError> {
    if vectors.len() != count
        || vectors.iter().any(|v| {
            v.len() != dimension
                || v.iter().any(|x| !x.is_finite())
                || (v.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() - 1.0).abs() > 0.001
        })
    {
        return Err(InferenceError::InvalidDecision);
    }
    Ok(())
}
#[derive(Serialize)]
struct WireRequest<'a> {
    protocol: u8,
    request_id: &'a str,
    life_id: &'a str,
    generation: &'a str,
    encoder_id: &'a str,
    revision: &'a str,
    mode: Mode,
    mode_version: &'a str,
    texts: &'a [String],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireResponse {
    protocol: u8,
    request_id: String,
    life_id: String,
    generation: String,
    encoder_id: String,
    revision: String,
    mode: Mode,
    mode_version: String,
    dimension: usize,
    vectors: Vec<Vec<f32>>,
    token_counts: Vec<usize>,
}
pub struct LocalEmbeddingProvider {
    config: EmbeddingConfig,
    worker: JsonWorker,
}
impl LocalEmbeddingProvider {
    pub fn new(config: EmbeddingConfig) -> Result<Self, InferenceError> {
        config.validate()?;
        Ok(Self {
            worker: JsonWorker::new(config.launch()),
            config,
        })
    }
    pub async fn shutdown(&self) {
        self.worker.shutdown().await;
    }
}
impl Encoder for LocalEmbeddingProvider {
    fn profile(&self) -> EncoderProfile {
        self.config.profile()
    }
    async fn embed(
        &self,
        request: EmbeddingRequest,
        cancel: CancellationToken,
    ) -> Result<Vec<Vec<f32>>, InferenceError> {
        if request.life_id.is_empty()
            || request.life_id.len() > 128
            || request.generation.is_empty()
            || request.generation.len() > 128
            || !(1..=16).contains(&request.texts.len())
            || request
                .texts
                .iter()
                .any(|t| t.trim().is_empty() || t.len() > 2048)
        {
            return Err(InferenceError::InvalidRequest);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut bytes = serde_json::to_vec(&WireRequest {
            protocol: 1,
            request_id: &id,
            life_id: &request.life_id,
            generation: &request.generation,
            encoder_id: &self.config.encoder_id,
            revision: &self.config.revision,
            mode: request.mode,
            mode_version: MODE_VERSION,
            texts: &request.texts,
        })
        .map_err(|_| InferenceError::InvalidRequest)?;
        if bytes.len() >= 65536 {
            return Err(InferenceError::Budget);
        }
        bytes.push(b'\n');
        let exchange = self.worker.exchange(bytes, 1_048_576, |bytes| {
            let r: WireResponse =
                serde_json::from_slice(bytes).map_err(|_| InferenceError::InvalidDecision)?;
            if r.protocol != 1
                || r.request_id != id
                || r.life_id != request.life_id
                || r.generation != request.generation
                || r.encoder_id != self.config.encoder_id
                || r.revision != self.config.revision
                || r.dimension != self.config.dimension
                || r.mode != request.mode
                || r.mode_version != MODE_VERSION
                || r.token_counts.len() != request.texts.len()
                || r.token_counts.iter().any(|n| !(1..=1024).contains(n))
            {
                return Err(InferenceError::InvalidDecision);
            }
            validate_vectors(&r.vectors, request.texts.len(), self.config.dimension)?;
            Ok(r.vectors)
        });
        tokio::select! {biased;
            _=cancel.cancelled()=>Err(InferenceError::Cancelled),
            result=tokio::time::timeout(Duration::from_millis(self.config.timeout_ms),exchange)=>result.unwrap_or(Err(InferenceError::Timeout))
        }
    }
}
