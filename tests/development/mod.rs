use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{
        Decision, Development, MemoryRating, Response, SelfImage, SleepReview, TraitChange,
        TraitTarget, Usage,
    },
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
            action,
            note: String::new(),
            next_wake_seconds: None,
            relationship_dropped: None,
            goal: None,
            appraisal: None,
            interruption: None,
            review: None,
            request_dream: false,
            recall_plan: None,
            dream: None,
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn setup(
    store: &Store,
    clock: &TestClock,
    gap: u64,
    per_day: usize,
) -> (String, Vec<String>, Job) {
    setup_seed(
        store,
        clock,
        gap,
        per_day,
        include_str!("../../examples/mara.toml"),
    )
    .await
}
async fn setup_seed(
    store: &Store,
    clock: &TestClock,
    gap: u64,
    per_day: usize,
    seed: &str,
) -> (String, Vec<String>, Job) {
    let id = store
        .create(&owner(), "create", seed, "UTC")
        .await
        .unwrap()
        .id;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for day in 0..3 {
        if day > 0 {
            clock.advance(Duration::from_secs(gap));
        }
        for _ in 0..per_day {
            let job = store.claim().await.unwrap().unwrap();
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
            ids.push(job.receipt_id);
        }
    }
    let review = sleep(store).await;
    (id, ids, review)
}
async fn sleep(store: &Store) -> Job {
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
    store.claim().await.unwrap().unwrap()
}
fn development(ids: &[String]) -> Development {
    Development {
        supporting: ids.to_vec(),
        conflicting: vec![],
        changes: vec![
            TraitChange {
                target: TraitTarget::Extraversion,
                delta: 0.05,
            },
            TraitChange {
                target: TraitTarget::Curiosity,
                delta: -0.05,
            },
        ],
        self_image: Some(SelfImage {
            body: "I keep returning to stories with uncertain endings.".into(),
            confidence: 0.7,
        }),
        reason: "Repeated voluntary readings over two days.".into(),
    }
}
async fn output(store: &Store, job: &Job, proposal: Development, promote: bool) -> Response {
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(job).await.unwrap().prompt).unwrap();
    let mut result = response(job, Action::Wait {});
    let ratings = if promote {
        proposal
            .supporting
            .iter()
            .map(|id| MemoryRating {
                encounter_id: id.clone(),
                importance: 0.8,
                reason: "Lasting interest".into(),
            })
            .collect()
    } else {
        vec![]
    };
    result.decision.review = Some(SleepReview {
        cycle_id: prompt["sleep_review"]["cycle_id"].as_str().unwrap().into(),
        ratings,
        development: Some(proposal),
    });
    result
}
fn trait_value(status: &serde_json::Value, target: &str) -> f64 {
    status["development"]["traits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["target"] == target)
        .unwrap()["value"]
        .as_f64()
        .unwrap()
}
#[tokio::test]
async fn distinct_experiences_consolidate_bounded_traits_without_rewriting_seed_or_values() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let seed = include_str!("../../examples/mara.toml")
        .replace("extraversion = -0.40", "extraversion = -0.21");
    let (id, ids, job) = setup_seed(&store, &clock, 24 * 3600, 1, &seed).await;
    let result = output(&store, &job, development(&ids), true).await;
    store.finish_response(&job, result).await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert!((trait_value(&status, "extraversion") + 0.16).abs() < 1e-12);
    assert_eq!(trait_value(&status, "curiosity"), 0.75);
    assert_eq!(status["affect"]["curiosity"]["sensitivity"], 0.75);
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let image = store.inspect_self_image(&owner(), &id).await.unwrap();
    assert_eq!(image["items"][0]["supporting"].as_array().unwrap().len(), 3);
    assert_eq!(image["items"][0]["independent_evidence"], false);
    assert!(image["items"][0]["observed_at"].is_string());
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert!((trait_value(&status, "extraversion") + 0.16).abs() < 1e-12);
    assert_eq!(
        store.inspect_self_image(&owner(), &id).await.unwrap(),
        image
    );
    store
        .deliver(&owner(), &id, "wake", "Are you up?")
        .await
        .unwrap();
    let wake = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&wake).await.unwrap().prompt;
    assert!(prompt.contains("I keep returning to stories"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&prompt).unwrap()["interruption"]["social_pull"],
        "balanced"
    );
    assert!(prompt.contains("Respect a confidence"));
    assert!(!prompt.contains("coordinates"));
    assert!(!prompt.contains("-0.16"));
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
    let original: String = sqlx::query_scalar("SELECT original_seed FROM identity")
        .fetch_one(&pool)
        .await
        .unwrap();
    let expanded: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(original, seed);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&expanded).unwrap()["personality"]["coordinates"]
            [0],
        -0.21
    );
    pool.close().await;
    store.rebuild_graph(&owner(), &id).await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap()["lag_events"],
        0
    );
    store.close().await;
}

