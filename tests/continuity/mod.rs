use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Principal, Role, Store},
};
use serde_json::json;
use sqlx::Row;
use std::{sync::Arc, time::Duration};
const SEED: &str = include_str!("../../examples/mara.toml");
fn owner() -> Principal {
    Principal {
        actor_id: "human-creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
fn scoped(id: &str, role: Role) -> Principal {
    Principal {
        life_scope: id.into(),
        role,
        ..owner()
    }
}

#[tokio::test]
async fn pause_fences_claims_and_restart_resumes_once_from_authoritative_store() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let token = store.issue_credential(&owner()).await.unwrap();
    let life = store.create(&owner(), "create", SEED, "UTC").await.unwrap();
    let receipt = store
        .deliver(&owner(), &life.id, "message", "hello")
        .await
        .unwrap();
    let old = store.claim().await.unwrap().unwrap();
    clock.advance(Duration::from_secs(5));
    let paused = store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    assert_eq!(paused.active_ms, 5000);
    assert!(paused.epoch > old.epoch);
    assert!(matches!(
        store.finish_scripted(&old).await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store.deliver(&owner(), &life.id, "new", "no").await,
        Err(Error::Stale)
    ));
    assert!(store.claim().await.unwrap().is_none());
    // The accepted receipt remains stable even while paused.
    assert_eq!(
        receipt,
        store
            .deliver(&owner(), &life.id, "message", "hello")
            .await
            .unwrap()
    );
    clock.advance(Duration::from_secs(86400));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(
        store.authenticate(&token).await.unwrap().actor_id,
        owner().actor_id
    );
    let recovered = store.get(&owner(), &life.id).await.unwrap();
    assert_eq!(recovered.status, "paused");
    assert_eq!(recovered.active_ms, 5000);
    assert_eq!(recovered.creator_id, owner().actor_id);
    store
        .transition(&owner(), &life.id, "resume", "running")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.receipt_id, receipt["receipt_id"].as_str().unwrap());
    store.finish_scripted(&job).await.unwrap();
    store.finish_scripted(&job).await.unwrap();
    let events = store.events(&owner(), &life.id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 2);
    assert_eq!(
        events.iter().filter(|e| e.kind == "policy_audit").count(),
        1
    );
    assert!(store.claim().await.unwrap().is_none());
    // Crash/restart after commit cannot replay the reply.
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    assert_eq!(
        store
            .events(&owner(), &life.id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message")
            .count(),
        2
    );
}

#[tokio::test]
async fn replayed_create_conflicts_when_the_prompt_file_changed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let prompt = dir.path().join("prompt.md");
    std::fs::write(&prompt, "First prompt.").unwrap();
    let seed = SEED.replace(
        "You are a replicant. You have just begun keeping a notebook.",
        &format!("file://{}", prompt.display()),
    );
    let a = store.create(&owner(), "a", &seed, "UTC").await.unwrap();
    assert_eq!(
        a.id,
        store.create(&owner(), "a", &seed, "UTC").await.unwrap().id
    );
    std::fs::write(&prompt, "Second prompt.").unwrap();
    assert!(matches!(
        store.create(&owner(), "a", &seed, "UTC").await,
        Err(Error::Conflict)
    ));
}

