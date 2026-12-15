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
            Error::Invalid => StatusCode::BAD_REQUEST,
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
    delay: Duration,
    pub reading_demo: bool,
    embedding: Option<Arc<crate::embedding::LocalEmbeddingProvider>>,
}
async fn generate_decision(
    provider: &impl crate::inference::Provider,
    request: crate::inference::Request,
    cancel: &CancellationToken,
    recorded: bool,
) -> Result<
    (
        crate::inference::Response,
        Option<crate::inference::ReasoningSegment>,
    ),
    crate::inference::InferenceError,
> {
    use crate::inference::InferenceError;
    let timeout = Duration::from_millis(request.profile.timeout_ms);
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(InferenceError::Cancelled),
        result = tokio::time::timeout(timeout, async {
            if recorded {
                provider.generate_recorded(request, cancel.clone()).await
            } else {
                provider.generate(request, cancel.clone()).await.map(|response| (response, None))
            }
        }) => {
            result.unwrap_or(Err(InferenceError::Timeout))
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
        let research = self.store.research_clients();
        let mut next_projection = tokio::time::Instant::now();
        let mut next_memory_review = next_projection;
        loop {
            if self.shutdown.is_cancelled() {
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
                        if prompt_type.is_ok_and(|prompt| prompt.get("creator_chat").is_some())
                            && let Ok(Some(plan)) = self.store.plan_chat_compaction(&job).await
                            && let Ok((summary, _)) =
                                generate_decision(&provider, plan.request.clone(), &cancel, false)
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
                        let mut prompt_shape = inference_feedback::prompt_shape(&request);
                        let result =
                            generate_decision(&provider, request.clone(), &cancel, !memory_review)
                                .await;
                        if settle_usage
                            && !cancel.is_cancelled()
                            && let Ok((response, _)) = &result
                        {
                            let _ = self
                                .store
                                .settle_local_usage(&job, &job.reservation_id, response.usage)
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
                                    Ok(reservation) => {
                                        prompt_shape = inference_feedback::prompt_shape(&request);
                                        let result =
                                            generate_decision(&provider, request, &cancel, true)
                                                .await;
                                        if settle_usage
                                            && !cancel.is_cancelled()
                                            && let Ok((response, _)) = &result
                                        {
                                            let _ = self
                                                .store
                                                .settle_local_usage(
                                                    &job,
                                                    &reservation,
                                                    response.usage,
                                                )
                                                .await;
                                        }
                                        result
                                    }
                                    Err(error) => Err(error),
                                }
                            }
                            result => result,
                        };
                        match result {
                            Ok((response, reasoning)) => {
                                if cancel.is_cancelled() {
                                    let _ = self.store.release(&job).await;
                                } else {
                                    let output =
                                        inference_feedback::decision_shape(&response.decision);
                                    if let Err(error) = self
                                        .store
                                        .finish_recorded_response(&job, response, reasoning)
                                        .await
                                    {
                                        let reason = match error {
                                            Error::Invalid => {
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
                                            crate::inference::InferenceError::RejectedDecision(
                                                reason,
                                            );
                                        let _ = self
                                            .store
                                            .fail_inference_with_details(
                                                &job,
                                                &error,
                                                prompt_shape,
                                                output,
                                            )
                                            .await;
                                    }
                                }
                            }
                            Err(crate::inference::InferenceError::Cancelled) => {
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
        .route("/v1/replicants", post(create).get(list))
        .route("/v1/replicants/{id}", get(show).delete(remove))
        .route("/v1/replicants/{id}/pause", post(pause))
        .route("/v1/replicants/{id}/resume", post(resume))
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
        .layer(DefaultBodyLimit::max(96 * 1024))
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
    let worker = tokio::spawn(app.clone().worker());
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
            let _ = tokio::signal::ctrl_c().await;
            signal_stop.cancel();
        })
        .await;
    stop.cancel();
    worker.await?;
    store.close().await;
    result?;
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
