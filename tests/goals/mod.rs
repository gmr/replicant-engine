use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, GoalChange, Response, Usage},
    policy::Action,
    reading_demo::story,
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
async fn create(store: &Store, key: &str) -> String {
    store
        .create(
            &owner(),
            key,
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id
}
fn response(job: &Job, action: Action, goal: Option<GoalChange>, wake: Option<u64>) -> Response {
    Response {
        life_id: job.life_id.clone(),
        epoch: job.epoch as u64,
        decision: Decision {
            relationship: None,
            action,
            goal,
            appraisal: None,
            interruption: None,
            review: None,
            request_dream: false,
            recall_plan: None,
            dream: None,
            note: String::new(),
            next_wake_seconds: wake,
            relationship_dropped: None,
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
fn set(source: &str, ttl: u64) -> GoalChange {
    GoalChange::SetReading {
        encounter_id: source.into(),
        intention: "GOAL_MARKER: reconsider the ending".into(),
        expires_after_seconds: ttl,
    }
}
fn complete(goal: &str, source: &str) -> GoalChange {
    GoalChange::Complete {
        goal_id: goal.into(),
        encounter_id: source.into(),
    }
}
fn read_action() -> Action {
    let w = story();
    Action::Read {
        work_id: w.work_id.clone(),
        revision: w.revision(),
    }
}
async fn first_read(store: &Store, id: &str) -> Job {
    store
        .grant_work(&owner(), id, "grant", &story())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, read_action(), None, None))
        .await
        .unwrap();
    job
}

#[tokio::test]
async fn goals_survive_pause_restart_replay_and_require_a_read_after_creation() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    let read = first_read(&store, &id).await;
    let goal = store.claim().await.unwrap().unwrap();
    for _ in 0..2 {
        store
            .finish_response(
                &goal,
                response(
                    &goal,
                    Action::Wait {},
                    Some(set(&read.receipt_id, 3600)),
                    Some(10),
                ),
            )
            .await
            .unwrap();
    }
    let snapshot = store.inspect_goals(&owner(), &id).await.unwrap();
    assert_eq!(snapshot["items"].as_array().unwrap().len(), 1);
    clock.advance(Duration::from_secs(5));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    assert_eq!(snapshot, store.inspect_goals(&owner(), &id).await.unwrap());
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(snapshot, store.inspect_goals(&owner(), &id).await.unwrap());
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(5));
    let reread = store.claim().await.unwrap().unwrap();
    assert!(
        store
            .inference_request(&reread)
            .await
            .unwrap()
            .prompt
            .contains("GOAL_MARKER")
    );
    assert!(matches!(
        store
            .finish_response(
                &reread,
                response(
                    &reread,
                    Action::Wait {},
                    Some(complete(&goal.receipt_id, &read.receipt_id)),
                    None
                )
            )
            .await,
        Err(Error::Invalid)
    ));
    store
        .finish_response(&reread, response(&reread, read_action(), None, None))
        .await
        .unwrap();
    let done = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &done,
            response(
                &done,
                Action::Wait {},
                Some(complete(&goal.receipt_id, &reread.receipt_id)),
                None,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"][0]["status"],
        "completed"
    );
    store
        .deliver(&owner(), &id, "new-goal", "again")
        .await
        .unwrap();
    let new = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &new,
            response(
                &new,
                Action::Wait {},
                Some(set(&read.receipt_id, 3600)),
                Some(1),
            ),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(1));
    let next = store.claim().await.unwrap().unwrap();
    // A real reread that predates this goal cannot complete it.
    assert!(matches!(
        store
            .finish_response(
                &next,
                response(
                    &next,
                    Action::Wait {},
                    Some(complete(&new.receipt_id, &reread.receipt_id)),
                    None
                )
            )
            .await,
        Err(Error::Invalid)
    ));
    store
        .finish_response(
            &next,
            response(
                &next,
                Action::Wait {},
                Some(GoalChange::Abandon {
                    goal_id: new.receipt_id.clone(),
                    reason: "No longer useful".into(),
                }),
                None,
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"][0]["status"],
        "abandoned"
    );
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn expiry_is_read_only_until_housekeeping_and_cancels_wakes_even_without_budget() {
    for (ttl, elapsed) in [(10, 10), (604800, 60 * 3600)] {
        let root = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        std::fs::write(
            root.path().join("engine.toml"),
            "life_tokens_per_active_hour = 65536\nhost_tokens_per_wall_hour = 65536\n",
        )
        .unwrap();
        let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let id = create(&store, "a").await;
        let read = first_read(&store, &id).await;
        let goal = store.claim().await.unwrap().unwrap();
        store
            .finish_response(
                &goal,
                response(
                    &goal,
                    Action::Wait {},
                    Some(set(&read.receipt_id, ttl)),
                    Some(5),
                ),
            )
            .await
            .unwrap();
        let seq = store.get(&owner(), &id).await.unwrap().sequence;
        clock.advance(Duration::from_secs(elapsed));
        let view = store.inspect_goals(&owner(), &id).await.unwrap();
        assert_eq!(view["items"][0]["status"], "expired");
        assert_eq!(view["items"][0]["persisted_status"], "active");
        assert_eq!(seq, store.get(&owner(), &id).await.unwrap().sequence);
        assert!(store.claim().await.unwrap().is_none());
        assert_eq!(
            store.inspect_goals(&owner(), &id).await.unwrap()["items"][0]["persisted_status"],
            "expired"
        );
        assert!(
            store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null()
        );
        let events = store.events(&owner(), &id, 0).await.unwrap();
        assert_eq!(
            events.iter().filter(|e| e.kind == "work_reserved").count(),
            2
        );
        assert_eq!(events.iter().filter(|e| e.kind == "goal_closed").count(), 1);
        store.close().await;
    }
}

#[tokio::test]
async fn expired_goal_fences_inflight_read_and_releases_its_queue_slot() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    let read = first_read(&store, &id).await;
    let goal = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &goal,
            response(
                &goal,
                Action::Wait {},
                Some(set(&read.receipt_id, 10)),
                Some(5),
            ),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(5));
    let old = store.claim().await.unwrap().unwrap();
    clock.advance(Duration::from_secs(5));
    assert!(matches!(
        store
            .finish_response(&old, response(&old, read_action(), None, None))
            .await,
        Err(Error::Stale)
    ));
    assert!(store.claim().await.unwrap().is_none());
    store.release(&old).await.unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["queue"]["processing"],
        0
    );
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "work_read")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn revocation_and_foreign_evidence_cannot_complete_or_reveal_a_goal() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    let read = first_read(&store, &id).await;
    let goal = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &goal,
            response(
                &goal,
                Action::Wait {},
                Some(set(&read.receipt_id, 3600)),
                Some(60),
            ),
        )
        .await
        .unwrap();
    let participant = Principal {
        role: Role::Participant,
        life_scope: id.clone(),
        ..owner()
    };
    assert!(matches!(
        store.inspect_goals(&participant, &id).await,
        Err(Error::Denied)
    ));
    assert!(
        !store
            .events(&participant, &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.payload.to_string().contains("GOAL_MARKER"))
    );
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    let b = create(&store, "b").await;
    let foreign = store.claim().await.unwrap().unwrap();
    assert!(matches!(
        store
            .finish_response(
                &foreign,
                response(
                    &foreign,
                    Action::Wait {},
                    Some(set(&read.receipt_id, 3600)),
                    None
                )
            )
            .await,
        Err(Error::Invalid)
    ));
    assert!(matches!(
        store
            .finish_response(
                &foreign,
                response(
                    &foreign,
                    Action::Wait {},
                    Some(complete(&goal.receipt_id, &read.receipt_id)),
                    None
                )
            )
            .await,
        Err(Error::Conflict)
    ));
    let observer = Principal {
        role: Role::Observer,
        life_scope: b,
        ..owner()
    };
    assert!(matches!(
        store.inspect_goals(&observer, &id).await,
        Err(Error::Denied)
    ));
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert_eq!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"][0]["status"],
        "revoked"
    );
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null());
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "next", "continue")
        .await
        .unwrap();
    let next = store.claim().await.unwrap().unwrap();
    assert_eq!(next.life_id, id);
    assert!(
        !store
            .inference_request(&next)
            .await
            .unwrap()
            .prompt
            .contains("GOAL_MARKER")
    );
    store.close().await;
}