#[tokio::test]
async fn idempotency_scope_tombstone_and_private_payload_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let a = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    assert_eq!(
        a.id,
        store.create(&owner(), "a", SEED, "UTC").await.unwrap().id
    );
    assert!(matches!(
        store
            .create(&owner(), "a", &SEED.replace("Mara", "Other"), "UTC")
            .await,
        Err(Error::Conflict)
    ));
    let b = store.create(&owner(), "b", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &a.id, "m", "PRIVATE_A_CANARY")
        .await
        .unwrap();
    store
        .deliver(&owner(), &b.id, "m", "PRIVATE_B_CANARY")
        .await
        .unwrap();
    assert!(matches!(
        store.deliver(&owner(), &a.id, "m", "different").await,
        Err(Error::Conflict)
    ));
    let participant = scoped(&a.id, Role::Participant);
    assert!(matches!(
        store.events(&participant, &b.id, 0).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.transition(&participant, &a.id, "p", "paused").await,
        Err(Error::Denied)
    ));
    let mut impostor = participant.clone();
    impostor.actor_id = "unintroduced".into();
    assert!(matches!(
        store.deliver(&impostor, &a.id, "x", "hey").await,
        Err(Error::Denied)
    ));
    let events = store.events(&participant, &a.id, 0).await.unwrap();
    assert!(events.iter().all(|e| e.audience == "participant"));
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("PRIVATE_B")
    );
    let cursor = store
        .encode_cursor(&participant, &a.id, events.last().unwrap().sequence)
        .unwrap();
    assert!(
        store
            .decode_cursor(&participant, &b.id, Some(&cursor))
            .is_err()
    );
    assert!(
        store
            .decode_cursor(&scoped(&a.id, Role::Observer), &a.id, Some(&cursor))
            .is_err()
    );
    assert!(
        store
            .events(
                &participant,
                &a.id,
                store
                    .decode_cursor(&participant, &a.id, Some(&cursor))
                    .unwrap()
            )
            .await
            .unwrap()
            .is_empty()
    );
    store
        .transition(&owner(), &a.id, "remove", "removed")
        .await
        .unwrap();
    assert!(matches!(
        store.get(&participant, &a.id).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store
            .transition(&owner(), &a.id, "resurrect", "running")
            .await,
        Err(Error::NotFound)
    ));
    assert_eq!(store.list(&owner()).await.unwrap().len(), 1);
    // Host routing/credential DB never contains either message payload.
    let host = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path().join("host.sqlite").display()
    ))
    .await
    .unwrap();
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
            .fetch_all(&host)
            .await
            .unwrap();
    assert_eq!(names.len(), 5);
    let search_columns: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('brave_calls') ORDER BY cid")
            .fetch_all(&host)
            .await
            .unwrap();
    assert_eq!(
        search_columns,
        [
            "receipt_id",
            "life_id",
            "active_hour",
            "wall_day",
            "outcome"
        ]
    );
    assert!(names.contains(&"token_reservations".to_string()));
    assert!(names.contains(&"budget_clock".to_string()));
}

#[tokio::test]
async fn host_projection_cannot_authorize_work_and_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "life", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .transition(&owner(), &life.id, "p", "paused")
        .await
        .unwrap();
    let host = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path().join("host.sqlite").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE life_projection SET lifecycle_status = 'running', epoch = 999999")
        .execute(&host)
        .await
        .unwrap();
    assert!(matches!(
        store.finish_scripted(&job).await,
        Err(Error::Stale)
    ));
    store.close().await;
    drop(store);
    let store = Store::open(dir.path()).await.unwrap();
    let actual = store.get(&owner(), &life.id).await.unwrap();
    let projected = sqlx::query("SELECT * FROM life_projection")
        .fetch_one(&host)
        .await
        .unwrap();
    assert_eq!(projected.get::<String, _>("lifecycle_status"), "paused");
    assert_eq!(projected.get::<i64, _>("epoch"), actual.epoch);
}

#[tokio::test]
async fn encrypted_reasoning_requires_dedicated_grant_and_audits_reads() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "life", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .capture_reasoning(
            &job,
            "test-revision",
            "test-template",
            "PRIVATE_REASONING_CANARY",
        )
        .await
        .unwrap();
    store.finish_scripted(&job).await.unwrap();
    assert_eq!(
        store
            .read_reasoning(&owner(), &life.id, &job.receipt_id)
            .await
            .unwrap()["text"],
        json!("PRIVATE_REASONING_CANARY")
    );
    for principal in [
        scoped(&life.id, Role::Observer),
        scoped(&life.id, Role::Participant),
    ] {
        assert!(matches!(
            store
                .read_reasoning(&principal, &life.id, &job.receipt_id)
                .await,
            Err(Error::Denied)
        ));
        assert!(
            !serde_json::to_string(&store.events(&principal, &life.id, 0).await.unwrap())
                .unwrap()
                .contains("PRIVATE_REASONING")
        );
    }
    let reader = scoped(&life.id, Role::Reasoning);
    let result = store
        .read_reasoning(&reader, &life.id, &job.receipt_id)
        .await
        .unwrap();
    assert_eq!(result["text"], json!("PRIVATE_REASONING_CANARY"));
    let events = store.events(&owner(), &life.id, 0).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "reasoning_access")
            .count(),
        2
    );
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path()
            .join("lives")
            .join(&life.id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    let encrypted: Vec<u8> = sqlx::query_scalar("SELECT ciphertext FROM reasoning_attempts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        !encrypted
            .windows(24)
            .any(|b| b == b"PRIVATE_REASONING_CANARY")
    );
    sqlx::query("UPDATE reasoning_attempts SET template_version = 'tampered'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        store
            .read_reasoning(&reader, &life.id, &job.receipt_id)
            .await,
        Err(Error::Crypto)
    ));
}

