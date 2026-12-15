use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, MemoryRating, Response, SleepReview, Usage},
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
fn response(job: &Job, action: Action) -> Response {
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
            action,
            note: String::new(),
            next_wake_seconds: None,
            relationship_dropped: None,
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn setup(store: &Store, count: usize) -> (String, Vec<String>) {
    let id = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let mut encounters = Vec::new();
    for _ in 0..count {
        let job = store.claim().await.unwrap().unwrap();
        encounters.push(job.receipt_id.clone());
        store
            .finish_response(
                &job,
                response(
                    &job,
                    Action::Read {
                        work_id: story().work_id,
                        revision: story().revision(),
                    },
                ),
            )
            .await
            .unwrap();
    }
    (id, encounters)
}
async fn sleep(store: &Store) {
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: 8 * 3600,
                },
            ),
        )
        .await
        .unwrap();
}
async fn review(store: &Store, job: &Job, ratings: &[(&str, f64)]) -> Response {
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "sleep_review");
    assert!(prompt.get("reading").is_none());
    assert!(prompt.get("message").is_none());
    assert!(prompt.get("goals").is_none());
    let mut output = response(job, Action::Wait {});
    output.decision.review = Some(SleepReview {
        development: None,
        cycle_id: prompt["sleep_review"]["cycle_id"].as_str().unwrap().into(),
        ratings: ratings
            .iter()
            .map(|(id, importance)| MemoryRating {
                encounter_id: (*id).into(),
                importance: *importance,
                reason: "The encountered work changed what I want to revisit.".into(),
            })
            .collect(),
    });
    output
}

#[tokio::test]
async fn sleep_review_promotes_defers_and_fades_without_refreshing_strength() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 3).await;
    clock.advance(Duration::from_secs(12 * 3600));
    sleep(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let output = review(
        &store,
        &job,
        &[
            (&encounters[0], 0.8),
            (&encounters[1], 0.45),
            (&encounters[2], 0.1),
        ],
    )
    .await;
    store.finish_response(&job, output).await.unwrap();
    let output = review_replay(&job, &encounters[0]);
    store.finish_response(&job, output).await.unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
    let items = memories["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for (encounter, stage) in [
        (&encounters[0], "long_term"),
        (&encounters[1], "short_term"),
    ] {
        let item = items
            .iter()
            .find(|m| m["encounter_id"] == *encounter)
            .unwrap();
        assert_eq!(item["stage"], stage);
        assert_eq!(item["strength"], 0.5);
    }
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(720 * 3600));
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let items = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert_eq!(items["items"].as_array().unwrap().len(), 1);
    assert_eq!(items["items"][0]["encounter_id"], encounters[0]);
    assert_eq!(items["items"][0]["strength"], 0.25);
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "memory_reviewed")
            .count(),
        3
    );
    assert!(
        events
            .iter()
            .any(|e| e.kind == "work_read" && e.payload["encounter_id"] == encounters[2])
    );
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store.close().await;
}
fn review_replay(job: &Job, encounter: &str) -> Response {
    // The completed receipt is idempotent; no second rating can be applied.
    let mut output = response(job, Action::Wait {});
    output.decision.review = Some(SleepReview {
        development: None,
        cycle_id: "ignored-replay".into(),
        ratings: vec![MemoryRating {
            encounter_id: encounter.into(),
            importance: 0.0,
            reason: "ignored".into(),
        }],
    });
    output
}

#[tokio::test]
async fn interrupted_review_is_fenced_and_pending_memory_returns_next_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 1).await;
    sleep(&store).await;
    let old = store.claim().await.unwrap().unwrap();
    let late = review(&store, &old, &[(&encounters[0], 0.8)]).await;
    // Even the assessed fixture send is forbidden during a sleep review.
    let send = response(
        &old,
        replicant_engine::inference::fixture_decision("creator").action,
    );
    assert!(matches!(
        store.finish_response(&old, send).await,
        Err(Error::Rejected(r)) if r.code == "sleep_task.forbidden_action"
    ));
    let mut interrupted = response(&old, Action::Wait {});
    interrupted.decision.interruption = Some(replicant_engine::inference::InterruptionAppraisal {
        cycle_id: "any".into(),
        welcome: 0.0,
    });
    assert!(matches!(
        store.finish_response(&old, interrupted).await,
        Err(Error::Rejected(r)) if r.code == "sleep_task.forbidden_field:interruption"
    ));
    clock.advance(Duration::from_secs(2 * 3600));
    store
        .deliver(&owner(), &id, "interrupt", "Are you up?")
        .await
        .unwrap();
    assert!(matches!(
        store.finish_response(&old, late).await,
        Err(Error::Stale)
    ));
    sleep(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let output = review(&store, &job, &[(&encounters[0], 0.8)]).await;
    store.finish_response(&job, output).await.unwrap();
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "memory_reviewed")
            .count(),
        1
    );
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["work_state"],
        "asleep"
    );
    store.close().await;
}

