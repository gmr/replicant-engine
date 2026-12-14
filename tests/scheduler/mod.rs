use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    daemon::App,
    inference::{Decision, Response, Usage},
    policy::Action,
};
use std::{sync::Arc, time::Duration};

fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
fn response(job: &Job, seconds: Option<u64>) -> Response {
    Response {
        life_id: job.life_id.clone(),
        epoch: job.epoch as u64,
        decision: Decision {
            action: Action::Wait {},
            note: "private note".into(),
            next_wake_seconds: seconds,
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn input(store: &Store, id: &str, key: &str) -> Job {
    store.deliver(&owner(), id, key, "hello").await.unwrap();
    store.claim().await.unwrap().unwrap()
}
async fn create(store: &Store) -> String {
    store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn follow_up_survives_pause_restart_and_duplicate_completion_then_worker_chooses_silence() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = input(&store, &id, "message").await;
    store
        .finish_response(&job, response(&job, Some(10)))
        .await
        .unwrap();
    store
        .finish_response(&job, response(&job, Some(10)))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(100));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(6));
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(1));
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    for _ in 0..3 {
        let status = store.inspect_status(&owner(), &id).await.unwrap();
        assert_eq!(status["next_wake_active_ms"], 10000);
        assert_eq!(status["work_state"], "queued");
    }
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    // No HTTP client is connected. The daemon itself consumes the due intention.
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if store
                .inspect_decisions(&owner(), &id, 0)
                .await
                .unwrap()
                .len()
                == 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    app.shutdown.cancel();
    worker.await.unwrap();
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "wake").count(), 1);
    assert_eq!(
        events.iter().filter(|e| e.kind == "wake_scheduled").count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["work_state"], "idle");
    assert!(status["next_wake_active_ms"].is_null());
    assert_eq!(status["budget"]["reserved"], 65536);
    assert!(!status.to_string().contains("private note"));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn schedules_coalesce_and_claim_recovery_preserves_one_wake_and_fences_old_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    for (key, seconds) in [("a", 20), ("b", 30), ("c", 10)] {
        let job = input(&store, &id, key).await;
        store
            .finish_response(&job, response(&job, Some(seconds)))
            .await
            .unwrap();
    }
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"],
        10000
    );
    clock.advance(Duration::from_secs(10));
    let old = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&old).await.unwrap().prompt;
    let context: serde_json::Value = serde_json::from_str(&prompt).unwrap();
    assert_eq!(context["wake"]["kind"], "scheduled");
    assert!(context.get("message").is_none());
    assert!(!prompt.contains("private note"));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let current = store.claim().await.unwrap().unwrap();
    assert_eq!(old.receipt_id, current.receipt_id);
    assert!(matches!(
        store.finish_response(&old, response(&old, Some(1))).await,
        Err(Error::Stale)
    ));
    store
        .finish_response(&current, response(&current, None))
        .await
        .unwrap();
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "wake")
            .count(),
        1
    );
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn invalid_or_unapproved_decisions_cannot_schedule_and_removal_cancels_follow_up() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = input(&store, &id, "a").await;
    for seconds in [0, 604801, u64::MAX] {
        assert!(matches!(
            store
                .finish_response(&job, response(&job, Some(seconds)))
                .await,
            Err(Error::Invalid)
        ));
    }
    let mut denied = response(&job, Some(1));
    denied.decision.action = Action::Send {
        recipient: owner().actor_id,
        body: "unassessed content".into(),
    };
    store.finish_response(&job, denied).await.unwrap();
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null());
    let job = input(&store, &id, "b").await;
    store
        .finish_response(&job, response(&job, Some(1)))
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "remove", "removed")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(100));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn due_wakes_obey_host_budget_and_queue_capacity_without_losing_intentions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "host_tokens_per_wall_hour = 32768\nmax_pending_inputs = 1\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = input(&store, &id, "a").await;
    store
        .finish_response(&job, response(&job, Some(1)))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(1));
    assert!(store.claim().await.unwrap().is_none());
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["work_state"],
        "host_budget_exhausted"
    );
    store
        .deliver(&owner(), &id, "b", "queued human message")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    let message = store.claim().await.unwrap().unwrap();
    assert!(
        store
            .inference_request(&message)
            .await
            .unwrap()
            .prompt
            .contains("queued human message")
    );
    store
        .finish_response(&message, response(&message, None))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"],
        1000
    );
    clock.advance(Duration::from_secs(3600));
    let wake = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&wake, response(&wake, None))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn life_v3_migration_keeps_existing_input_and_does_not_invent_first_wake() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = create(&store).await;
    let receipt = store
        .deliver(&owner(), &id, "message", "before upgrade")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    let path = dir.path().join("lives").join(&id).join("life.sqlite");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    sqlx::raw_sql("DROP TABLE scheduled_wakes; DROP TABLE wake_inputs; PRAGMA user_version = 3;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null());
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.receipt_id, receipt["receipt_id"].as_str().unwrap());
    store
        .finish_response(&job, response(&job, Some(10)))
        .await
        .unwrap();
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_number());
    store.close().await;
}
