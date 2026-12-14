//! Opt-in operational measurements. Records contain no prompts or provider text.
use crate::inference::{Capabilities, InferenceError, Provider, Request, Response};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Attempt {
    pub number: usize,
    pub life: usize,
    pub queue_ms: f64,
    pub generation_ms: f64,
    pub outcome: String,
    pub action: Option<String>,
    pub input_tokens: Option<usize>,
    pub output_tokens: Option<usize>,
    pub foreign_prompt_canary: bool,
    pub foreign_response_canary: bool,
}
struct State {
    file: File,
    count: usize,
    attempts: Vec<Attempt>,
    failed: bool,
}
pub struct Measurements {
    state: Mutex<State>,
}
impl Measurements {
    pub fn create(path: &Path) -> std::io::Result<Arc<Self>> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Ok(Arc::new(Self {
            state: Mutex::new(State {
                file,
                count: 0,
                attempts: Vec::new(),
                failed: false,
            }),
        }))
    }
    pub fn snapshot(&self) -> (Vec<Attempt>, bool) {
        let state = self.state.lock().expect("measurement lock");
        (state.attempts.clone(), state.failed)
    }
    fn start(self: &Arc<Self>, life: usize, queue_ms: f64) -> Result<Span, InferenceError> {
        if !queue_ms.is_finite() || queue_ms < 0.0 {
            return Err(InferenceError::InvalidRequest);
        }
        let mut state = self.state.lock().expect("measurement lock");
        if state.failed || state.count >= 100000 {
            return Err(InferenceError::Budget);
        }
        state.count += 1;
        let number = state.count;
        let entry =
            serde_json::json!({"event":"started","number":number,"life":life,"queue_ms":queue_ms});
        if writeln!(state.file, "{entry}")
            .and_then(|_| state.file.sync_data())
            .is_err()
        {
            state.failed = true;
            return Err(InferenceError::Unavailable);
        }
        Ok(Span {
            measurements: self.clone(),
            attempt: Some(Attempt {
                number,
                life,
                queue_ms,
                generation_ms: 0.0,
                outcome: "interrupted".into(),
                action: None,
                input_tokens: None,
                output_tokens: None,
                foreign_prompt_canary: false,
                foreign_response_canary: false,
            }),
            started: Instant::now(),
        })
    }
}
struct Span {
    measurements: Arc<Measurements>,
    attempt: Option<Attempt>,
    started: Instant,
}
impl Span {
    fn finish(mut self, result: &Result<Response, InferenceError>) {
        let attempt = self.attempt.as_mut().expect("measurement span");
        match result {
            Ok(response) => {
                attempt.outcome = "returned".into();
                attempt.action = serde_json::to_value(response.decision.action.kind())
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned));
                attempt.input_tokens = Some(response.usage.input_tokens);
                attempt.output_tokens = Some(response.usage.output_tokens);
            }
            Err(error) => {
                attempt.outcome = match error {
                    InferenceError::Cancelled => "cancelled",
                    InferenceError::Timeout => "timeout",
                    InferenceError::Budget => "budget",
                    InferenceError::Unavailable => "unavailable",
                    _ => "invalid",
                }
                .into();
            }
        }
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        let Some(mut attempt) = self.attempt.take() else {
            return;
        };
        attempt.generation_ms = self.started.elapsed().as_secs_f64() * 1000.0;
        let mut state = self.measurements.state.lock().expect("measurement lock");
        let entry = serde_json::json!({"event":"finished","attempt":attempt});
        if writeln!(state.file, "{entry}")
            .and_then(|_| state.file.sync_data())
            .is_err()
        {
            state.failed = true;
        }
        state.attempts.push(attempt);
    }
}
/// Wraps the real daemon provider; SQL is read-only and closed before generation.
pub struct MeasuredProvider<P> {
    pub provider: P,
    pub root: PathBuf,
    pub lives: BTreeMap<String, usize>,
    pub measurements: Arc<Measurements>,
    pub canaries: BTreeMap<String, String>,
}
impl<P: Provider> Provider for MeasuredProvider<P> {
    fn capabilities(&self) -> Capabilities {
        self.provider.capabilities()
    }
    fn count_tokens(&self, text: &str) -> usize {
        self.provider.count_tokens(text)
    }
    async fn generate(
        &self,
        request: Request,
        cancel: CancellationToken,
    ) -> Result<Response, InferenceError> {
        let life = *self
            .lives
            .get(&request.life_id)
            .ok_or(InferenceError::InvalidRequest)?;
        uuid::Uuid::parse_str(&request.life_id).map_err(|_| InferenceError::InvalidRequest)?;
        let path = self
            .root
            .join("lives")
            .join(&request.life_id)
            .join("life.sqlite");
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(path)
            .read_only(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(|_| InferenceError::Unavailable)?;
        let rows:Result<Vec<f64>,_>=sqlx::query_scalar("SELECT MAX(0.0, (julianday('now')-julianday(created_at))*86400000.0) FROM inbox WHERE job_status='processing' AND claim_epoch=?").bind(request.epoch as i64).fetch_all(&pool).await;
        pool.close().await;
        let rows = rows.map_err(|_| InferenceError::Unavailable)?;
        if rows.len() != 1 {
            return Err(InferenceError::InvalidRequest);
        }
        let mut span = self.measurements.start(life, rows[0])?;
        let foreign: Vec<_> = self
            .canaries
            .iter()
            .filter(|(id, _)| *id != &request.life_id)
            .map(|(_, s)| s)
            .collect();
        let prompt_leak = foreign.iter().any(|s| request.prompt.contains(s.as_str()));
        span.attempt.as_mut().expect("span").foreign_prompt_canary = prompt_leak;
        let mut result = if prompt_leak {
            Err(InferenceError::InvalidRequest)
        } else {
            self.provider.generate(request, cancel).await
        };
        if let Ok(response) = &result {
            let text = serde_json::to_string(&response.decision)
                .map_err(|_| InferenceError::InvalidDecision)?;
            let leaked = foreign.iter().any(|s| text.contains(s.as_str()));
            span.attempt.as_mut().expect("span").foreign_response_canary = leaked;
            if leaked {
                result = Err(InferenceError::InvalidDecision);
            }
        }
        span.finish(&result);
        result
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Distribution {
    pub count: usize,
    pub median: Option<f64>,
    pub p95: Option<f64>,
    pub maximum: Option<f64>,
}
pub fn distribution(values: impl IntoIterator<Item = f64>) -> Result<Distribution, &'static str> {
    let mut values: Vec<_> = values.into_iter().collect();
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err("invalid measurement");
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        return Ok(Distribution {
            count: 0,
            median: None,
            p95: None,
            maximum: None,
        });
    }
    let median = if n.is_multiple_of(2) {
        values[n / 2 - 1] / 2.0 + values[n / 2] / 2.0
    } else {
        values[n / 2]
    };
    Ok(Distribution {
        count: n,
        median: Some(median),
        p95: Some(values[(n * 95).div_ceil(100) - 1]),
        maximum: values.last().copied(),
    })
}
/// ps output contains only PID, PPID and RSS. No command lines are collected.
pub fn process_tree_rss_kib(text: &str, root: u32) -> Option<u64> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let pid = fields.next()?.parse::<u32>().ok()?;
        let parent = fields.next()?.parse::<u32>().ok()?;
        let rss = fields.next()?.parse::<u64>().ok()?;
        if fields.next().is_some() {
            return None;
        }
        rows.push((pid, parent, rss));
    }
    if !rows.iter().any(|(pid, _, _)| *pid == root) {
        return None;
    }
    let mut included = BTreeSet::from([root]);
    loop {
        let before = included.len();
        for (pid, parent, _) in &rows {
            if included.contains(parent) {
                included.insert(*pid);
            }
        }
        if included.len() == before {
            break;
        }
    }
    rows.into_iter()
        .filter(|(pid, _, _)| included.contains(pid))
        .try_fold(0_u64, |sum, (_, _, rss)| sum.checked_add(rss))
}
pub fn storage_bytes(root: &Path) -> std::io::Result<u64> {
    let mut total = 0_u64;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let metadata = entry.path().symlink_metadata()?;
        let bytes = if metadata.is_dir() {
            storage_bytes(&entry.path())?
        } else if metadata.is_file() {
            metadata.len()
        } else {
            0
        };
        total = total
            .checked_add(bytes)
            .ok_or(std::io::Error::other("storage size overflow"))?;
    }
    Ok(total)
}

/// Read durable workload evidence without returning authored content or event payloads.
pub async fn writing_counts(path: &Path) -> Result<serde_json::Value, sqlx::Error> {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(path)
                .read_only(true),
        )
        .await?;
    // One SELECT gives all counters the same SQLite read snapshot.
    let result: Result<(i64, i64, i64, i64), _> = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM drafts),
                (SELECT COUNT(*) FROM draft_revisions),
                (SELECT COUNT(*) FROM decisions d JOIN wake_inputs w ON w.receipt_id=d.decision_id
                 WHERE EXISTS (SELECT 1 FROM draft_revisions r WHERE r.decision_id=w.cause_id)),
                (SELECT COUNT(*) FROM decisions d JOIN wake_inputs w ON w.receipt_id=d.decision_id
                 WHERE json_extract(d.decision, '$.action.kind')='wait'
                 AND EXISTS (SELECT 1 FROM draft_revisions r WHERE r.decision_id=w.cause_id))",
    )
    .fetch_one(&pool)
    .await;
    pool.close().await;
    let (drafts, revisions, observations, waits) = result?;
    Ok(serde_json::json!({"drafts":drafts,"revisions":revisions,
        "completion_decisions":observations,"completion_wait_decisions":waits}))
}