#[tokio::test]
async fn claimed_work_recovers_after_crash_and_single_writer_lock_is_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    assert!(Store::open(dir.path()).await.is_err());
    let life = store.create(&owner(), "life", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let old = store.claim().await.unwrap().unwrap();
    store.close().await;
    drop(store);
    let store = Store::open(dir.path()).await.unwrap();
    let fresh = store.claim().await.unwrap().unwrap();
    assert_eq!(fresh.receipt_id, old.receipt_id);
    assert!(fresh.epoch > old.epoch);
    assert!(matches!(
        store.finish_scripted(&old).await,
        Err(Error::Stale)
    ));
    store.finish_scripted(&fresh).await.unwrap();
}

#[tokio::test]
async fn bounded_inbox_fair_claims_and_removal_fence() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let a = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    let b = store.create(&owner(), "b", SEED, "UTC").await.unwrap();
    for n in 0..64 {
        store
            .deliver(&owner(), &a.id, &format!("m{n}"), "queued")
            .await
            .unwrap();
    }
    assert!(matches!(
        store.deliver(&owner(), &a.id, "overflow", "queued").await,
        Err(Error::Overloaded)
    ));
    store.deliver(&owner(), &b.id, "b", "queued").await.unwrap();
    let first = store.claim().await.unwrap().unwrap();
    store.release(&first).await.unwrap();
    let second = store.claim().await.unwrap().unwrap();
    assert_ne!(first.life_id, second.life_id);
    store
        .transition(&owner(), &second.life_id, "remove", "removed")
        .await
        .unwrap();
    assert!(matches!(
        store.finish_scripted(&second).await,
        Err(Error::Stale)
    ));
}

#[tokio::test]
async fn work_budget_survives_restart_and_skips_exhausted_life() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &a.id, "m", "pending")
        .await
        .unwrap();
    for _ in 0..8 {
        let job = store.claim().await.unwrap().unwrap();
        store.release(&job).await.unwrap();
    }
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let b = store.create(&owner(), "b", SEED, "UTC").await.unwrap();
    store.deliver(&owner(), &b.id, "m", "hello").await.unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.life_id, b.id);
    store.finish_scripted(&job).await.unwrap();
    // Reads consume no work and controls remain available after exhaustion.
    let before = store.events(&owner(), &a.id, 0).await.unwrap();
    assert_eq!(
        before.len(),
        store.events(&owner(), &a.id, 0).await.unwrap().len()
    );
    store
        .transition(&owner(), &a.id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    store
        .transition(&owner(), &a.id, "resume", "running")
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(3600));
    assert_eq!(store.claim().await.unwrap().unwrap().life_id, a.id);
}