#[tokio::test]
async fn migration_and_failed_goal_audit_preserve_atomic_creation_and_duplicate_limits() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    let read = first_read(&store, &id).await;
    store.close().await;
    drop(store);
    let url = format!(
        "sqlite://{}",
        root.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    );
    let db = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::raw_sql("DROP TABLE goals; PRAGMA user_version = 8;")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let store = Store::open(root.path()).await.unwrap();
    assert!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let goal = store.claim().await.unwrap().unwrap();
    let db = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::raw_sql("CREATE TRIGGER fail_goal BEFORE INSERT ON events WHEN NEW.event_kind = 'goal_created' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").execute(&db).await.unwrap();
    let seq = store.get(&owner(), &id).await.unwrap().sequence;
    assert!(
        store
            .finish_response(
                &goal,
                response(
                    &goal,
                    Action::Wait {},
                    Some(set(&read.receipt_id, 3600)),
                    Some(60)
                )
            )
            .await
            .is_err()
    );
    assert_eq!(seq, store.get(&owner(), &id).await.unwrap().sequence);
    assert!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    sqlx::query("DROP TRIGGER fail_goal")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    store
        .finish_response(
            &goal,
            response(
                &goal,
                Action::Wait {},
                Some(set(&read.receipt_id, 3600)),
                Some(60),
            ),
        )
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "duplicate", "again")
        .await
        .unwrap();
    let duplicate = store.claim().await.unwrap().unwrap();
    assert!(matches!(
        store
            .finish_response(
                &duplicate,
                response(
                    &duplicate,
                    Action::Wait {},
                    Some(set(&read.receipt_id, 3600)),
                    None
                )
            )
            .await,
        Err(Error::Conflict)
    ));
    store.close().await;
}

