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
            relationship: None,
            goal: None,
            appraisal: None,
            interruption: None,
            review: None,
            request_dream: false,
            recall_plan: None,
            dream: None,
            action: Action::Wait {},
            note: "private note".into(),
            next_wake_seconds: seconds,
            relationship_dropped: None,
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
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "wake" && e.payload["kind"] == "scheduled")
            .count(),
        1
    );
    assert_eq!(
        events.iter().filter(|e| e.kind == "wake_scheduled").count(),
        2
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
            .filter(|e| e.kind == "wake" && e.payload["kind"] == "scheduled")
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
            Err(Error::Rejected(r)) if r.code == "next_wake_seconds.out_of_range"
        ));
    }
    let mut dream = response(&job, None);
    dream.decision.request_dream = true;
    assert!(matches!(
        store.finish_response(&job, dream).await,
        Err(Error::Rejected(r)) if r.code == "request_dream_without_sleep"
    ));
    let mut usage = response(&job, None);
    usage.usage.input_tokens = usize::MAX / 2;
    assert!(matches!(
        store.finish_response(&job, usage).await,
        Err(Error::Rejected(r)) if r.code == "usage.input_exceeds_window"
            && r.field == "usage.input_tokens"
    ));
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

#[tokio::test]
async fn creation_wakes_without_input_once_after_pause_restart_and_create_replay() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    assert_eq!(id, create(&store).await);
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["next_wake_active_ms"], 0);
    assert_eq!(status["budget"]["reserved"], 0);
    assert_eq!(status["queue"]["pending"], 0);
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    store.events(&owner(), &id, 0).await.unwrap();
    store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(sequence, store.get(&owner(), &id).await.unwrap().sequence);
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(id, create(&store).await);
    assert!(store.claim().await.unwrap().is_none());
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "created");
    assert!(prompt.get("message").is_none());
    store.release(&job).await.unwrap();
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if store.inspect_status(&owner(), &id).await.unwrap()["work_state"] == "idle" {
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
    assert_eq!(events.iter().filter(|e| e.kind == "created").count(), 1);
    assert_eq!(events.iter().filter(|e| e.kind == "wake").count(), 1);
    assert_eq!(
        events.iter().filter(|e| e.kind == "policy_audit").count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 0);
    assert_eq!(id, create(&store).await);
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn first_message_merges_creation_wake_without_losing_burst_or_duplicate_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = create(&store).await;
    let first = store
        .deliver(&owner(), &id, "first", "first message")
        .await
        .unwrap();
    assert_eq!(
        first,
        store
            .deliver(&owner(), &id, "first", "first message")
            .await
            .unwrap()
    );
    store
        .deliver(&owner(), &id, "second", "second message")
        .await
        .unwrap();
    let mut saw_initial = false;
    for _ in 0..2 {
        let job = store.claim().await.unwrap().unwrap();
        let prompt: serde_json::Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        if job.receipt_id == first["receipt_id"].as_str().unwrap() {
            assert_eq!(prompt["wake"]["kind"], "created");
            assert_eq!(prompt["message"], "first message");
            saw_initial = true;
        } else {
            assert!(prompt.get("wake").is_none());
            assert_eq!(prompt["message"], "second message");
        }
        store.finish_scripted(&job).await.unwrap();
    }
    assert!(saw_initial);
    assert!(store.claim().await.unwrap().is_none());
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "wake").count(), 1);
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 4);
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["budget"]["reserved"],
        65536
    );
    store.close().await;
}

#[tokio::test]
async fn creation_wakes_respect_host_limit_and_removal_before_first_claim() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "host_tokens_per_wall_hour = 32768\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&store).await;
    let b = store
        .create(
            &owner(),
            "b",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    let first = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&first, response(&first, None))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let unclaimed = if first.life_id == a { &b } else { &a };
    assert_eq!(
        store.inspect_status(&owner(), unclaimed).await.unwrap()["work_state"],
        "host_budget_exhausted"
    );
    store
        .transition(&owner(), unclaimed, "remove", "removed")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(3600));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn failed_first_wake_insert_rolls_back_creation_and_retry_completes_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = create(&store).await;
    store.close().await;
    drop(store);
    let url = format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    );
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    // Leave an empty initialized life database, as an interrupted create can do.
    sqlx::raw_sql("DELETE FROM scheduled_wakes; DELETE FROM events; DELETE FROM trait_state; DELETE FROM affect; DELETE FROM rest; DELETE FROM bedtime_opportunities; DELETE FROM lifecycle; DELETE FROM identity; CREATE TRIGGER reject_first_wake BEFORE INSERT ON scheduled_wakes BEGIN SELECT RAISE(ABORT, 'injected schedule failure'); END;")
        .execute(&pool).await.unwrap();
    pool.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    assert!(
        store
            .create(
                &owner(),
                "create",
                include_str!("../../examples/mara.toml"),
                "UTC"
            )
            .await
            .is_err()
    );
    assert!(store.list(&owner()).await.unwrap().is_empty());
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    for table in [
        "identity",
        "lifecycle",
        "events",
        "scheduled_wakes",
        "affect",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    sqlx::query("DROP TRIGGER reject_first_wake")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    assert_eq!(id, create(&store).await);
    assert_eq!(id, create(&store).await);
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, None))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn writing_completion_survives_pause_restart_replay_and_can_choose_silence() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let mut written = response(&job, None);
    written.decision.action = Action::Create {
        title: "A quiet page".into(),
        body: "A private first sentence.".into(),
        inspirations: vec![],
    };
    let mut replay = response(&job, None);
    replay.decision = written.decision.clone();
    store.finish_response(&job, written).await.unwrap();
    store.finish_response(&job, replay).await.unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"],
        0
    );
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    store.inspect_drafts(&owner(), &id, None).await.unwrap();
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(60));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    let observation = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&observation).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "draft_completed");
    assert_eq!(prompt["wake"]["cause_id"], job.receipt_id);
    assert_eq!(prompt["drafts"][0]["body"], "A private first sentence.");
    store
        .finish_response(&observation, response(&observation, None))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "wake" && e.payload["kind"] == "draft_completed")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn writing_followup_honors_delay_and_revision_and_wait_does_not_poll() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let mut written = response(&job, Some(30));
    written.decision.action = Action::Create {
        title: "Draft".into(),
        body: "First version.".into(),
        inspirations: vec![],
    };
    store.finish_response(&job, written).await.unwrap();
    clock.advance(Duration::from_secs(29));
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(1));
    let observation = store.claim().await.unwrap().unwrap();
    let draft = store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"][0].clone();
    let mut revision = response(&observation, None);
    revision.decision.action = Action::Revise {
        draft_id: draft["draft_id"].as_str().unwrap().into(),
        base_revision: draft["revision"].as_str().unwrap().into(),
        title: "Draft".into(),
        body: "Second version.".into(),
        inspirations: vec![],
    };
    store.finish_response(&observation, revision).await.unwrap();
    let revised = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&revised).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "draft_completed");
    assert_eq!(prompt["drafts"][0]["body"], "Second version.");
    store
        .finish_response(&revised, response(&revised, None))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(60));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}
