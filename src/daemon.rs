//! Loopback-only M1 HTTP interface. Payloads never enter ordinary logs.
use crate::continuity::{Error, Principal, Store, inference_feedback};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event as SseEvent, KeepAlive},
    },
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{convert::Infallible, net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

type ApiResult = Result<Json<Value>, ApiError>;
pub struct ApiError(Error);
impl From<Error> for ApiError {
    fn from(value: Error) -> Self {
        Self(value)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0 {
            Error::Denied => StatusCode::FORBIDDEN,
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Invalid | Error::Rejected(_) => StatusCode::BAD_REQUEST,
            Error::Conflict | Error::Stale => StatusCode::CONFLICT,
            Error::Overloaded => StatusCode::TOO_MANY_REQUESTS,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({"error": self.0.to_string()}))).into_response()
    }
}
#[derive(Clone)]
pub struct App {
    pub store: Arc<Store>,
    active: Arc<Mutex<Option<(String, i64, CancellationToken)>>>,
    pub shutdown: CancellationToken,
    /// Stop after the current operation. `shutdown` interrupts it.
    drain: CancellationToken,
    delay: Duration,
    pub reading_demo: bool,
    embedding: Option<Arc<crate::embedding::LocalEmbeddingProvider>>,
}
async fn generate_decision(
    provider: &impl crate::inference::Provider,
    request: crate::inference::Request,
    cancel: &CancellationToken,
    recorded: bool,
    capture: bool,
) -> crate::inference::Attempt {
    use crate::inference::InferenceError;
    let timeout = Duration::from_millis(request.profile.timeout_ms);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => (Err(InferenceError::Cancelled), None),
        result = tokio::time::timeout(timeout, async {
            if recorded {
                provider.generate_attempt(request, cancel.clone(), capture).await
            } else {
                (provider.generate(request, cancel.clone()).await.map(|response| (response, None)), None)
            }
        }) => {
            result.unwrap_or((Err(InferenceError::Timeout), None))
        }
    }
}

impl App {
    pub fn new(store: Arc<Store>, delay: Duration) -> Self {
        let embedding = store.embedding_config().map(|config| {
            Arc::new(
                crate::embedding::LocalEmbeddingProvider::new(config)
                    .expect("validated encoder configuration"),
            )
        });
        Self {
            embedding,
            store,
            active: Arc::new(Mutex::new(None)),
            shutdown: CancellationToken::new(),
            drain: CancellationToken::new(),
            delay,
            reading_demo: false,
        }
    }
    pub async fn worker(self) {
        if self.reading_demo {
            let provider = crate::reading_demo::ReadingProvider { delay: self.delay };
            self.worker_with_provider(provider).await;
        } else if let Some(config) = self.store.basalt() {
            if let Ok(provider) = crate::basalt::Basalt::new(config) {
                self.worker_with_provider(provider).await;
            }
        } else if let Some(config) = self.store.ollama() {
            let Ok(provider) = crate::ollama::Ollama::new(config) else {
                return;
            };
            // A missing model or changed digest is a configuration error: never
            // fall back to the fixture or to another model.
            if provider.verify().await.is_err() {
                println!(
                    "replicant-engine: ollama model or digest not found on the server; no inference will run"
                );
                return;
            }
            println!("replicant-engine: ollama model verified");
            self.worker_with_provider(provider).await;
        } else if let Some(config) = self.store.local_worker() {
            // Configuration was validated before opening the store. A failed worker
            // is surfaced through durable inference failures, never a fixture fallback.
            let thinking = config.thinking;
            if let Ok(provider) = crate::local_worker::LocalWorkerProvider::new(config) {
                if thinking {
                    println!(
                        "replicant-engine: private thinking capture enabled for local decisions"
                    );
                }
                println!("replicant-engine: warming the local model");
                let start = tokio::time::Instant::now();
                match provider.warm_up(self.shutdown.child_token()).await {
                    Ok(()) => println!(
                        "replicant-engine: local model ready ({:.1}s)",
                        start.elapsed().as_secs_f64()
                    ),
                    Err(crate::inference::InferenceError::Cancelled) => return,
                    Err(error) => println!(
                        "replicant-engine: local model warmup failed ({error}); inference will retry on demand"
                    ),
                }
                self.worker_loop(&provider, true).await;
                provider.shutdown().await;
            }
        } else {
            let provider = crate::inference::FixtureProvider { delay: self.delay };
            self.worker_with_provider(provider).await;
        }
    }
    pub async fn worker_with_provider(self, provider: impl crate::inference::Provider) {
        self.worker_loop(provider, false).await;
    }