#[tokio::test]
async fn older_memories_outside_the_batch_support_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, ids, job) = setup(&store, &clock, 24 * 3600, 1).await;
    // Keep all three for long, without a change.
    let mut kept = output(&store, &job, development(&ids), true).await;
    kept.decision.review.as_mut().unwrap().development = None;
    store.finish_response(&job, kept).await.unwrap();
    clock.advance(Duration::from_secs(8 * 3600));
    let job = store.claim().await.unwrap().unwrap();
    let read = Action::Read {
        work_id: story().work_id,
        revision: story().revision(),
    };
    store
        .finish_response(&job, response(&job, read))
        .await
        .unwrap();
    let review = sleep(&store).await;
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&review).await.unwrap().prompt).unwrap();
    let batch = prompt["sleep_review"]["items"].as_array().unwrap();
    assert_eq!(batch.len(), 1);
    let offered = &prompt["sleep_review"]["development"];
    assert_eq!(offered["sources"].as_array().unwrap().len(), 3);
    assert_eq!(offered["trait_changes_possible"], true);
    serde_json::from_value::<Development>(offered["shape"].clone()).unwrap();
    serde_json::from_value::<TraitChange>(offered["change_shape"].clone()).unwrap();
    let change = output(&store, &review, development(&ids), false).await;
    store.finish_response(&review, change).await.unwrap();
    let image = store.inspect_self_image(&owner(), &id).await.unwrap();
    assert_eq!(image["items"].as_array().unwrap().len(), 1);
    store.close().await;
}

#[tokio::test]
async fn labels_duplicate_sources_short_spans_and_large_moves_cannot_change_traits() {
    for gap in [0, 24 * 3600] {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let (id, ids, job) = setup(&store, &clock, gap, 1).await;
        let before = store.get(&owner(), &id).await.unwrap().sequence;
        let mut cases = vec![];
        if gap == 0 {
            cases.push((development(&ids), "development.span_insufficient"));
        }
        cases.push((development(&ids[..1]), "development.sources_insufficient"));
        cases.push((
            development(&[ids[0].clone(), ids[0].clone(), ids[2].clone()]),
            "development.duplicate_evidence",
        ));
        cases.push((
            development(&["a-self-description".into(), ids[1].clone(), ids[2].clone()]),
            "development.evidence_not_in_batch",
        ));
        let mut excessive = development(&ids);
        excessive.changes[0].delta = 0.051;
        // The span check runs before per-change bounds.
        cases.push((
            excessive,
            if gap == 0 {
                "development.span_insufficient"
            } else {
                "development.change.delta_out_of_range"
            },
        ));
        let mut contradictory = development(&ids);
        contradictory.conflicting = vec![ids[0].clone()];
        cases.push((contradictory, "development.evidence_overlap"));
        for (proposal, code) in cases {
            let invalid = output(&store, &job, proposal, false).await;
            let result = store.finish_response(&job, invalid).await;
            assert!(
                matches!(&result, Err(Error::Rejected(r)) if r.code == code),
                "{code}: {result:?}"
            );
            assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
            assert_eq!(
                trait_value(
                    &store.inspect_status(&owner(), &id).await.unwrap(),
                    "extraversion"
                ),
                -0.4
            );
        }
        assert!(
            serde_json::from_value::<TraitChange>(
                serde_json::json!({"target":"core_values", "delta":0.05})
            )
            .is_err()
        );
        store.close().await;
    }
}

