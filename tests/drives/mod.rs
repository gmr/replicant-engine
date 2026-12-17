use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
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
fn response(job: &Job, action: Action) -> Response {
    let mut decision = fixture_decision("creator");
    decision.action = action;
    Response {
        life_id: job.life_id.clone(),
        epoch: job.epoch as u64,
        decision,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn needs(store: &Store, id: &str) -> Value {
    store.inspect_status(&owner(), id).await.unwrap()["drives"]["needs"].clone()
}
fn close(actual: &Value, expected: f64) {
    assert!(
        (actual.as_f64().unwrap() - expected).abs() < 1e-9,
        "{actual} != {expected}"
    );
}
async fn message(store: &Store, id: &str, key: &str) -> Job {
    store
        .deliver(&owner(), id, key, "A private message")
        .await
        .unwrap();
    store.claim().await.unwrap().unwrap()
}
#[tokio::test]
async fn needs_are_separate_from_sensitivities_project_time_once_and_freeze_when_paused() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let initial = needs(&store, &id).await;
    close(&initial["connection"]["unmet_need"], 0.5);
    let job = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["drives"].as_object().unwrap().len(), 6);
    assert!(
        prompt["drives"]
            .as_object()
            .unwrap()
            .values()
            .all(Value::is_string)
    );
    assert!(!prompt.to_string().contains("sensitivity"));
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    let later = needs(&store, &id).await;
    close(&later["connection"]["unmet_need"], 0.5 + 1.0 / 3.0);
    close(&later["expression"]["unmet_need"], 1.0);
    close(&later["autonomy"]["unmet_need"], 0.75);
    close(
        &later["connection"]["pressure"],
        later["connection"]["unmet_need"].as_f64().unwrap()
            * initial["connection"]["sensitivity"].as_f64().unwrap(),
    );
    assert_eq!(needs(&store, &id).await, later);
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    assert_eq!(needs(&store, &id).await, later);
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(needs(&store, &id).await, later);
    store.close().await;
}
#[tokio::test]
async fn only_completed_exchange_satisfies_connection_and_replay_hold_stale_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&store).await;
    let first = store.claim().await.unwrap().unwrap();
    // A proactive fixture send without an incoming message is not an exchange.
    store
        .finish_response(&first, response(&first, fixture_decision("creator").action))
        .await
        .unwrap();
    let initial = needs(&store, &id).await;
    let ignored = message(&store, &id, "ignored").await;
    store
        .finish_response(&ignored, response(&ignored, Action::Wait {}))
        .await
        .unwrap();
    assert_eq!(needs(&store, &id).await, initial);
    let answered = message(&store, &id, "answered").await;
    let reply = response(&answered, fixture_decision("creator").action);
    store
        .finish_response(
            &answered,
            response(&answered, fixture_decision("creator").action),
        )
        .await
        .unwrap();
    let after = needs(&store, &id).await;
    close(&after["connection"]["unmet_need"], 0.3);
    // A reply does not make a life tired. Only time awake does.
    close(&after["rest"]["unmet_need"], 0.0);
    assert_eq!(
        after["connection"]["sensitivity"],
        initial["connection"]["sensitivity"]
    );
    store.finish_response(&answered, reply).await.unwrap();
    assert_eq!(needs(&store, &id).await, after);
    let held = message(&store, &id, "held").await;
    store
        .finish_response(
            &held,
            response(
                &held,
                Action::Send {
                    recipient: "creator".into(),
                    body: "Unassessed disclosure".into(),
                },
            ),
        )
        .await
        .unwrap();
    assert_eq!(needs(&store, &id).await, after);
    let stale = message(&store, &id, "stale").await;
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(&stale, response(&stale, fixture_decision("creator").action))
            .await,
        Err(Error::Stale)
    ));
    assert_eq!(needs(&store, &id).await, after);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "drives_updated")
            .count(),
        1
    );
    store.close().await;
}
#[tokio::test]
async fn authored_work_satisfies_expression_and_revision_mastery_only_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let first = store.claim().await.unwrap().unwrap();
    let mut draft = response(
        &first,
        Action::Create {
            title: "A fragment".into(),
            body: "Words in a private notebook.".into(),
            inspirations: vec![],
        },
    );
    draft.decision.next_wake_seconds = Some(1);
    store.finish_response(&first, draft).await.unwrap();
    store
        .finish_response(&first, response(&first, Action::Wait {}))
        .await
        .unwrap();
    let created = needs(&store, &id).await;
    close(&created["expression"]["unmet_need"], 0.3);
    close(&created["autonomy"]["unmet_need"], 0.4);
    close(&created["mastery"]["unmet_need"], 0.5);
    let drafts = store.inspect_drafts(&owner(), &id, None).await.unwrap();
    let revision = drafts["items"][0]["revision"].as_str().unwrap().to_owned();
    clock.advance(Duration::from_secs(1));
    let second = store.claim().await.unwrap().unwrap();
    let before = needs(&store, &id).await;
    let revised = response(
        &second,
        Action::Revise {
            draft_id: first.receipt_id.clone(),
            base_revision: revision,
            title: "A fragment".into(),
            body: "Revised words in a private notebook.".into(),
            inspirations: vec![],
        },
    );
    store.finish_response(&second, revised).await.unwrap();
    let after = needs(&store, &id).await;
    close(
        &after["expression"]["unmet_need"],
        before["expression"]["unmet_need"].as_f64().unwrap() - 0.1,
    );
    close(
        &after["mastery"]["unmet_need"],
        before["mastery"]["unmet_need"].as_f64().unwrap() - 0.1,
    );
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(needs(&store, &id).await, after);
    store.close().await;
}
#[tokio::test]
async fn schema_17_upgrade_initializes_needs_without_inventing_prior_activity() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    clock.advance(Duration::from_secs(86400));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("DROP TABLE current_needs; PRAGMA user_version = 17;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    close(&needs(&store, &id).await["expression"]["unmet_need"], 0.5);
    assert!(
        !store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "drives_updated")
    );
    store.close().await;
}

#[tokio::test]
async fn failed_decision_commit_rolls_back_activity_satisfaction_and_rest_cost() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&store).await;
    let first = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&first, response(&first, Action::Wait {}))
        .await
        .unwrap();
    let job = message(&store, &id, "reply").await;
    let before = needs(&store, &id).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER fail_decision BEFORE INSERT ON decisions BEGIN SELECT RAISE(ABORT, 'injected failure'); END").execute(&pool).await.unwrap();
    assert!(
        store
            .finish_response(&job, response(&job, fixture_decision("creator").action))
            .await
            .is_err()
    );
    assert_eq!(needs(&store, &id).await, before);
    assert!(
        !store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "drives_updated")
    );
    sqlx::query("DROP TRIGGER fail_decision")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    store
        .finish_response(&job, response(&job, fixture_decision("creator").action))
        .await
        .unwrap();
    close(&needs(&store, &id).await["connection"]["unmet_need"], 0.3);
    store.close().await;
}