#[tokio::test]
async fn goal_capacity_and_invalid_updates_are_bounded_without_partial_effects() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("engine.toml"),
        "life_tokens_per_active_hour = 1048576\nhost_tokens_per_wall_hour = 1048576\n",
    )
    .unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    for n in 0..9 {
        let mut work = story();
        work.work_id = format!("work-{n}");
        store
            .grant_work(&owner(), &id, &format!("grant-{n}"), &work)
            .await
            .unwrap();
        let read = store.claim().await.unwrap().unwrap();
        store
            .finish_response(
                &read,
                response(
                    &read,
                    Action::Read {
                        work_id: work.work_id.clone(),
                        revision: work.revision(),
                    },
                    None,
                    None,
                ),
            )
            .await
            .unwrap();
        let goal = store.claim().await.unwrap().unwrap();
        if n == 0 {
            for (text, ttl) in [
                ("".into(), 1),
                ("x".repeat(513), 1),
                ("valid".into(), 0),
                ("valid".into(), 604801),
            ] {
                let change = GoalChange::SetReading {
                    encounter_id: read.receipt_id.clone(),
                    intention: text,
                    expires_after_seconds: ttl,
                };
                assert!(matches!(
                    store
                        .finish_response(
                            &goal,
                            response(&goal, Action::Wait {}, Some(change), None)
                        )
                        .await,
                    Err(Error::Invalid)
                ));
            }
        }
        let result = store
            .finish_response(
                &goal,
                response(
                    &goal,
                    Action::Wait {},
                    Some(set(&read.receipt_id, 3600)),
                    None,
                ),
            )
            .await;
        if n < 8 {
            result.unwrap();
        } else {
            assert!(matches!(result, Err(Error::Overloaded)));
        }
    }
    assert_eq!(
        store.inspect_goals(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "goal_created")
            .count(),
        8
    );
    store.close().await;
}