#[tokio::test]
async fn provider_context_is_private_and_unassessed_response_is_withheld() {
    use replicant_engine::{
        inference::{Response, Usage, fixture_decision},
        policy::Action,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&job).await.unwrap();
    let context: serde_json::Value = serde_json::from_str(&request.prompt).unwrap();
    assert_eq!(context["message"], "hello");
    assert_eq!(context["creator_id"], owner().actor_id);
    assert!(context["identity"].get("personality").is_none());
    assert!(context["identity"].get("original_seed").is_none());
    let mut decision = fixture_decision(&owner().actor_id);
    decision.action = Action::Send {
        recipient: owner().actor_id,
        body: "unassessed text".into(),
    };
    store
        .finish_response(
            &job,
            Response {
                life_id: life.id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: Usage {
                    input_tokens: 100,
                    output_tokens: 10,
                },
            },
        )
        .await
        .unwrap();
    let events = store.events(&owner(), &life.id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
    assert!(events.iter().any(|e| e.kind == "policy_audit"));
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("unassessed text")
    );
    assert!(store.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn worker_asks_again_once_for_a_malformed_answer() {
    use replicant_engine::{
        daemon::App,
        inference::{Script, ScriptedProvider},
    };
    let dir = tempfile::tempdir().unwrap();
    // The prompt holds the local time, so a script needs a clock that stands still.
    let store = Store::with_clock(dir.path(), std::sync::Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&job).await.unwrap();
    store.release(&job).await.unwrap();
    // The second prompt is the first one plus a note about the failure.
    let mut again: serde_json::Value = serde_json::from_str(&request.prompt).unwrap();
    again["retry_instructions"] = "Your last answer for this turn was not accepted and had no effect: invalid structured decision; output withheld. Answer this turn again with one complete JSON object. The fields note and next_wake_seconds go beside action, not inside it. When the error says expected, use only those names there.".into();
    let script = |prompt: String, output: &str| Script {
        life_id: life.id.clone(),
        prompt,
        output: output.into(),
        delay: Duration::ZERO,
    };
    let provider = ScriptedProvider::new([
        script(request.prompt, "private invalid output"),
        script(again.to_string(), r#"{"action":{"kind":"wait"},"note":""}"#),
    ]);
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker_with_provider(provider));
    let events = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let events = store.events(&owner(), &life.id, 0).await.unwrap();
            if events
                .iter()
                .any(|e| e.kind == "policy_audit" || e.kind == "inference_failed")
            {
                break events;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.shutdown.cancel();
    worker.await.unwrap();
    let count = |kind: &str| events.iter().filter(|e| e.kind == kind).count();
    assert_eq!(count("message"), 1);
    assert_eq!(count("inference_retried"), 1);
    assert_eq!(count("inference_failed"), 0);
    assert_eq!(count("policy_audit"), 1);
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private invalid output")
    );
    assert!(store.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn worker_records_invalid_provider_output_after_one_retry_without_delivering() {
    use replicant_engine::{
        daemon::App,
        inference::{Script, ScriptedProvider},
    };
    let dir = tempfile::tempdir().unwrap();
    // The prompt holds the local time, so a script needs a clock that stands still.
    let store = Store::with_clock(dir.path(), std::sync::Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&job).await.unwrap();
    store.release(&job).await.unwrap();
    let provider = ScriptedProvider::new([Script {
        life_id: life.id.clone(),
        prompt: request.prompt,
        output: "private invalid output".into(),
        delay: Duration::ZERO,
    }]);
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker_with_provider(provider));
    let events = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let events = store.events(&owner(), &life.id, 0).await.unwrap();
            if events.iter().any(|e| e.kind == "inference_failed") {
                break events;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.shutdown.cancel();
    worker.await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "inference_retried")
            .count(),
        1
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("private invalid output")
    );
    assert!(store.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn existing_life_schema_upgrades_without_losing_pending_input() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    let path = dir.path().join("lives").join(&life.id).join("life.sqlite");
    // Restore the exact pre-budget schema to exercise the additive migration.
    let db = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
        .await
        .unwrap();
    sqlx::raw_sql("DROP TABLE decisions; DROP TABLE work_reservations; PRAGMA user_version = 1;")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.life_id, life.id);
    assert!(
        store
            .inference_request(&job)
            .await
            .unwrap()
            .prompt
            .contains("hello")
    );
    store.finish_scripted(&job).await.unwrap();
}

#[tokio::test]
async fn operational_status_is_read_only_and_tracks_active_budget_windows() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let life = store.create(&owner(), "status", SEED, "UTC").await.unwrap();
    let observer = scoped(&life.id, Role::Observer);
    assert_eq!(
        store.inspect_status(&observer, &life.id).await.unwrap()["work_state"],
        "queued"
    );
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&observer, &life.id).await.unwrap()["work_state"],
        "queued"
    );
    for _ in 0..8 {
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(
            store.inspect_status(&observer, &life.id).await.unwrap()["work_state"],
            "processing"
        );
        store.release(&job).await.unwrap();
    }
    let before = store.get(&owner(), &life.id).await.unwrap();
    clock.advance(Duration::from_secs(30));
    let status = store.inspect_status(&observer, &life.id).await.unwrap();
    assert_eq!(status["work_state"], "budget_exhausted");
    assert_eq!(status["budget"]["remaining"], 0);
    assert_eq!(status["queue"]["pending"], 1);
    assert_eq!(status["active_ms"], 30000);
    let after = store.get(&owner(), &life.id).await.unwrap();
    assert_eq!(before.sequence, after.sequence);
    assert_eq!(before.active_ms, after.active_ms);
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    let status = store.inspect_status(&observer, &life.id).await.unwrap();
    assert_eq!(status["work_state"], "paused");
    assert_eq!(status["active_ms"], 30000);
    assert_eq!(status["budget"]["remaining"], 0);
    store
        .transition(&owner(), &life.id, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    let status = store.inspect_status(&observer, &life.id).await.unwrap();
    assert_eq!(status["work_state"], "queued");
    assert_eq!(status["budget"]["reserved"], 0);
    assert_eq!(status["budget"]["remaining"], 262144);
}