#[tokio::test]
async fn evidence_sets_and_daily_coordinate_budget_cannot_be_reused() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, ids, job) = setup(&store, &clock, 24 * 3600, 2).await;
    let first = vec![ids[0].clone(), ids[2].clone(), ids[4].clone()];
    let second = vec![ids[1].clone(), ids[3].clone(), ids[5].clone()];
    let result = output(&store, &job, development(&first), false).await;
    store.finish_response(&job, result).await.unwrap();
    store
        .deliver(&owner(), &id, "interrupt", "Are you up?")
        .await
        .unwrap();
    let job = sleep(&store).await;
    let used = output(&store, &job, development(&first), false).await;
    assert!(matches!(
        store.finish_response(&job, used).await,
        Err(Error::Conflict)
    ));
    let same_day = output(&store, &job, development(&second), false).await;
    assert!(matches!(
        store.finish_response(&job, same_day).await,
        Err(Error::Conflict)
    ));
    let mut different = development(&second);
    different.changes = vec![TraitChange {
        target: TraitTarget::Judging,
        delta: -0.05,
    }];
    different.self_image = None;
    let result = output(&store, &job, different, false).await;
    store.finish_response(&job, result).await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert!((trait_value(&status, "judging") + 0.30).abs() < 1e-12);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "development_consolidated")
            .count(),
        2
    );
    store.close().await;
}

#[tokio::test]
async fn self_account_alone_does_not_change_traits_and_revocation_removes_it_from_context() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, ids, job) = setup(&store, &clock, 0, 1).await;
    let mut proposal = development(&ids[..1]);
    proposal.changes.clear();
    let result = output(&store, &job, proposal, false).await;
    store.finish_response(&job, result).await.unwrap();
    assert_eq!(
        trait_value(
            &store.inspect_status(&owner(), &id).await.unwrap(),
            "extraversion"
        ),
        -0.4
    );
    assert_eq!(
        store.inspect_self_image(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let denied = Principal {
        role: Role::Observer,
        life_scope: "another-life".into(),
        ..owner()
    };
    assert!(matches!(
        store.inspect_self_image(&denied, &id).await,
        Err(Error::Denied)
    ));
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(
        store.inspect_self_image(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store.deliver(&owner(), &id, "wake", "Hello").await.unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&job).await.unwrap().prompt;
    assert!(!prompt.contains("I keep returning to stories"));
    store.close().await;
}

#[tokio::test]
async fn schema_fifteen_migration_initializes_current_traits_without_replaying_experience() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, ids, _) = setup(&store, &clock, 24 * 3600, 1).await;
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
    sqlx::raw_sql("DROP TABLE trait_state; DROP TABLE development_sets; DROP TABLE self_images; PRAGMA user_version = 15;").execute(&pool).await.unwrap();
    pool.close().await;
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(
        status["development"]["traits"].as_array().unwrap().len(),
        10
    );
    assert_eq!(trait_value(&status, "extraversion"), -0.4);
    assert_eq!(trait_value(&status, "curiosity"), 0.8);
    assert!(
        store.inspect_self_image(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let job = store.claim().await.unwrap().unwrap();
    let result = output(&store, &job, development(&ids), true).await;
    store.finish_response(&job, result).await.unwrap();
    assert_eq!(
        trait_value(
            &store.inspect_status(&owner(), &id).await.unwrap(),
            "curiosity"
        ),
        0.75
    );
    store.close().await;
}