    async fn worker_loop(self, provider: impl crate::inference::Provider, settle_usage: bool) {
        let _shutdown_guard = self.shutdown.clone().drop_guard();
        let index_task = self.embedding.clone().map(|encoder| {
            let store = self.store.clone();
            let shutdown = self.shutdown.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => break,
                        _ = store.refresh_semantic_indexes(encoder.as_ref(), shutdown.child_token()) => {}
                    }
                    tokio::select! {
                        _ = shutdown.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                    }
                }
                encoder.shutdown().await;
            })
        });
        let feed_task = tokio::spawn({
            let store = self.store.clone();
            let stop = self.drain.clone();
            let shutdown = self.shutdown.clone();
            async move {
                loop {
                    for due in store.claim_due_feeds().await.unwrap_or_default() {
                        let result = tokio::select! {
                            biased;
                            _ = shutdown.cancelled() => return,
                            _ = stop.cancelled() => return,
                            result = async {
                                let url = crate::openai_fetch::public_url(&due.url)
                                    .ok_or("invalid_public_url")?;
                                crate::feed::fetch(url).await
                            } => result,
                        };
                        let _ = store.record_feed(&due, result).await;
                    }
                    tokio::select! {
                        _ = shutdown.cancelled() => return,
                        _ = stop.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    }
                }
            }
        });
        let research = self.store.research_clients();
        let mut next_projection = tokio::time::Instant::now();
        let mut next_memory_review = next_projection;
        loop {
            if self.shutdown.is_cancelled() || self.drain.is_cancelled() {
                break;
            }
            if tokio::time::Instant::now() >= next_projection {
                let _ = self.store.process_introductions().await;
                let _ = self.store.process_peer_messages().await;
                let _ = self.store.project_graphs().await;
                next_projection = tokio::time::Instant::now() + Duration::from_secs(1);
            }
            let claim = match self.store.claim().await {
                Ok(None) if tokio::time::Instant::now() >= next_memory_review => {
                    next_memory_review = tokio::time::Instant::now() + Duration::from_secs(2);
                    self.store.claim_conversation_review().await
                }
                result => result,
            };
            match claim {
                Ok(Some(job)) => {
                    let cancel = self.shutdown.child_token();
                    *self.active.lock().await =
                        Some((job.life_id.clone(), job.epoch, cancel.clone()));
                    self.plan_recall(&provider, &job, &cancel, settle_usage)
                        .await;
                    let request = if let Some(encoder) = &self.embedding {
                        self.store
                            .inference_request_with_encoder(&job, encoder.as_ref(), cancel.clone())
                            .await
                    } else {
                        self.store.inference_request(&job).await
                    };
                    if let Ok(mut request) = request {
                        let prompt_type = serde_json::from_str::<Value>(&request.prompt);
                        let memory_review = prompt_type
                            .as_ref()
                            .is_ok_and(|prompt| prompt.get("conversation_memory_review").is_some());
                        let name = if crate::verbose::on() {
                            let task = match &prompt_type {
                                Ok(p) if p.get("creator_chat").is_some() => "creator_chat",
                                Ok(p) if p.get("conversation_memory_review").is_some() => {
                                    "memory_review"
                                }
                                Ok(p) if p.get("sleep_review").is_some() => "sleep_review",
                                _ => "wake",
                            };
                            let name = self.store.life_name(&job.life_id).await;
                            crate::verbose::line(
                                &name,
                                "claim",
                                &format!(
                                    "receipt={} task={task}",
                                    crate::verbose::short(&job.receipt_id)
                                ),
                            );
                            if let Some(body) =
                                self.store.receipt_text(&job.life_id, &job.receipt_id).await
                            {
                                crate::verbose::text("message", &body);
                            }
                            name
                        } else {
                            String::new()
                        };
                        let started = tokio::time::Instant::now();
                        if prompt_type.is_ok_and(|prompt| prompt.get("creator_chat").is_some())
                            && let Ok(Some(plan)) = self.store.plan_chat_compaction(&job).await
                            && let (Ok((summary, _)), _) = generate_decision(
                                &provider,
                                plan.request.clone(),
                                &cancel,
                                false,
                                false,
                            )
                            .await
                            && !cancel.is_cancelled()
                        {
                            if settle_usage {
                                let _ = self
                                    .store
                                    .settle_local_usage(&job, &plan.reservation_id, summary.usage)
                                    .await;
                            }
                            if matches!(
                                self.store
                                    .publish_chat_compaction(&job, &plan, summary)
                                    .await,
                                Ok(true)
                            ) {
                                let compacted = if let Some(encoder) = &self.embedding {
                                    self.store
                                        .inference_request_with_encoder(
                                            &job,
                                            encoder.as_ref(),
                                            cancel.clone(),
                                        )
                                        .await
                                } else {
                                    self.store.inference_request(&job).await
                                };
                                if let Ok(compacted) = compacted {
                                    request = compacted;
                                }
                            }
                        }
                        if self
                            .store
                            .attach_public_research(&job, &mut request, &research, &cancel)
                            .await
                            .is_err()
                        {
                            let _ = self.store.release(&job).await;
                            *self.active.lock().await = None;
                            continue;
                        }
                        // Verbose mode asks for raw output to print it; the store
                        // keeps it only when capture_rejected_decision is on.
                        let capture =
                            self.store.capture_rejected_decision() || crate::verbose::on();
                        let mut reservation = job.reservation_id.clone();
                        let mut retried = false;
                        // One decision can take more than one generation: one more
                        // after a research call, and one more after a malformed
                        // answer. The request keeps the research result.
                        let (result, captured, prompt_shape) = loop {
                            let shape = inference_feedback::prompt_shape(&request);
                            let (result, captured) = generate_decision(
                                &provider,
                                request.clone(),
                                &cancel,
                                !memory_review,
                                capture,
                            )
                            .await;
                            if settle_usage
                                && !cancel.is_cancelled()
                                && let Ok((response, _)) = &result
                            {
                                let _ = self
                                    .store
                                    .settle_local_usage(&job, &reservation, response.usage)
                                    .await;
                            }
                            let result = match result {
                                Ok((response, _))
                                    if matches!(
                                        response.decision.action,
                                        crate::policy::Action::Research { .. }
                                    ) =>
                                {
                                    match self
                                        .store
                                        .run_granted_research(
                                            &job,
                                            &mut request,
                                            &response,
                                            &research,
                                            &cancel,
                                        )
                                        .await
                                    {
                                        Ok(next) => {
                                            reservation = next;
                                            continue;
                                        }
                                        Err(error) => Err(error),
                                    }
                                }
                                result => result,
                            };
                            if let Err(error) = &result
                                && error.is_invalid_decision()
                                && !retried
                                && !memory_review
                                && !cancel.is_cancelled()
                                && let Ok(next) = self
                                    .store
                                    .reserve_decision_retry(&job, error, captured.clone())
                                    .await
                            {
                                crate::verbose::line(
                                    &name,
                                    "retry",
                                    &crate::verbose::describe(error),
                                );
                                if let Some(output) = &captured {
                                    crate::verbose::text("output", output.answer.text());
                                }
                                inference_feedback::ask_again(&mut request, error);
                                reservation = next;
                                retried = true;
                                continue;
                            }
                            break (result, captured, shape);
                        };
                        let elapsed = started.elapsed().as_secs_f64();
                        match &result {
                            Ok((response, _)) => crate::verbose::line(
                                &name,
                                "inference",
                                &format!(
                                    "ok {elapsed:.1}s in={} out={} action={}",
                                    response.usage.input_tokens,
                                    response.usage.output_tokens,
                                    crate::verbose::action_kind(&response.decision)
                                ),
                            ),
                            Err(error) => {
                                crate::verbose::line(
                                    &name,
                                    "failed",
                                    &format!("{elapsed:.1}s {}", crate::verbose::describe(error)),
                                );
                                if let Some(output) = &captured {
                                    crate::verbose::text("output", output.answer.text());
                                }
                            }
                        }
                        match result {
                            Ok((response, reasoning)) => {
                                if cancel.is_cancelled() {
                                    let _ = self.store.release(&job).await;
                                } else {
                                    let output =
                                        inference_feedback::decision_shape(&response.decision);
                                    // Kept before commit so a rejection can store it.
                                    let kept = capture.then(|| crate::inference::RejectedOutput {
                                        answer: crate::inference::capped_output(
                                            &serde_json::to_string(&response.decision)
                                                .unwrap_or_default(),
                                            false,
                                        ),
                                        reasoning: reasoning.clone(),
                                    });
                                    let kind = crate::verbose::action_kind(&response.decision);
                                    let decision_text = if crate::verbose::on() {
                                        serde_json::to_string(&response.decision)
                                            .unwrap_or_default()
                                    } else {
                                        String::new()
                                    };
                                    let finished = self
                                        .store
                                        .finish_recorded_response(&job, response, reasoning)
                                        .await;
                                    if finished.is_ok() {
                                        crate::verbose::line(
                                            &name,
                                            "commit",
                                            &format!("action={kind}"),
                                        );
                                    }
                                    crate::verbose::text("decision", &decision_text);
                                    if let Err(error) = finished {
                                        let rejection = match error {
                                            Error::Rejected(rejection) => Some(rejection),
                                            _ => None,
                                        };
                                        let reason = match error {
                                            Error::Invalid | Error::Rejected(_) => {
                                                "action, evidence or decision fields failed validation"
                                            }
                                            Error::Conflict => "the evidence was already used",
                                            Error::Stale => {
                                                "the claimed input or lifecycle state changed"
                                            }
                                            Error::Denied => "the action was denied",
                                            _ => "the engine could not commit the decision",
                                        };
                                        let error =
                                            crate::inference::InferenceError::RejectedDecision {
                                                reason,
                                                rejection,
                                            };
                                        crate::verbose::line(
                                            &name,
                                            "rejected",
                                            &crate::verbose::describe(&error),
                                        );
                                        let _ = self
                                            .store
                                            .fail_inference_with_details(
                                                &job,
                                                &error,
                                                prompt_shape,
                                                output,
                                                kept,
                                            )
                                            .await;
                                    }
                                }
                            }
                            Err(crate::inference::InferenceError::Cancelled) => {
                                crate::verbose::line(&name, "released", "cancelled");
                                let _ = self.store.release(&job).await;
                            }
                            Err(error) => {
                                let _ = self
                                    .store
                                    .fail_inference_with_details(
                                        &job,
                                        &error,
                                        prompt_shape,
                                        Value::Null,
                                        captured,
                                    )
                                    .await;
                            }
                        }
                    } else {
                        let _ = self.store.release(&job).await;
                    }
                    *self.active.lock().await = None;
                }
                _ => {
                    tokio::select! { _ = self.shutdown.cancelled() => break, _ = tokio::time::sleep(Duration::from_millis(50)) => {} }
                }
            }
        }
        if let Some(task) = index_task {
            let _ = task.await;
        }
        let _ = feed_task.await;
    }
    /// Ask the provider for search intent before the main decision. Every
    /// failure falls back to deterministic recall; the decision proceeds.
    async fn plan_recall(
        &self,
        provider: &impl crate::inference::Provider,
        job: &crate::continuity::Job,
        cancel: &CancellationToken,
        settle_usage: bool,
    ) {
        let capable = provider.capabilities().recall_planning;
        let Ok(Some(call)) = self.store.prepare_recall_planning(job, capable).await else {
            return;
        };
        let started = tokio::time::Instant::now();
        let result = generate_decision(provider, call.request.clone(), cancel, false, false)
            .await
            .0
            .map(|(response, _)| response);
        if settle_usage
            && !cancel.is_cancelled()
            && let Ok(response) = &result
        {
            let _ = self
                .store
                .settle_local_usage(job, &call.reservation_id, response.usage)
                .await;
        }
        if crate::verbose::on() {
            let outcome = match &result {
                Ok(_) => "ok".into(),
                Err(error) => format!("fallback ({})", crate::verbose::describe(error)),
            };
            let name = self.store.life_name(&job.life_id).await;
            crate::verbose::line(
                &name,
                "recall",
                &format!("plan {outcome} {} ms", started.elapsed().as_millis()),
            );
        }
        let _ = self
            .store
            .record_recall_plan(job, &call, result, started.elapsed())
            .await;
    }
    async fn cancel(&self, id: &str, new_epoch: i64) {
        if let Some((life, epoch, token)) = &*self.active.lock().await
            && life == id
            && *epoch < new_epoch
        {
            token.cancel();
        }
    }
}
fn token(headers: &HeaderMap) -> Result<&str, Error> {
    headers
        .get("authorization")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(Error::Denied)
}
async fn principal(app: &App, headers: &HeaderMap) -> Result<Principal, Error> {
    app.store.authenticate(token(headers)?).await
}
fn key(headers: &HeaderMap) -> Result<&str, Error> {
    headers
        .get("idempotency-key")
        .and_then(|s| s.to_str().ok())
        .ok_or(Error::Invalid)
}
fn value<T: serde::Serialize>(value: T) -> ApiResult {
    Ok(Json(serde_json::to_value(value).map_err(Error::from)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    seed: String,
    #[serde(default = "utc")]
    timezone: String,
}
fn utc() -> String {
    "UTC".into()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    body: String,
    file_name: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    cursor: Option<String>,
    #[serde(default)]
    recent: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamQuery {
    life_id: String,
    cursor: Option<String>,
}

pub fn router(app: App) -> Router {
    Router::new()
        .route(
            "/v1/health",
            get(|State(app): State<App>| async move { Json(json!({"status":"ok", "provider": if app.reading_demo {"scripted-reading-demo"} else {app.store.provider_name()}})) }),
        )
        .route("/v1/me", get(me))
        .route("/v1/host/budget", get(host_budget))
        .route("/v1/host/shutdown", post(shut_down))
        .route("/v1/replicants", post(create).get(list))
        .route("/v1/replicants/{id}", get(show).delete(remove))
        .route("/v1/replicants/{id}/pause", post(pause))
        .route("/v1/replicants/{id}/resume", post(resume))
        .route("/v1/replicants/{id}/refresh", post(refresh))
        .route("/v1/replicants/{id}/sleep", post(put_to_sleep))
        .route("/v1/replicants/{id}/tool-requests", get(tool_requests))
        .route("/v1/replicants/{id}/tool-requests/{request}", post(answer_tool_request))
        .route("/v1/replicants/{id}/timeline", get(timeline))
        .route("/v1/replicants/{id}/status", get(inspect_status))
        .route("/v1/replicants/{id}/decisions", get(inspect_decisions))
        .route("/v1/replicants/{id}/library", get(library).merge(
            post(grant_work).layer(DefaultBodyLimit::max(6 * crate::continuity::MAX_WORK_BYTES + 4096))
        ))
        .route("/v1/replicants/{id}/library/{work}", axum::routing::delete(revoke_work))
        .route("/v1/replicants/{id}/memories", get(memories))
        .route("/v1/replicants/{id}/goals", get(goals))
        .route("/v1/replicants/{id}/self", get(self_image))
        .route("/v1/replicants/{id}/contacts", get(contacts))
        .route("/v1/introductions", post(introduce))
        .route("/v1/replicants/{id}/invitations", get(invitations))
        .route("/v1/replicants/{id}/share-permissions", get(share_permissions).post(permit_sharing))
        .route("/v1/replicants/{id}/share-permissions/{permission}", axum::routing::delete(revoke_sharing))
        .route("/v1/replicants/{id}/contact-mute", post(contact_mute))
        .route("/v1/replicants/{id}/contact-boundary", post(contact_boundary))
        .route("/v1/replicants/{id}/graph", get(graph))
        .route("/v1/operator/replicants/{id}/graph/rebuild", post(rebuild_graph))
        .route("/v1/replicants/{id}/drafts", get(drafts))
        .route("/v1/replicants/{id}/drafts/{draft}", get(draft_revisions))
        .route("/v1/replicants/{id}/search", post(search_memories))
        .route("/v1/threads/{id}/messages", get(timeline).merge(
            post(deliver).layer(DefaultBodyLimit::max(6 * crate::continuity::MAX_WORK_BYTES + 4096))
        ))
        .route("/v1/events", get(stream))
        .route(
            "/v1/operator/replicants/{id}/decisions/{decision}/reasoning",
            get(reasoning).delete(delete_reasoning),
        )
        .route(
            "/v1/operator/replicants/{id}/decisions/{decision}/attempts/{attempt}",
            get(attempt).delete(delete_attempt),
        )
        .layer(DefaultBodyLimit::max(96 * 1024))
        .layer(axum::middleware::from_fn_with_state(app.clone(), refuse_while_draining))
        .with_state(app)
}
async fn create(State(app): State<App>, headers: HeaderMap, Json(body): Json<Create>) -> ApiResult {
    let p = principal(&app, &headers).await?;
    value(
        app.store
            .create(&p, key(&headers)?, &body.seed, &body.timezone)
            .await?,
    )
}
async fn list(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    value(app.store.list(&principal(&app, &headers).await?).await?)
}
async fn show(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .get(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn change(app: App, headers: HeaderMap, id: String, target: &str) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let life = app
        .store
        .transition(&p, &id, key(&headers)?, target)
        .await?;
    // The SQLite commit is the fence. Cancellation is only a resource optimization.
    app.cancel(&id, life.epoch).await;
    value(life)
}
async fn pause(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    empty_control(&body)?;
    change(app, headers, id, "paused").await
}
async fn resume(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    empty_control(&body)?;
    change(app, headers, id, "running").await
}
async fn refresh(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    empty_control(&body)?;
    let p = principal(&app, &headers).await?;
    let life = app.store.refresh(&p, &id, key(&headers)?).await?;
    app.cancel(&id, life.epoch).await;
    value(life)
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SleepRequest {
    duration_seconds: Option<u64>,
}
async fn put_to_sleep(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    let request: SleepRequest = if body.is_empty() {
        SleepRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| Error::Invalid)?
    };
    let p = principal(&app, &headers).await?;
    let life = app
        .store
        .put_to_sleep(&p, &id, key(&headers)?, request.duration_seconds)
        .await?;
    app.cancel(&id, life.epoch).await;
    value(life)
}
async fn tool_requests(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    value(
        app.store
            .inspect_tool_requests(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolAnswer {
    approved: bool,
    #[serde(default)]
    answer: String,
}
async fn answer_tool_request(
    State(app): State<App>,
    Path((id, request)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<ToolAnswer>,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    value(
        app.store
            .answer_tool_request(
                &p,
                &id,
                key(&headers)?,
                &request,
                body.approved,
                &body.answer,
            )
            .await?,
    )
}
async fn remove(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult {
    empty_control(&body)?;
    change(app, headers, id, "removed").await
}
async fn deliver(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Message>,
) -> Result<impl IntoResponse, ApiError> {
    let p = principal(&app, &headers).await?;
    let key = key(&headers)?;
    let receipt = if let Some(name) = body.file_name {
        app.store
            .deliver_file(&p, &id, key, &name, &body.body)
            .await?
    } else {
        app.store.deliver(&p, &id, key, &body.body).await?
    };
    Ok((StatusCode::ACCEPTED, Json(receipt)))
}
async fn timeline(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let after = app.store.decode_cursor(&p, &id, page.cursor.as_deref())?;
    let events = app
        .store
        .events_page(&p, &id, after, page.recent && page.cursor.is_none())
        .await?;
    let next = events.last().map_or(after, |e| e.sequence);
    value(json!({"items": events, "next_cursor": app.store.encode_cursor(&p, &id, next)?}))
}
/// Finish the current operation, start no other, then stop the daemon.
async fn shut_down(State(app): State<App>, headers: HeaderMap, body: Bytes) -> ApiResult {
    empty_control(&body)?;
    let p = principal(&app, &headers).await?;
    if p.role != crate::continuity::Role::Operator || p.life_scope != "*" {
        return Err(Error::Denied.into());
    }
    if !app.drain.is_cancelled() {
        println!("replicant-engine: shutting down after the current operation");
    }
    app.drain.cancel();
    let active = app
        .active
        .lock()
        .await
        .as_ref()
        .map(|(life, ..)| life.clone());
    value(json!({"status":"shutting_down", "active_life_id":active}))
}
/// A change could wake a life. Reads stay available, and so does pause, which
/// can stop the operation that the shutdown waits for.
async fn refuse_while_draining(
    State(app): State<App>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = request.uri().path();
    if app.drain.is_cancelled()
        && request.method() != axum::http::Method::GET
        && path != "/v1/host/shutdown"
        && !path.ends_with("/pause")
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"the daemon is shutting down"})),
        )
            .into_response();
    }
    next.run(request).await
}
async fn host_budget(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .inspect_host_budget(&principal(&app, &headers).await?)
            .await?,
    )
}
async fn inspect_status(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    value(
        app.store
            .inspect_status(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn inspect_decisions(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(page): Query<Page>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let after = app.store.decode_cursor(&p, &id, page.cursor.as_deref())?;
    let items = app.store.inspect_decisions(&p, &id, after).await?;
    let next = items
        .last()
        .and_then(|item| item["sequence"].as_i64())
        .unwrap_or(after);
    value(json!({"items": items, "next_cursor": app.store.encode_cursor(&p, &id, next)?}))
}
async fn reasoning(
    State(app): State<App>,
    Path((id, decision)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    value(
        app.store
            .read_reasoning(&principal(&app, &headers).await?, &id, &decision)
            .await?,
    )
}
async fn attempt(
    State(app): State<App>,
    Path((id, decision, attempt)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    value(app.store.read_attempt(&p, &id, &decision, &attempt).await?)
}
async fn delete_attempt(
    State(app): State<App>,
    Path((id, decision, attempt)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    value(
        app.store
            .delete_attempt(&p, &id, &decision, &attempt, key(&headers)?)
            .await?,
    )
}
async fn stream(
    State(app): State<App>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, ApiError> {
    let bearer = token(&headers)?.to_owned();
    let p = principal(&app, &headers).await?;
    app.store.get(&p, &query.life_id).await?;
    let supplied = headers
        .get("last-event-id")
        .map(|s| s.to_str().map_err(|_| Error::Invalid))
        .transpose()?
        .or(query.cursor.as_deref());
    let mut cursor = app.store.decode_cursor(&p, &query.life_id, supplied)?;
    let events = async_stream::stream! {
        loop {
            // Re-resolve credentials on every bounded page, including reconnects.
            let Ok(current) = app.store.authenticate(&bearer).await else { break; };
            let Ok(rows) = app.store.events(&current, &query.life_id, cursor).await else { break; };
            for row in rows {
                cursor = row.sequence;
                let Ok(id) = app.store.encode_cursor(&current, &query.life_id, cursor) else { break; };
                yield Ok::<_, Infallible>(SseEvent::default().id(id).event("journal").data(serde_json::to_string(&row).expect("typed event")));
            }
            tokio::select! { _ = app.shutdown.cancelled() => break, _ = tokio::time::sleep(Duration::from_millis(250)) => {} }
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}
pub async fn serve(
    store: Arc<Store>,
    address: SocketAddr,
    delay: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    if !address.ip().is_loopback() {
        return Err("daemon must bind to loopback".into());
    }
    let listener = tokio::net::TcpListener::bind(address).await?;
    let app = App::new(store.clone(), delay);
    let stop = app.shutdown.clone();
    let worker = tokio::spawn({
        let (app, stop) = (app.clone(), stop.clone());
        async move {
            let drain = app.drain.clone();
            app.worker().await;
            // A worker that could not start leaves the API up until a stop.
            tokio::select! { _ = drain.cancelled() => stop.cancel(), _ = stop.cancelled() => {} }
        }
    });
    println!(
        "replicant-engine listening on {} ({})",
        listener.local_addr()?,
        store.provider_name()
    );
    let tools = store.configured_web_tools();
    println!(
        "replicant-engine: web tools {}",
        if tools.is_empty() {
            "disabled".into()
        } else {
            tools.join(", ")
        }
    );
    let signal_stop = stop.clone();
    let result = axum::serve(listener, router(app))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => signal_stop.cancel(),
                _ = signal_stop.cancelled() => {}
            }
        })
        .await;
    stop.cancel();
    worker.await?;
    store.close().await;
    result?;
    println!("replicant-engine: stopped");
    Ok(())
}

async fn me(State(app): State<App>, headers: HeaderMap) -> ApiResult {
    value(principal(&app, &headers).await?)
}
async fn delete_reasoning(
    State(app): State<App>,
    Path((id, decision)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    value(
        app.store
            .delete_reasoning(&p, &id, &decision, key(&headers)?)
            .await?,
    )
}

fn empty_control(body: &[u8]) -> Result<(), Error> {
    if body.is_empty() {
        return Ok(());
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| Error::Invalid)?;
    if value.is_null() || value.as_object().is_some_and(|o| o.is_empty()) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

async fn library(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .inspect_library(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn memories(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .inspect_memories(&principal(&app, &headers).await?, &id, None)
            .await?,
    )
}
async fn drafts(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    Ok(Json(
        app.store
            .inspect_drafts(&principal(&app, &headers).await?, &id, None)
            .await?,
    ))
}
async fn draft_revisions(
    State(app): State<App>,
    Path((id, draft)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    Ok(Json(
        app.store
            .inspect_drafts(&principal(&app, &headers).await?, &id, Some(&draft))
            .await?,
    ))
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphQuery {
    node: Option<String>,
    at: Option<i64>,
}
async fn graph(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<GraphQuery>,
    headers: HeaderMap,
) -> ApiResult {
    Ok(Json(
        app.store
            .inspect_graph(
                &principal(&app, &headers).await?,
                &id,
                query.node.as_deref(),
                query.at,
            )
            .await?,
    ))
}
async fn rebuild_graph(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    Ok(Json(
        app.store
            .rebuild_graph(&principal(&app, &headers).await?, &id)
            .await?,
    ))
}
async fn self_image(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    Ok(Json(
        app.store
            .inspect_self_image(&principal(&app, &headers).await?, &id)
            .await?,
    ))
}
async fn goals(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .inspect_goals(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn grant_work(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(work): Json<crate::continuity::WorkInput>,
) -> ApiResult {
    value(
        app.store
            .grant_work(
                &principal(&app, &headers).await?,
                &id,
                key(&headers)?,
                &work,
            )
            .await?,
    )
}
async fn revoke_work(
    State(app): State<App>,
    Path((id, work)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let result = app
        .store
        .revoke_work(&p, &id, key(&headers)?, &work)
        .await?;
    let life = app.store.get(&p, &id).await?;
    app.cancel(&id, life.epoch).await;
    value(result)
}
async fn search_memories(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<crate::continuity::SearchOptions>,
) -> ApiResult {
    let principal = principal(&app, &headers).await?;
    if let Some(encoder) = &app.embedding {
        value(
            app.store
                .search_memories_with_options(
                    &principal,
                    &id,
                    &body,
                    encoder.as_ref(),
                    app.shutdown.child_token(),
                )
                .await?,
        )
    } else {
        value(
            app.store
                .search_lexical_memories(&principal, &id, &body)
                .await?,
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContactBoundaryRequest {
    blocked: bool,
}
async fn contacts(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> ApiResult {
    value(
        app.store
            .inspect_contacts(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn contact_boundary(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ContactBoundaryRequest>,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let result = app
        .store
        .set_contact_boundary(&p, &id, key(&headers)?, body.blocked)
        .await?;
    if let Ok(life) = app.store.get(&p, &id).await {
        app.cancel(&id, life.epoch).await;
    }
    value(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContactMuteRequest {
    muted: bool,
}
async fn contact_mute(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ContactMuteRequest>,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let result = app
        .store
        .set_contact_mute(&p, &id, key(&headers)?, body.muted)
        .await?;
    if let Ok(life) = app.store.get(&p, &id).await {
        app.cancel(&id, life.epoch).await;
    }
    value(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IntroductionRequest {
    left: String,
    right: String,
    note: String,
}
async fn introduce(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<IntroductionRequest>,
) -> ApiResult {
    value(
        app.store
            .introduce(
                &principal(&app, &headers).await?,
                &body.left,
                &body.right,
                key(&headers)?,
                &body.note,
            )
            .await?,
    )
}
async fn invitations(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    value(
        app.store
            .inspect_invitations(&principal(&app, &headers).await?, &id)
            .await?,
    )
}

async fn share_permissions(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult {
    value(
        app.store
            .inspect_share_permissions(&principal(&app, &headers).await?, &id)
            .await?,
    )
}
async fn permit_sharing(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<crate::continuity::SharePermissionInput>,
) -> ApiResult {
    value(
        app.store
            .permit_sharing(
                &principal(&app, &headers).await?,
                &id,
                key(&headers)?,
                &body,
            )
            .await?,
    )
}
async fn revoke_sharing(
    State(app): State<App>,
    Path((id, permission)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult {
    let p = principal(&app, &headers).await?;
    let result = app
        .store
        .revoke_sharing(&p, &id, key(&headers)?, &permission)
        .await?;
    let life = app.store.get(&p, &id).await?;
    app.cancel(&id, life.epoch).await;
    value(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::continuity::Role;
    use crate::inference::{
        Capabilities, Decision, InferenceError, Provider, Request, Response as Reply, Usage,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Answers planning, compaction and decision prompts. Planner calls can
    /// be slow and ignore cancellation, as an unresponsive provider would.
    #[derive(Clone, Default)]
    struct Recorder {
        planner_delay: Duration,
        planner: Arc<AtomicUsize>,
        compaction: Arc<AtomicUsize>,
        decisions: Arc<AtomicUsize>,
    }
    impl Provider for Recorder {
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
        async fn generate(
            &self,
            request: Request,
            _: CancellationToken,
        ) -> Result<Reply, InferenceError> {
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let decision = if prompt.get("recall_planning").is_some() {
                self.planner.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(self.planner_delay).await;
                json!({"recall_plan":{"needed":true,"queries":[{"text":"lantern","sources":["reading"]}],"entities":[],"time_scope":"any"},"action":{"kind":"wait"},"note":"","next_wake_seconds":null})
            } else if prompt.get("older_messages").is_some() {
                self.compaction.fetch_add(1, Ordering::SeqCst);
                json!({"action":{"kind":"create","title":"Conversation summary","body":"Earlier turns.","inspirations":[]},"note":"","next_wake_seconds":null})
            } else {
                self.decisions.fetch_add(1, Ordering::SeqCst);
                json!({"action":{"kind":"wait"},"note":"","next_wake_seconds":null})
            };
            let decision: Decision = serde_json::from_value(decision).unwrap();
            Ok(Reply {
                life_id: request.life_id,
                epoch: request.epoch,
                decision,
                usage: Usage {
                    input_tokens: 64,
                    output_tokens: 16,
                },
            })
        }
    }

    async fn store(
        root: &std::path::Path,
    ) -> (Arc<Store>, Arc<crate::clock::TestClock>, Principal, String) {
        std::fs::write(
            root.join("engine.toml"),
            "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n[basalt]\naddress=\"127.0.0.1:18080\"\nmodel=\"fixture\"\nrevision=\"fixture-v1\"\n",
        )
        .unwrap();
        let clock = Arc::new(crate::clock::TestClock::default());
        let store = Store::with_clock(root, clock.clone()).await.unwrap();
        let owner = Principal {
            actor_id: "creator".into(),
            display_name: "Creator".into(),
            role: Role::Operator,
            life_scope: "*".into(),
        };
        let id = store
            .create(
                &owner,
                "create",
                include_str!("../examples/mara.toml"),
                "UTC",
            )
            .await
            .unwrap()
            .id;
        (store, clock, owner, id)
    }

    async fn until(mut done: impl AsyncFnMut() -> bool) -> bool {
        for _ in 0..200 {
            if done().await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn pause_cancels_a_slow_planner_without_waiting_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _clock, owner, id) = store(dir.path()).await;
        let provider = Recorder {
            planner_delay: Duration::from_secs(60),
            ..Default::default()
        };
        let app = App::new(store.clone(), Duration::ZERO);
        let worker = tokio::spawn(app.clone().worker_with_provider(provider.clone()));
        store
            .deliver(&owner, &id, "slow", "What about the lantern?")
            .await
            .unwrap();
        assert!(until(async || provider.planner.load(Ordering::SeqCst) == 1).await);
        let paused = tokio::time::Instant::now();
        store
            .transition(&owner, &id, "pause", "paused")
            .await
            .unwrap();
        let life = store.get(&owner, &id).await.unwrap();
        app.cancel(&id, life.epoch).await;
        assert!(until(async || app.active.lock().await.is_none()).await);
        assert!(paused.elapsed() < Duration::from_secs(2));
        assert_eq!(provider.decisions.load(Ordering::SeqCst), 0);
        app.shutdown.cancel();
        worker.await.unwrap();
        store.close().await;
    }

    #[tokio::test]
    async fn the_worker_plans_once_even_when_compaction_rebuilds_the_request() {
        let dir = tempfile::tempdir().unwrap();
        let (store, clock, owner, id) = store(dir.path()).await;
        for index in 0..18 {
            store
                .deliver(
                    &owner,
                    &id,
                    &format!("turn-{index}"),
                    &format!("Message {index}"),
                )
                .await
                .unwrap();
            let job = store.claim().await.unwrap().unwrap();
            let mut decision = crate::inference::fixture_decision("creator");
            decision.action = crate::policy::Action::Wait {};
            store
                .finish_response(
                    &job,
                    Reply {
                        life_id: job.life_id.clone(),
                        epoch: job.epoch as u64,
                        decision,
                        usage: Usage {
                            input_tokens: 64,
                            output_tokens: 16,
                        },
                    },
                )
                .await
                .unwrap();
        }
        clock.advance(Duration::from_secs(21 * 60));
        let provider = Recorder::default();
        let app = App::new(store.clone(), Duration::ZERO);
        let worker = tokio::spawn(app.clone().worker_with_provider(provider.clone()));
        store
            .deliver(&owner, &id, "current", "What about the lantern?")
            .await
            .unwrap();
        // Later conversation-memory reviews also reach the decision branch.
        assert!(until(async || provider.decisions.load(Ordering::SeqCst) >= 1).await);
        app.shutdown.cancel();
        worker.await.unwrap();
        assert_eq!(provider.planner.load(Ordering::SeqCst), 1);
        assert_eq!(provider.compaction.load(Ordering::SeqCst), 1);
        let events = store.events(&owner, &id, 0).await.unwrap();
        let planning: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "recall_planning")
            .collect();
        assert_eq!(planning.len(), 1);
        assert_eq!(planning[0].payload["status"], "planned");
        store.close().await;
    }
}
