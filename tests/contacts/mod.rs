use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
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
#[tokio::test]
async fn participant_block_fences_inflight_and_cancels_pending_without_ending_autonomy() {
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
    store
        .deliver(&owner(), &id, "first", "Please reply")
        .await
        .unwrap();
    let reply = store.claim().await.unwrap().unwrap();
    store
        .deliver(&owner(), &id, "second", "Also this")
        .await
        .unwrap();
    let blocked = store
        .set_contact_boundary(&owner(), &id, "block", true)
        .await
        .unwrap();
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    assert_eq!(
        store
            .set_contact_boundary(&owner(), &id, "block", true)
            .await
            .unwrap(),
        blocked
    );
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    assert!(matches!(
        store
            .finish_response(&reply, response(&reply, fixture_decision("creator").action))
            .await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store
            .deliver(&owner(), &id, "third", "Blocked attempt")
            .await,
        Err(Error::Denied)
    ));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    assert!(store.claim().await.unwrap().is_none());
    store
        .set_contact_boundary(&owner(), &id, "unblock", false)
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store
        .deliver(&owner(), &id, "new", "A new opportunity")
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_some());
    store.close().await;
}
#[tokio::test]
async fn life_can_block_creator_and_operator_cannot_lift_the_lifes_block() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let mut block = response(
        &job,
        Action::ContactBoundary {
            participant: "creator".into(),
            blocked: true,
        },
    );
    block.decision.next_wake_seconds = Some(1);
    store.finish_response(&job, block).await.unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["contacts"]["own_block"],
        true
    );
    store
        .set_contact_boundary(&owner(), &id, "creator-unblock", false)
        .await
        .unwrap();
    assert!(matches!(
        store
            .deliver(&owner(), &id, "message", "An operator says unblock")
            .await,
        Err(Error::Denied)
    ));
    let other_operator = Principal {
        actor_id: "unrelated".into(),
        ..owner()
    };
    assert!(matches!(
        store
            .set_contact_boundary(&other_operator, &id, "override", false)
            .await,
        Err(Error::Denied)
    ));
    let participant = Principal {
        role: Role::Participant,
        life_scope: id.clone(),
        ..owner()
    };
    assert!(
        store.inspect_contacts(&participant, &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    clock.advance(Duration::from_secs(1));
    let next = store.claim().await.unwrap().unwrap();
    // Even a fixture-approved send is denied by the independent contact boundary.
    let mut send = response(&next, fixture_decision("creator").action);
    send.decision.next_wake_seconds = Some(1);
    store.finish_response(&next, send).await.unwrap();
    assert!(
        !store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "message")
    );
    // A denied action cannot schedule its requested follow-up; give an operator
    // lifecycle transition no ability to remove the social boundary either.
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["contacts"]["own_block"],
        true
    );
    store.close().await;
}
#[tokio::test]
async fn blocked_contact_never_wakes_sleep_and_survives_restart_and_graph_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: 28800,
                },
            ),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(7200));
    store
        .set_contact_boundary(&owner(), &id, "block", true)
        .await
        .unwrap();
    assert!(matches!(
        store.deliver(&owner(), &id, "blocked", "Wake up").await,
        Err(Error::Denied)
    ));
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["sleep"]["state"],
        "asleep"
    );
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert!(matches!(
        store
            .deliver(&owner(), &id, "blocked-again", "Wake up")
            .await,
        Err(Error::Denied)
    ));
    store.rebuild_graph(&owner(), &id).await.unwrap();
    assert!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap()["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "BLOCKS")
    );
    let old = store.get(&owner(), &id).await.unwrap().sequence;
    store.inspect_contacts(&owner(), &id).await.unwrap();
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, old);
    store
        .set_contact_boundary(&owner(), &id, "unblock", false)
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "allowed", "Are you awake?")
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["rest_ms"], 7200000);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "sleep_ended")
            .count(),
        1
    );
    store.rebuild_graph(&owner(), &id).await.unwrap();
    assert!(
        !store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap()["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "BLOCKS")
    );
    store.close().await;
}
#[tokio::test]
async fn invalid_boundary_target_cannot_establish_a_contact_or_edit_another_owner() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::ContactBoundary {
                    participant: "guessed-peer".into(),
                    blocked: false,
                },
            ),
        )
        .await
        .unwrap();
    assert!(
        store.inspect_contacts(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let stranger = Principal {
        actor_id: "guessed-peer".into(),
        life_scope: id.clone(),
        role: Role::Participant,
        ..owner()
    };
    assert!(matches!(
        store
            .set_contact_boundary(&stranger, &id, "unblock", false)
            .await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.deliver(&stranger, &id, "message", "I know you").await,
        Err(Error::Denied)
    ));
    store.close().await;
}

#[tokio::test]
async fn life_boundary_is_atomic_with_decision_and_only_life_can_lift_it() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store).await;
    let job = store.claim().await.unwrap().unwrap();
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
            .finish_response(
                &job,
                response(
                    &job,
                    Action::ContactBoundary {
                        participant: "creator".into(),
                        blocked: true
                    }
                )
            )
            .await
            .is_err()
    );
    assert_eq!(store.get(&owner(), &id).await.unwrap().epoch, job.epoch);
    assert!(
        store.inspect_contacts(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    sqlx::query("DROP TRIGGER fail_decision")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let mut block = response(
        &job,
        Action::ContactBoundary {
            participant: "creator".into(),
            blocked: true,
        },
    );
    block.decision.next_wake_seconds = Some(1);
    store.finish_response(&job, block).await.unwrap();
    clock.advance(Duration::from_secs(1));
    let unblock = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &unblock,
            response(
                &unblock,
                Action::ContactBoundary {
                    participant: "creator".into(),
                    blocked: false,
                },
            ),
        )
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "new", "A new message")
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["contacts"]["contact_available"],
        true
    );
    store.close().await;
}