#[tokio::test]
async fn host_budget_limits_multiple_lives_survives_restart_and_clock_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        let life = store.create(&owner(), name, SEED, "UTC").await.unwrap();
        store
            .deliver(&owner(), &life.id, "m", "private message")
            .await
            .unwrap();
        ids.push(life.id);
    }
    let mut claims = std::collections::BTreeMap::new();
    for _ in 0..16 {
        let job = store.claim().await.unwrap().unwrap();
        *claims.entry(job.life_id.clone()).or_insert(0) += 1;
        store.release(&job).await.unwrap();
    }
    assert!(claims.values().all(|n| *n >= 5));
    assert!(store.claim().await.unwrap().is_none());
    let budget = store.inspect_host_budget(&owner()).await.unwrap();
    assert_eq!(budget["remaining"], 0);
    assert!(!budget.to_string().contains("private message"));
    for id in &ids {
        assert_eq!(
            store.inspect_status(&owner(), id).await.unwrap()["work_state"],
            "host_budget_exhausted"
        );
    }
    store
        .transition(&owner(), &ids[0], "pause", "paused")
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &ids[0]).await.unwrap()["work_state"],
        "paused"
    );
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(3600));
    let job = store.claim().await.unwrap().unwrap();
    assert_ne!(job.life_id, ids[0]);
    store.release(&job).await.unwrap();
    store.close().await;
    drop(store);
    // Restart with an earlier wall clock. The persisted high-water mark keeps
    // the new reservation charged to its original window.
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let budget = store.inspect_host_budget(&owner()).await.unwrap();
    assert_eq!(budget["wall_hour"], 1);
    assert_eq!(budget["reserved"], 32768);
}

#[tokio::test]
async fn failed_life_commit_keeps_conservative_host_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path()
            .join("lives")
            .join(&life.id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TRIGGER reject_reservation BEFORE INSERT ON work_reservations BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").execute(&db).await.unwrap();
    assert!(store.claim().await.is_err());
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        32768
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_reservations")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(count, 0);
    sqlx::query("DROP TRIGGER reject_reservation")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        65536
    );
    store.finish_scripted(&job).await.unwrap();
    assert_eq!(
        store
            .events(&owner(), &life.id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message")
            .count(),
        2
    );
}

