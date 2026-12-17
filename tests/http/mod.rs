use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use replicant_engine::{
    continuity::{Principal, Role, Store},
    daemon::{App, router},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tower::ServiceExt;
const SEED: &str = include_str!("../../examples/mara.toml");
fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
async fn call(
    router: &Router,
    method: &str,
    path: &str,
    token: &str,
    key: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("idempotency-key", key)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn fixture() -> (tempfile::TempDir, Arc<Store>, String, App, Router, String) {
    let dir = tempfile::tempdir().unwrap();
    fixture_at(dir).await
}

async fn fixture_at(
    dir: tempfile::TempDir,
) -> (tempfile::TempDir, Arc<Store>, String, App, Router, String) {
    let store = Store::open(dir.path()).await.unwrap();
    let token = store.issue_credential(&owner()).await.unwrap();
    let app = App::new(store.clone(), Duration::from_secs(60));
    let router = router(app.clone());
    let (status, life) = call(
        &router,
        "POST",
        "/v1/replicants",
        &token,
        "create",
        json!({"seed":SEED}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    (
        dir,
        store,
        token,
        app,
        router,
        life["id"].as_str().unwrap().to_string(),
    )
}
#[tokio::test]
async fn http_pause_bypasses_pending_worker_and_message_retries_are_stable() {
    let (_dir, store, token, app, router, id) = fixture().await;
    let path = format!("/v1/threads/{id}/messages");
    let worker = tokio::spawn(app.clone().worker());
    let (status, receipt) =
        call(&router, "POST", &path, &token, "m", json!({"body":"hello"})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    // Wait for durable claim, not an arbitrary timing assumption.
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        _dir.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let n: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE job_status = 'processing'")
                    .fetch_one(&db)
                    .await
                    .unwrap();
            if n == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let start = std::time::Instant::now();
    let (status, _) = tokio::time::timeout(
        Duration::from_secs(1),
        call(
            &router,
            "POST",
            &format!("/v1/replicants/{id}/pause"),
            &token,
            "pause",
            json!({}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(
        call(&router, "POST", &path, &token, "m", json!({"body":"hello"}))
            .await
            .1,
        receipt
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &token,
            "m",
            json!({"body":"changed"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &token,
            "new",
            json!({"body":"paused"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    app.shutdown.cancel();
    worker.await.unwrap();
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &token,
            "spoof",
            json!({"body":"hi", "actor_id":"someone"})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn scopes_private_reasoning_and_sse_reconnect_remain_separate() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let participant = Principal {
        role: Role::Participant,
        life_scope: id.clone(),
        ..owner()
    };
    let participant_token = store.issue_credential(&participant).await.unwrap();
    let other = store.create(&owner(), "other", SEED, "UTC").await.unwrap();
    store
        .transition(&owner(), &other.id, "pause-other", "paused")
        .await
        .unwrap();
    assert_eq!(
        call(
            &router,
            "GET",
            &format!("/v1/replicants/{}", other.id),
            &participant_token,
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &router,
            "GET",
            "/v1/replicants",
            &participant_token,
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &router,
            "GET",
            &format!("/v1/replicants/{id}"),
            "bad",
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let receipt = store
        .deliver(&owner(), &id, "hello", "VISIBLE_MESSAGE")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .capture_reasoning(&job, "fixture", "fixture", "REASONING_SECRET")
        .await
        .unwrap();
    store.finish_scripted(&job).await.unwrap();
    let path = format!(
        "/v1/operator/replicants/{id}/decisions/{}/reasoning",
        receipt["receipt_id"].as_str().unwrap()
    );
    // Operators read reasoning without a separate credential.
    assert_eq!(
        call(&router, "GET", &path, &token, "", Value::Null).await.0,
        StatusCode::OK
    );
    let (status, page) = call(
        &router,
        "GET",
        &format!("/v1/threads/{id}/messages"),
        &participant_token,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!page.to_string().contains("REASONING_SECRET"));
    assert!(!page.to_string().contains("policy_audit"));
    let cursor = page["next_cursor"].as_str().unwrap();
    let reconnect = format!("/v1/events?life_id={id}");
    store
        .deliver(&owner(), &id, "second", "SECOND_MESSAGE")
        .await
        .unwrap();
    let request = Request::builder()
        .uri(&reconnect)
        .header("authorization", format!("Bearer {participant_token}"))
        .header("last-event-id", cursor)
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body();
    let frame = tokio::time::timeout(Duration::from_secs(1), body.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let data = String::from_utf8(frame.into_data().unwrap().to_vec()).unwrap();
    assert!(data.contains("SECOND_MESSAGE"));
    assert!(!data.contains("VISIBLE_MESSAGE"));
    assert!(!data.contains("REASONING_SECRET"));
    let forged = Request::builder()
        .uri(format!("/v1/events?life_id={}", other.id))
        .header("authorization", format!("Bearer {token}"))
        .header("last-event-id", cursor)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.clone().oneshot(forged).await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let reader = Principal {
        role: Role::Reasoning,
        life_scope: id.clone(),
        ..owner()
    };
    let reader_token = store.issue_credential(&reader).await.unwrap();
    assert_eq!(
        call(&router, "GET", &path, &reader_token, "", Value::Null)
            .await
            .1["text"],
        "REASONING_SECRET"
    );
    assert_eq!(
        call(
            &router,
            "DELETE",
            &path,
            &reader_token,
            "delete",
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&router, "GET", &path, &reader_token, "", Value::Null)
            .await
            .1["status"],
        "deleted"
    );
    assert_eq!(
        call(
            &router,
            "DELETE",
            &path,
            &reader_token,
            "delete",
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
}

#[test]
fn terminal_output_cannot_emit_control_sequences() {
    let text = replicant_engine::tui::sanitize("safe\x1b]52;c;secret\x07\r\x08\nnext");
    assert!(!text.contains(['\x1b', '\x07', '\r', '\x08']));
    assert!(text.contains('\n'));
}

#[tokio::test]
async fn operational_views_enforce_scope_page_results_and_exclude_private_content() {
    use replicant_engine::inference::{InferenceError, Response, Usage, fixture_decision};
    let (_dir, store, token, _app, router, id) = fixture().await;
    let status_path = format!("/v1/replicants/{id}/status");
    let decisions_path = format!("/v1/replicants/{id}/decisions");
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    for role in [Role::Participant, Role::Reasoning] {
        let restricted = store
            .issue_credential(&Principal {
                role,
                life_scope: id.clone(),
                ..owner()
            })
            .await
            .unwrap();
        for path in [&status_path, &decisions_path] {
            assert_eq!(
                call(&router, "GET", path, &restricted, "", Value::Null)
                    .await
                    .0,
                StatusCode::FORBIDDEN
            );
        }
    }
    let other = store.create(&owner(), "other", SEED, "UTC").await.unwrap();
    store
        .transition(&owner(), &other.id, "pause-other", "paused")
        .await
        .unwrap();
    for suffix in ["status", "decisions"] {
        assert_eq!(
            call(
                &router,
                "GET",
                &format!("/v1/replicants/{}/{}", other.id, suffix),
                &observer,
                "",
                Value::Null
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    store
        .deliver(&owner(), &id, "first", "private input")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let mut decision = fixture_decision("creator");
    decision.note = "private provider note".into();
    store
        .finish_response(
            &job,
            Response {
                life_id: id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: Usage {
                    input_tokens: 250,
                    output_tokens: 30,
                },
            },
        )
        .await
        .unwrap();
    let (code, page) = call(&router, "GET", &decisions_path, &observer, "", Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["action_kind"], "send");
    assert_eq!(page["items"][0]["usage"]["input_tokens"], 250);
    assert!(!page.to_string().contains("private provider note"));
    assert!(!page.to_string().contains("private input"));
    let next = format!(
        "{decisions_path}?cursor={}",
        page["next_cursor"].as_str().unwrap()
    );
    assert!(
        call(&router, "GET", &next, &observer, "", Value::Null)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store
        .deliver(&owner(), &id, "second", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .fail_inference(&job, &InferenceError::InvalidDecision)
        .await
        .unwrap();
    let (_, page) = call(&router, "GET", &next, &observer, "", Value::Null).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["kind"], "inference_failed");
    assert!(page["items"][0]["usage"].is_null());
    let before = store.get(&owner(), &id).await.unwrap();
    let (code, status) = call(&router, "GET", &status_path, &observer, "", Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(status["latest_outcome"]["kind"], "inference_failed");
    assert_eq!(status["work_state"], "idle");
    let creator_turn = &status["last_creator_turn"];
    assert_eq!(creator_turn["job_status"], "done");
    assert_eq!(creator_turn["replied"], false);
    assert!(creator_turn["action_kind"].is_null());
    assert!(
        creator_turn["error"]
            .as_str()
            .unwrap()
            .contains("invalid structured decision")
    );
    assert!(!status.to_string().contains("private input"));
    assert_eq!(
        before.sequence,
        store.get(&owner(), &id).await.unwrap().sequence
    );
    assert_eq!(
        call(
            &router,
            "GET",
            &format!("{decisions_path}?cursor=bad"),
            &token,
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    store
        .transition(&owner(), &id, "remove", "removed")
        .await
        .unwrap();
    for path in [&status_path, &decisions_path] {
        assert_eq!(
            call(&router, "GET", path, &observer, "", Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn host_budget_is_restricted_to_global_operators() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let (code, budget) = call(&router, "GET", "/v1/host/budget", &token, "", Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(budget["limit"], 524288);
    assert_eq!(budget["reserved"], 0);
    for role in [
        Role::Operator,
        Role::Observer,
        Role::Participant,
        Role::Reasoning,
    ] {
        let scoped = store
            .issue_credential(&Principal {
                role,
                life_scope: id.clone(),
                ..owner()
            })
            .await
            .unwrap();
        assert_eq!(
            call(&router, "GET", "/v1/host/budget", &scoped, "", Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        call(
            &router,
            "GET",
            "/v1/host/budget",
            "invalid",
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn client_retry_replays_original_body_and_key_without_duplicate_delivery() {
    use replicant_engine::tui::requests::RequestHistory;
    let (_dir, store, token, _app, router, id) = fixture().await;
    let mut history = RequestHistory::default();
    let request = history
        .prepare(
            reqwest::Method::POST,
            format!("/v1/threads/{id}/messages"),
            Some(json!({"body":"private retry message"})),
        )
        .unwrap();
    // The server committed; simulate losing its response by retaining the request.
    let (_, first) = call(
        &router,
        request.method.as_str(),
        &request.path,
        &token,
        &request.key,
        request.body.clone().unwrap(),
    )
    .await;
    assert!(
        !history
            .summary()
            .to_string()
            .contains("private retry message")
    );
    let retry = history.retry(&request.key).unwrap();
    let (_, second) = call(
        &router,
        retry.method.as_str(),
        &retry.path,
        &token,
        &retry.key,
        retry.body.unwrap(),
    )
    .await;
    assert_eq!(first, second);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message")
            .count(),
        1
    );
    history.resolve(&request.key);
    assert!(history.retry(&request.key).is_err());
}

#[tokio::test]
async fn library_and_memory_api_enforce_scope_idempotency_and_nonmutating_search() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/replicants/{id}/library");
    let work = serde_json::to_value(replicant_engine::reading_demo::story()).unwrap();
    assert_eq!(
        call(&router, "POST", &path, &observer, "no", work.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (status, receipt) = call(&router, "POST", &path, &token, "grant", work.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        receipt,
        call(&router, "POST", &path, &token, "grant", work).await.1
    );
    for suffix in ["library", "memories", "goals"] {
        let path = format!("/v1/replicants/{id}/{suffix}");
        assert_eq!(
            call(&router, "GET", &path, &participant, "", Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            call(&router, "GET", &path, &observer, "", Value::Null)
                .await
                .0,
            StatusCode::OK
        );
    }
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let search = format!("/v1/replicants/{id}/search");
    let (status, result) = call(
        &router,
        "POST",
        &search,
        &observer,
        "",
        json!({"query":"lantern"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["semantic_available"], false);
    assert!(result["items"].as_array().unwrap().is_empty());
    assert_eq!(before, store.get(&owner(), &id).await.unwrap().sequence);
    assert_eq!(
        call(
            &router,
            "POST",
            &search,
            &observer,
            "",
            json!({"query":"x".repeat(257)})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let revoke = format!("{path}/the-last-lantern");
    assert_eq!(
        call(&router, "DELETE", &revoke, &observer, "no", Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&router, "DELETE", &revoke, &token, "revoke", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    assert!(
        call(&router, "GET", &path, &observer, "", Value::Null)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn read_only_search_remains_available_when_uncertain_mutations_fill_tui_history() {
    let mut history = replicant_engine::tui::requests::RequestHistory::default();
    for _ in 0..64 {
        history
            .prepare(
                reqwest::Method::POST,
                "/v1/threads/a/messages".into(),
                Some(json!({"body":"hello"})),
            )
            .unwrap();
    }
    let request = history
        .prepare(
            reqwest::Method::POST,
            "/v1/replicants/a/search".into(),
            Some(json!({"query":"lantern"})),
        )
        .unwrap();
    assert!(request.is_read());
    assert_eq!(history.summary().as_array().unwrap().len(), 64);
    assert!(history.retry(&request.key).is_err());
}

#[tokio::test]
async fn draft_views_are_scoped_read_only_and_hide_provider_notes() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let job = store.claim().await.unwrap().unwrap();
    store.finish_response(&job, replicant_engine::inference::Response {
        life_id: id.clone(), epoch: job.epoch as u64,
        decision: serde_json::from_value(json!({"action": {"kind": "create", "title": "Private draft", "body": "DRAFT_CANARY", "inspirations": []}, "note": "SECRET_PROVIDER_NOTE", "next_wake_seconds": null})).unwrap(),
        usage: replicant_engine::inference::Usage {input_tokens: 1, output_tokens: 1},
    }).await.unwrap();
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let other = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: uuid::Uuid::new_v4().to_string(),
            ..owner()
        })
        .await
        .unwrap();
    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    for path in [
        format!("/v1/replicants/{id}/drafts"),
        format!("/v1/replicants/{id}/drafts/{}", job.receipt_id),
    ] {
        for credential in [&token, &observer] {
            let (status, body) = call(&router, "GET", &path, credential, "", Value::Null).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["items"][0]["body"], "DRAFT_CANARY");
            assert!(!body.to_string().contains("SECRET_PROVIDER_NOTE"));
        }
        for credential in [&other, &participant] {
            let (status, body) = call(&router, "GET", &path, credential, "", Value::Null).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert!(!body.to_string().contains("DRAFT_CANARY"));
        }
    }
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    store.close().await;
}

#[tokio::test]
async fn graph_http_reads_are_scoped_and_rebuild_requires_operator() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/replicants/{id}/graph");
    let rebuild = format!("/v1/operator/replicants/{id}/graph/rebuild");
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let (status, absent) = call(&router, "GET", &path, &observer, "", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(absent["available"], false);
    assert_eq!(
        call(&router, "POST", &rebuild, &observer, "", Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&router, "POST", &rebuild, &token, "", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    let (status, graph) = call(&router, "GET", &path, &observer, "", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(graph["lag_events"], 0);
    assert_eq!(
        call(&router, "GET", &path, &participant, "", Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    store.close().await;
}

#[tokio::test]
async fn contact_boundary_http_uses_authenticated_owner_and_rejects_forged_owner_fields() {
    let (_dir, store, _token, _app, router, id) = fixture().await;
    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/replicants/{id}/contact-boundary");
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &observer,
            "block",
            json!({"blocked":true})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &participant,
            "forged",
            json!({"blocked":false,"owner_id":id})
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &participant,
            "block",
            json!({"blocked":true})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &format!("/v1/threads/{id}/messages"),
            &participant,
            "blocked-message",
            json!({"body":"Hello"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, state) = call(
        &router,
        "GET",
        &format!("/v1/replicants/{id}/contacts"),
        &participant,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state["items"][0]["owner_id"], "creator");
    store.close().await;
}

#[tokio::test]
async fn contact_mute_http_is_owned_idempotent_and_separate_from_block() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    let observer = store
        .issue_credential(&Principal {
            role: Role::Observer,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/replicants/{id}/contact-mute");
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &observer,
            "mute",
            json!({"muted":true})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let first = call(
        &router,
        "POST",
        &path,
        &token,
        "mute",
        json!({"muted":true}),
    )
    .await;
    assert_eq!(first.0, StatusCode::OK);
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &token,
            "mute",
            json!({"muted":true})
        )
        .await,
        first
    );
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    let state = call(
        &router,
        "GET",
        &format!("/v1/replicants/{id}/contacts"),
        &token,
        "",
        Value::Null,
    )
    .await
    .1;
    assert_eq!(state["items"][0]["muted"], true);
    assert_eq!(state["items"][0]["blocked"], false);
    store.close().await;
}

#[tokio::test]
async fn introductions_require_human_identity_both_scopes_and_keep_recipient_history_private() {
    let (_dir, store, token, _app, router, a) = fixture().await;
    let b = store
        .create(&owner(), "second", SEED, "UTC")
        .await
        .unwrap()
        .id;
    let body = json!({"left":a,"right":b,"note":"You both enjoy reading."});
    let human = Principal {
        role: Role::Participant,
        life_scope: format!("{a},{b}"),
        ..owner()
    };
    let human_token = store.issue_credential(&human).await.unwrap();
    let agent_token = store
        .issue_credential(&Principal {
            role: Role::Agent,
            ..human.clone()
        })
        .await
        .unwrap();
    let single_token = store
        .issue_credential(&Principal {
            life_scope: a.clone(),
            ..human.clone()
        })
        .await
        .unwrap();
    for denied in [&agent_token, &single_token] {
        assert_eq!(
            call(
                &router,
                "POST",
                "/v1/introductions",
                denied,
                "intro",
                body.clone()
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let mut forged = body.clone();
    forged["introducer_id"] = json!("creator");
    assert_eq!(
        call(
            &router,
            "POST",
            "/v1/introductions",
            &human_token,
            "forged",
            forged
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, receipt) = call(
        &router,
        "POST",
        "/v1/introductions",
        &human_token,
        "intro",
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        call(
            &router,
            "POST",
            "/v1/introductions",
            &human_token,
            "intro",
            body
        )
        .await
        .1,
        receipt
    );
    store.process_introductions().await.unwrap();
    let before = store.get(&owner(), &a).await.unwrap().sequence;
    let path = format!("/v1/replicants/{a}/invitations");
    for denied in [&agent_token, &human_token] {
        assert_eq!(
            call(&router, "GET", &path, denied, "", Value::Null).await.0,
            StatusCode::FORBIDDEN
        );
        let events = store
            .events(&store.authenticate(denied).await.unwrap(), &a, 0)
            .await
            .unwrap();
        assert!(!events.iter().any(|e| e.kind.starts_with("introduction_")));
    }
    let (status, view) = call(&router, "GET", &path, &token, "", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["items"][0]["peer_id"], b);
    assert_eq!(store.get(&owner(), &a).await.unwrap().sequence, before);
    // Agent role has only the explicitly scoped creator thread, never observer access.
    assert_eq!(
        call(
            &router,
            "POST",
            &format!("/v1/threads/{a}/messages"),
            &agent_token,
            "message",
            json!({"body":"Hello"})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        call(
            &router,
            "GET",
            &format!("/v1/replicants/{a}/status"),
            &agent_token,
            "",
            Value::Null
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    store.close().await;
}

#[tokio::test]
async fn share_permissions_require_operator_review_and_scoped_inspection() {
    use super::peers::{finish, setup};
    let (_dir, _clock, s, a, b) = setup().await;
    let w = replicant_engine::reading_demo::story();
    s.grant_work(&owner(), &a, "work", &w).await.unwrap();
    finish(&s, replicant_engine::policy::Action::Wait {}).await;
    let app = App::new(s.clone(), Duration::ZERO);
    let router = replicant_engine::daemon::router(app);
    let token = s.issue_credential(&owner()).await.unwrap();
    let participant = s
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: a.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/replicants/{a}/share-permissions");
    let input = json!({"recipient":b,"work_id":w.work_id,"revision":w.revision(),"purpose":"reading","allowed_use":"private_read","assessment":"clear_for_export"});
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &participant,
            "permission",
            input.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let mut forged = input.clone();
    forged["onward_sharing"] = json!(true);
    assert_eq!(
        call(&router, "POST", &path, &token, "forged", forged)
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (status, permission) =
        call(&router, "POST", &path, &token, "permission", input.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        call(&router, "POST", &path, &token, "permission", input)
            .await
            .1,
        permission
    );
    let sequence = s.get(&owner(), &a).await.unwrap().sequence;
    assert_eq!(
        call(&router, "GET", &path, &token, "", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(s.get(&owner(), &a).await.unwrap().sequence, sequence);
    assert_eq!(
        call(&router, "GET", &path, &participant, "", Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let deletion = format!("{path}/{}", permission["permission_id"].as_str().unwrap());
    assert_eq!(
        call(&router, "DELETE", &deletion, &token, "revoke", Value::Null)
            .await
            .1["active"],
        false
    );
    assert!(
        call(&router, "GET", &path, &token, "", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.close().await;
}

#[tokio::test]
async fn chat_uses_authenticated_thread_and_only_renders_visible_text() {
    use ratatui::{Terminal, backend::TestBackend};
    use replicant_engine::tui::chat::{Chat, draw};
    let (_dir, store, token, _app, router, id) = fixture().await;
    let mut chat = Chat {
        actor: "creator".into(),
        role: "operator".into(),
        ..Default::default()
    };
    let read = |path: &'static str| call(&router, "GET", path, &token, "read", Value::Null);
    chat.apply_lives(&read("/v1/replicants").await.1);
    chat.conversations
        .get_mut(&id)
        .unwrap()
        .composer
        .insert("Hello Mara");
    let msg = chat.prepare_send(false).unwrap();
    let (status, _) = call(
        &router,
        "POST",
        &msg.path,
        &token,
        &msg.key,
        msg.body.unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    chat.sent(&id, Some(status.as_u16()));
    let job = store.claim().await.unwrap().unwrap();
    let status = call(
        &router,
        "GET",
        &format!("/v1/replicants/{id}/status"),
        &token,
        "read",
        Value::Null,
    )
    .await
    .1;
    chat.update_activity(&id, &status);
    assert_eq!(status["last_creator_turn"]["job_status"], "processing");
    let render = |chat: &mut Chat| {
        let mut terminal = Terminal::new(TestBackend::new(110, 26)).unwrap();
        terminal.draw(|frame| draw(frame, chat)).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
    };
    assert!(render(&mut chat).contains("Thinking…"));
    chat.toggle_thinking();
    chat.update_activity(&id, &status);
    assert!(!render(&mut chat).contains("Thinking…"));
    store.finish_scripted(&job).await.unwrap();
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let page = call(&router, "GET", &msg.path, &token, "read", Value::Null)
        .await
        .1;
    chat.apply_page(&id, &page);
    let display = render(&mut chat);
    assert!(display.contains("Hello Mara"));
    assert!(display.contains("I received your message."));
    assert!(!display.contains("receipt_id") && !display.contains("policy_audit"));
    let status = call(
        &router,
        "GET",
        &format!("/v1/replicants/{id}/status"),
        &token,
        "",
        Value::Null,
    )
    .await
    .1;
    assert_eq!(status["last_creator_turn"]["replied"], true);
    assert_eq!(status["last_creator_turn"]["action_kind"], "send");
    assert!(page["items"].as_array().unwrap().iter().any(|item| {
        item["kind"] == "policy_audit" && item["payload"]["action_kind"] == "send"
    }));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    store.close().await;
}

#[tokio::test]
async fn recent_timeline_starts_near_the_tail_and_its_cursor_follows_new_events() {
    let (_dir, store, token, _app, router, id) = fixture().await;
    for i in 0..104 {
        let target = if i % 2 == 0 { "paused" } else { "running" };
        store
            .transition(&owner(), &id, &format!("set-{i}"), target)
            .await
            .unwrap();
    }
    let path = format!("/v1/replicants/{id}/timeline");
    let (_, historical) = call(&router, "GET", &path, &token, "", Value::Null).await;
    let (code, latest) = call(
        &router,
        "GET",
        &format!("{path}?recent=true"),
        &token,
        "",
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let items = latest["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert!(
        items[0]["sequence"].as_i64().unwrap()
            > historical["items"][0]["sequence"].as_i64().unwrap()
    );
    assert!(
        items
            .windows(2)
            .all(|pair| pair[0]["sequence"].as_i64() < pair[1]["sequence"].as_i64())
    );
    assert_eq!(
        items.last().unwrap()["sequence"],
        store.get(&owner(), &id).await.unwrap().sequence
    );
    store
        .deliver(&owner(), &id, "after-recent", "New message")
        .await
        .unwrap();
    let next = format!("{path}?cursor={}", latest["next_cursor"].as_str().unwrap());
    let (_, following) = call(&router, "GET", &next, &token, "", Value::Null).await;
    let newer = following["items"].as_array().unwrap();
    let tail = items.last().unwrap()["sequence"].as_i64().unwrap();
    assert!(
        newer
            .iter()
            .all(|item| item["sequence"].as_i64().unwrap() > tail)
    );
    let messages: Vec<_> = newer
        .iter()
        .filter(|item| item["kind"] == "message")
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["payload"]["body"], "New message");
}

#[tokio::test]
async fn transcript_cli_reads_all_pages_without_exporting_private_events() {
    use replicant_engine::transcript::{TranscriptError, write_transcript};

    let (dir, store, token, _app, router, id) = fixture().await;
    store
        .deliver(&owner(), &id, "first-turn", "Opening message\nSecond line")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .capture_reasoning(&job, "fixture", "fixture", "TRANSCRIPT_REASONING_CANARY")
        .await
        .unwrap();
    store.finish_scripted(&job).await.unwrap();
    for index in 0..104 {
        let target = if index % 2 == 0 { "paused" } else { "running" };
        store
            .transition(&owner(), &id, &format!("history-{index}"), target)
            .await
            .unwrap();
    }
    store
        .deliver(&owner(), &id, "final-turn", "Closing message")
        .await
        .unwrap();
    let before = store.get(&owner(), &id).await.unwrap().sequence;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let token_file = dir.path().join("operator.token");
    std::fs::write(&token_file, token).unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_replicant-engine"))
        .args(["transcript", "mAra", &url])
        .arg(&token_file)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let transcript = String::from_utf8(output.stdout).unwrap();
    let opening = transcript
        .find("] Creator\nOpening message\nSecond line")
        .unwrap();
    let answer = transcript
        .find("] Mara\nScripted provider: I received your message.")
        .unwrap();
    let closing = transcript.find("] Creator\nClosing message").unwrap();
    assert!(opening < answer && answer < closing);
    assert_eq!(transcript.matches("] Creator\n").count(), 2);
    assert!(!transcript.contains("TRANSCRIPT_REASONING_CANARY"));
    assert!(!transcript.contains("policy_audit") && !transcript.contains("paused"));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);

    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    std::fs::write(&token_file, participant).unwrap();
    let mut scoped = Vec::new();
    write_transcript(&id, &url, &token_file, &mut scoped)
        .await
        .unwrap();
    assert_eq!(scoped, transcript.into_bytes());
    assert!(matches!(
        write_transcript("Mara", &url, &token_file, &mut Vec::new()).await,
        Err(TranscriptError::NameRequiresOperator)
    ));
    server.abort();
}

#[tokio::test]
async fn creator_file_attachment_requires_the_scoped_operator_and_reaches_context() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "life_tokens_per_active_hour=4194304
host_tokens_per_wall_hour=4194304
",
    )
    .unwrap();
    let (_dir, store, token, _app, router, id) = fixture_at(dir).await;
    let participant = store
        .issue_credential(&Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let path = format!("/v1/threads/{id}/messages");
    let text = format!(
        "OPEN FILE SOURCE\n{}\nLAST PAGE MARKER",
        "α β γ δ ε f z ".repeat(8500)
    );
    let body = json!({"file_name":"draft.txt","body":text});
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &participant,
            "denied-file",
            body.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &router,
            "POST",
            &path,
            &token,
            "not-a-name",
            json!({"file_name":"../draft.txt","body":text})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (status, receipt) = call(
        &router,
        "POST",
        &path,
        &token,
        "accepted-file",
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        call(&router, "POST", &path, &token, "accepted-file", body)
            .await
            .1,
        receipt
    );
    let job = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    let input = prompt["message"].as_str().unwrap();
    assert!(input.contains("draft.txt"));
    assert!(!prompt.to_string().contains("OPEN FILE SOURCE"));
    let attachment = &prompt["file_attachment"];
    assert_eq!(attachment["file_name"], "draft.txt");
    let work_id = attachment["work_id"].as_str().unwrap().to_owned();
    let revision = attachment["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        store.inspect_library(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    use replicant_engine::inference::{Response, Usage, fixture_decision};
    use replicant_engine::policy::Action;
    let read = |job: &replicant_engine::continuity::Job, action| {
        let mut decision = fixture_decision("creator");
        decision.action = action;
        Response {
            life_id: id.clone(),
            epoch: job.epoch as u64,
            decision,
            usage: Usage {
                input_tokens: 0,
                output_tokens: 0,
            },
        }
    };
    store
        .finish_response(
            &job,
            read(
                &job,
                Action::Read {
                    work_id: work_id.clone(),
                    revision: revision.clone(),
                },
            ),
        )
        .await
        .unwrap();
    let mut page = store.claim().await.unwrap().unwrap();
    let mut prompt: Value =
        serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt).unwrap();
    let count = prompt["reading"]["read_result"]["page_count"]
        .as_u64()
        .unwrap() as u32;
    assert!(count > 2);
    let mut assembled = String::new();
    for number in 1..=count {
        let result = &prompt["reading"]["read_result"];
        assert_eq!(result["page"], number);
        assembled.push_str(result["text"].as_str().unwrap());
        if number < count {
            store
                .finish_response(
                    &page,
                    read(
                        &page,
                        Action::ReadPage {
                            work_id: work_id.clone(),
                            revision: revision.clone(),
                            page: number + 1,
                        },
                    ),
                )
                .await
                .unwrap();
            page = store.claim().await.unwrap().unwrap();
            prompt = serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt)
                .unwrap();
        }
    }
    assert_eq!(assembled, text);
}

#[tokio::test]
async fn shutdown_finishes_the_current_operation_and_starts_no_other() {
    let (_dir, store, token, _, _, id) = fixture().await;
    // The fixture provider takes this long, so the operation is in flight.
    let app = App::new(store.clone(), Duration::from_millis(500));
    let router = router(app.clone());
    let scoped = store
        .issue_credential(&Principal {
            life_scope: id.clone(),
            ..owner()
        })
        .await
        .unwrap();
    let messages = format!("/v1/threads/{id}/messages");
    let say =
        |key: &'static str| call(&router, "POST", &messages, &token, key, json!({"body":key}));
    assert_eq!(say("first").await.0, StatusCode::ACCEPTED);
    assert_eq!(say("second").await.0, StatusCode::ACCEPTED);
    let worker = tokio::spawn(app.clone().worker());
    let stop = async |token: &str| {
        call(
            &router,
            "POST",
            "/v1/host/shutdown",
            token,
            "stop",
            Value::Null,
        )
        .await
    };
    let count = async |kind: &str| {
        let events = store.events(&owner(), &id, 0).await.unwrap();
        events.iter().filter(|e| e.kind == kind).count()
    };
    assert_eq!(stop(&scoped).await.0, StatusCode::FORBIDDEN);
    while count("work_reserved").await == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (status, body) = stop(&token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "shutting_down");
    assert_eq!(count("policy_audit").await, 0);
    assert_eq!(say("third").await.0, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _) = call(&router, "GET", "/v1/me", &token, "", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    // The operation in flight was committed, and no other one started.
    assert_eq!(count("policy_audit").await, 1);
    assert_eq!(count("work_reserved").await, 1);
    assert_eq!(count("inference_failed").await, 0);
    assert!(app.shutdown.is_cancelled());
}