#[tokio::test]
async fn claimed_review_survives_restart_but_rejects_old_attempt_and_invented_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 1).await;
    sleep(&store).await;
    let old = store.claim().await.unwrap().unwrap();
    let late = review(&store, &old, &[(&encounters[0], 0.8)]).await;
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.receipt_id, old.receipt_id);
    assert!(matches!(
        store.finish_response(&old, late).await,
        Err(Error::Stale)
    ));
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let invented = review(&store, &job, &[("not-an-encounter", 0.8)]).await;
    assert!(matches!(
        store.finish_response(&job, invented).await,
        Err(Error::Rejected(r)) if r.code == "review.rating.encounter_not_in_batch"
            && r.field == "review.ratings[].encounter_id"
    ));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    let output = review(&store, &job, &[(&encounters[0], 0.8)]).await;
    clock.advance(Duration::from_secs(8 * 3600));
    assert!(matches!(
        store.finish_response(&job, output).await,
        Err(Error::Stale)
    ));
    assert!(store.inference_request(&job).await.is_err());
    let wake = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&wake, response(&wake, Action::Wait {}))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["sleep"]["wake_reason"],
        "completed"
    );
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "memory_reviewed")
            .count(),
        0
    );
    store.close().await;
}

#[tokio::test]
async fn repeated_deferral_fades_after_three_cycles_without_fresh_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 1).await;
    for cycle in 0..4 {
        sleep(&store).await;
        let job = store.claim().await.unwrap().unwrap();
        let output = review(&store, &job, &[(&encounters[0], 0.45)]).await;
        store.finish_response(&job, output).await.unwrap();
        let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
        assert_eq!(
            memories["items"].as_array().unwrap().len(),
            if cycle == 3 { 0 } else { 1 }
        );
        clock.advance(Duration::from_secs(8 * 3600));
    }
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "memory_reviewed")
            .count(),
        4
    );
    store.close().await;
}

#[tokio::test]
async fn rapid_nap_and_wake_cycles_cannot_fade_a_middling_memory() {
    let dir = tempfile::tempdir().unwrap();
    // Many short cycles in one active hour need more than the default budget.
    std::fs::write(
        dir.path().join("engine.toml"),
        "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 1).await;
    for (cycle, importance) in [0.30, 0.69, 0.5, 0.4, 0.6].into_iter().enumerate() {
        store
            .deliver(&owner(), &id, &format!("nap-{cycle}"), "Time to rest")
            .await
            .unwrap();
        let job = store.claim().await.unwrap().unwrap();
        let nap = response(
            &job,
            Action::Sleep {
                duration_seconds: 3600,
            },
        );
        store.finish_response(&job, nap).await.unwrap();
        // Only the first nap reviews the encounter; later naps come too soon.
        match store.claim().await.unwrap() {
            Some(job) if cycle == 0 => {
                let output = review(&store, &job, &[(&encounters[0], importance)]).await;
                store.finish_response(&job, output).await.unwrap();
            }
            Some(_) => panic!("cycle {cycle} reviewed a recently reviewed encounter"),
            None => assert!(cycle > 0),
        }
        clock.advance(Duration::from_secs(10 * 60));
        store
            .deliver(&owner(), &id, &format!("wake-{cycle}"), "Wake up")
            .await
            .unwrap();
        // Waking can queue more than the message; answer everything with wait.
        while let Some(job) = store.claim().await.unwrap() {
            store
                .finish_response(&job, response(&job, Action::Wait {}))
                .await
                .unwrap();
        }
    }
    let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert_eq!(memories["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "memory_reviewed")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn review_batch_is_bounded_and_revocation_fences_pending_results() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "life_tokens_per_active_hour = 1048576\nhost_tokens_per_wall_hour = 1048576\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 9).await;
    sleep(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["sleep_review"]["items"].as_array().unwrap().len(), 8);
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    for ratings in [
        vec![(&encounters[8][..], 0.8)],
        vec![(&encounters[0][..], 0.8), (&encounters[0][..], 0.2)],
        vec![(&encounters[0][..], 1.1)],
    ] {
        let invalid = review(&store, &job, &ratings).await;
        assert!(matches!(
            store.finish_response(&job, invalid).await,
            Err(Error::Rejected(_))
        ));
        assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    }
    let late = review(&store, &job, &[(&encounters[0], 0.8)]).await;
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(matches!(
        store.finish_response(&job, late).await,
        Err(Error::Stale)
    ));
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert!(
        prompt["sleep_review"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["sleep_review"]["status"],
        "deferred"
    );
    store.close().await;
}

#[tokio::test]
async fn schema_twelve_migration_preserves_encounter_age_without_reinforcement() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounters) = setup(&store, 1).await;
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
    sqlx::raw_sql("DROP TABLE sleep_review_items; DROP TABLE sleep_reviews; DROP TABLE memory_state; PRAGMA user_version = 12;").execute(&pool).await.unwrap();
    pool.close().await;
    clock.advance(Duration::from_secs(12 * 3600));
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert_eq!(memories["items"][0]["strength"], 0.5);
    assert_eq!(memories["items"][0]["stage"], "short_term");
    sleep(&store).await;
    let job = store.claim().await.unwrap().unwrap();
    let output = review(&store, &job, &[(&encounters[0], 0.8)]).await;
    store.finish_response(&job, output).await.unwrap();
    assert_eq!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"][0]["strength"],
        0.5
    );
    store.close().await;
}

#[tokio::test]
async fn delayed_read_result_cannot_reintroduce_expired_source_text() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    setup(&store, 1).await;
    let job = store.claim().await.unwrap().unwrap();
    clock.advance(Duration::from_secs(96 * 3600));
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert!(prompt["reading"]["read_result"].is_null());
    assert!(prompt["reading"]["memories"].as_array().unwrap().is_empty());
    assert!(!prompt.to_string().contains("Every evening, Iona"));
    store.close().await;
}