#[tokio::test]
async fn host_v1_upgrade_preserves_credentials_and_pending_work() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let token = store.issue_credential(&owner()).await.unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path().join("host.sqlite").display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql(
        "DROP TABLE token_reservations; DROP TABLE budget_clock; PRAGMA user_version = 1;",
    )
    .execute(&db)
    .await
    .unwrap();
    db.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    assert_eq!(
        store.authenticate(&token).await.unwrap().actor_id,
        owner().actor_id
    );
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.life_id, life.id);
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        32768
    );
}

#[tokio::test]
async fn concurrent_claims_cannot_overspend_host_budget() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    for n in 0..20 {
        let life = store
            .create(&owner(), &format!("life-{n}"), SEED, "UTC")
            .await
            .unwrap();
        store
            .deliver(&owner(), &life.id, "m", "hello")
            .await
            .unwrap();
    }
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let store = store.clone();
        tasks.push(tokio::spawn(async move { store.claim().await }));
    }
    let mut jobs = Vec::new();
    for task in tasks {
        if let Some(job) = task.await.unwrap().unwrap() {
            jobs.push(job);
        }
    }
    assert_eq!(jobs.len(), 16);
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        524288
    );
    for job in jobs {
        store.release(&job).await.unwrap();
    }
    assert!(store.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn configured_limits_preserve_old_charges_and_bound_new_requests() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.toml");
    std::fs::write(&path, "context_tokens=1024\nmax_output_tokens=256\ntimeout_ms=17\nmax_pending_inputs=1\nlife_tokens_per_active_hour=2048\nhost_tokens_per_wall_hour=4096\n").unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    assert!(matches!(
        store
            .deliver(&owner(), &life.id, "second", "queue full")
            .await,
        Err(Error::Overloaded)
    ));
    let job = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&job).await.unwrap();
    assert_eq!(request.profile.context_tokens, 1024);
    assert_eq!(request.profile.max_output_tokens, 256);
    assert_eq!(request.profile.timeout_ms, 17);
    store.release(&job).await.unwrap();
    store.close().await;
    drop(store);
    // Lower both the reservation size and limits; do not re-price past work.
    std::fs::write(&path, "context_tokens=512\nmax_output_tokens=128\nlife_tokens_per_active_hour=1024\nhost_tokens_per_wall_hour=1024\n").unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let status = store.inspect_status(&owner(), &life.id).await.unwrap();
    assert_eq!(status["budget"]["reserved"], 1024);
    assert_eq!(status["budget"]["remaining"], 0);
    assert_eq!(status["inference_limits"]["context_tokens"], 512);
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        1024
    );
    store.close().await;
    drop(store);
    std::fs::write(&path, "context_tokens=512\nmax_output_tokens=128\nlife_tokens_per_active_hour=2048\nhost_tokens_per_wall_hour=2048\n").unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(
        store
            .inference_request(&job)
            .await
            .unwrap()
            .profile
            .context_tokens,
        512
    );
    assert_eq!(
        store.inspect_host_budget(&owner()).await.unwrap()["reserved"],
        1536
    );
    assert_eq!(
        store.inspect_status(&owner(), &life.id).await.unwrap()["budget"]["reserved"],
        1536
    );
}

#[tokio::test]
async fn invalid_configuration_does_not_initialize_or_mutate_stores() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.toml");
    std::fs::write(&path, "timeout_ms=0").unwrap();
    assert!(matches!(
        Store::open(dir.path()).await,
        Err(Error::Configuration(_))
    ));
    assert!(!dir.path().join("host.sqlite").exists());
    assert!(!dir.path().join("reasoning.key").exists());
    std::fs::write(&path, "").unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store.close().await;
    drop(store);
    std::fs::write(&path, "unknown=1").unwrap();
    assert!(matches!(
        Store::open(dir.path()).await,
        Err(Error::Configuration(_))
    ));
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path()
            .join("lives")
            .join(&life.id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    let epoch: i64 = sqlx::query_scalar("SELECT epoch FROM lifecycle")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(epoch, life.epoch);
}

#[tokio::test]
async fn transient_retry_backoff_survives_pause_restart_and_stops_at_limit() {
    use replicant_engine::inference::InferenceError;
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let first = store.claim().await.unwrap().unwrap();
    store
        .fail_inference(&first, &InferenceError::Timeout)
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    assert_eq!(
        store.inspect_status(&owner(), &life.id).await.unwrap()["work_state"],
        "retry_backoff"
    );
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    store
        .transition(&owner(), &life.id, "resume", "running")
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_millis(1000));
    let second = store.claim().await.unwrap().unwrap();
    assert_eq!(second.receipt_id, first.receipt_id);
    assert_ne!(second.reservation_id, first.reservation_id);
    store
        .fail_inference(&second, &InferenceError::Unavailable)
        .await
        .unwrap();
    clock.advance(Duration::from_millis(1999));
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_millis(1));
    let third = store.claim().await.unwrap().unwrap();
    store
        .fail_inference(&third, &InferenceError::Timeout)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    assert!(store.claim().await.unwrap().is_none());
    let decisions = store
        .inspect_decisions(&owner(), &life.id, 0)
        .await
        .unwrap();
    assert_eq!(decisions.len(), 3);
    assert_eq!(decisions[2]["result"]["failure_count"], 3);
    assert_eq!(decisions[2]["result"]["retry_scheduled"], false);
    // Paused hour rolls the host window, while all three attempts charge this
    // life's same active-hour ledger before the final clock advance.
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path()
            .join("lives")
            .join(&life.id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    let charged: i64 = sqlx::query_scalar("SELECT SUM(reserved_tokens) FROM work_reservations")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(charged, 3 * 32768);
}

#[tokio::test]
async fn earlier_attempt_cannot_mutate_replacement_in_same_epoch() {
    use replicant_engine::inference::InferenceError;
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let old = store.claim().await.unwrap().unwrap();
    store
        .fail_inference(&old, &InferenceError::Timeout)
        .await
        .unwrap();
    clock.advance(Duration::from_secs(1));
    let fresh = store.claim().await.unwrap().unwrap();
    assert_eq!(old.epoch, fresh.epoch);
    assert!(matches!(
        store.finish_scripted(&old).await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store.fail_inference(&old, &InferenceError::Timeout).await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store.inference_request(&old).await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store.capture_reasoning(&old, "v1", "v1", "old").await,
        Err(Error::Stale)
    ));
    store.release(&old).await.unwrap();
    store.finish_scripted(&fresh).await.unwrap();
    let decisions = store
        .inspect_decisions(&owner(), &life.id, 0)
        .await
        .unwrap();
    assert_eq!(decisions.len(), 2);
    assert!(decisions[0]["usage"].is_null());
    assert_eq!(decisions[1]["action_kind"], "send");
}

#[tokio::test]
async fn retry_delay_does_not_block_other_eligible_messages() {
    use replicant_engine::inference::InferenceError;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "first")
        .await
        .unwrap();
    let old = store.claim().await.unwrap().unwrap();
    store
        .fail_inference(&old, &InferenceError::Timeout)
        .await
        .unwrap();
    let receipt = store
        .deliver(&owner(), &life.id, "second", "second")
        .await
        .unwrap();
    let next = store.claim().await.unwrap().unwrap();
    assert_eq!(next.receipt_id, receipt["receipt_id"]);
    store.finish_scripted(&next).await.unwrap();
    assert!(store.claim().await.unwrap().is_none());
}

#[tokio::test]
async fn life_v2_upgrade_recovers_claims_into_attempt_fencing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let life = store.create(&owner(), "a", SEED, "UTC").await.unwrap();
    store
        .deliver(&owner(), &life.id, "m", "hello")
        .await
        .unwrap();
    let old = store.claim().await.unwrap().unwrap();
    store.close().await;
    drop(store);
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite:{}",
        dir.path()
            .join("lives")
            .join(&life.id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("DROP TABLE inbox_attempts; PRAGMA user_version = 2;")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    let recovered = store.claim().await.unwrap().unwrap();
    assert_eq!(old.receipt_id, recovered.receipt_id);
    assert!(matches!(
        store.finish_scripted(&old).await,
        Err(Error::Stale)
    ));
    store.finish_scripted(&recovered).await.unwrap();
}
