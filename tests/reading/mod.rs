use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, Provider, Response, Usage},
    policy::Action,
    reading_demo::{ReadingProvider, story},
};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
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
            note: "PRIVATE_PROVIDER_NOTE".into(),
            next_wake_seconds: None,
            relationship_dropped: None,
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn step(store: &Store) -> Job {
    let job = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&job).await.unwrap();
    let result = ReadingProvider {
        delay: Duration::ZERO,
    }
    .generate(request, CancellationToken::new())
    .await
    .unwrap();
    store.finish_response(&job, result).await.unwrap();
    job
}
fn opinion(job: &Job, encounter: &str, text: &str) -> Response {
    let work = story();
    response(
        job,
        Action::Opinion {
            work_id: work.work_id.clone(),
            revision: work.revision(),
            encounter_id: encounter.into(),
            assessment: text.into(),
        },
    )
}

#[tokio::test]
async fn unattended_read_revisit_revise_and_silence_survive_restart_without_duplicate_experience() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    let grant = store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    assert_eq!(
        grant,
        store
            .grant_work(&owner(), &id, "grant", &story())
            .await
            .unwrap()
    );
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let read = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&read).await.unwrap().prompt;
    assert!(!prompt.contains("Every evening, Iona"));
    let generated = ReadingProvider {
        delay: Duration::ZERO,
    }
    .generate(
        store.inference_request(&read).await.unwrap(),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(matches!(generated.decision.action, Action::Read { .. }));
    store.finish_response(&read, generated).await.unwrap();
    let work = story();
    store
        .finish_response(
            &read,
            response(
                &read,
                Action::Read {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                },
            ),
        )
        .await
        .unwrap();
    step(&store).await;
    let first = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert!(
        first["items"][0]["assessment"]
            .as_str()
            .unwrap()
            .contains("solitary habit")
    );
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(10));
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    step(&store).await; // revisit
    step(&store).await; // revise opinion
    clock.advance(Duration::from_secs(5));
    step(&store).await; // privately reflect
    clock.advance(Duration::from_secs(5));
    step(&store).await; // explicitly choose silence
    assert!(store.claim().await.unwrap().is_none());
    let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert_eq!(memories["items"].as_array().unwrap().len(), 3);
    assert_eq!(memories["items"][0]["origin"], "reflection");
    assert!(
        memories["items"][1]["assessment"]
            .as_str()
            .unwrap()
            .contains("shared care")
    );
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    let hits = store
        .inspect_memories(&owner(), &id, Some("shared care"))
        .await
        .unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    assert_eq!(sequence, store.get(&owner(), &id).await.unwrap().sequence);
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "work_granted").count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e.kind == "work_read").count(), 2);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "opinion_recorded")
            .count(),
        2
    );
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 0);
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["budget"]["reserved"],
        6 * 32768
    );
    assert_eq!(
        store
            .inspect_decisions(&owner(), &id, 0)
            .await
            .unwrap()
            .last()
            .unwrap()["action_kind"],
        "wait"
    );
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
async fn grants_are_isolated_and_revocation_fences_inflight_results_and_removes_recall() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let a = create(&store, "a").await;
    let b = create(&store, "b").await;
    store
        .transition(&owner(), &b, "pause-b", "paused")
        .await
        .unwrap();
    store
        .grant_work(&owner(), &a, "grant", &story())
        .await
        .unwrap();
    step(&store).await;
    let old = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&old).await.unwrap().prompt;
    assert!(prompt.contains("Every evening, Iona"));
    assert!(!prompt.contains("forgetfulness"));
    assert!(
        store.inspect_library(&owner(), &b).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let scoped = Principal {
        life_scope: b,
        role: Role::Observer,
        ..owner()
    };
    assert!(matches!(
        store.inspect_memories(&scoped, &a, None).await,
        Err(Error::Denied)
    ));
    store
        .revoke_work(&owner(), &a, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(&old, opinion(&old, "guessed", "late"))
            .await,
        Err(Error::Stale)
    ));
    store
        .deliver(&owner(), &a, "fresh", "new conversation")
        .await
        .unwrap();
    let fresh = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&fresh).await.unwrap().prompt;
    assert!(!prompt.contains("Every evening, Iona"));
    assert!(!prompt.contains("The Last Lantern"));
    assert!(
        store.inspect_memories(&owner(), &a, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store
        .finish_response(&fresh, response(&fresh, Action::Wait {}))
        .await
        .unwrap();
    store.close().await;
}

#[tokio::test]
async fn opinions_require_real_current_encounters_and_expired_memory_does_not_reenter_prompts() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, opinion(&job, "invented", "fabricated opinion"))
        .await
        .unwrap();
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store
        .deliver(&owner(), &id, "read", "read it")
        .await
        .unwrap();
    let read = store.claim().await.unwrap().unwrap();
    let work = story();
    store
        .finish_response(
            &read,
            response(
                &read,
                Action::Read {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                },
            ),
        )
        .await
        .unwrap();
    let next = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &next,
            opinion(&next, &read.receipt_id, "MEMORY_MARKER solitary habit"),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(12 * 3600));
    let memory = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert!((memory["items"][0]["strength"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    store
        .inspect_memories(&owner(), &id, Some("MEMORY_MARKER"))
        .await
        .unwrap();
    assert_eq!(sequence, store.get(&owner(), &id).await.unwrap().sequence);
    clock.advance(Duration::from_secs(120 * 3600));
    assert!(
        store
            .inspect_memories(&owner(), &id, Some("MEMORY_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store
        .deliver(&owner(), &id, "later", "what do you remember?")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&job).await.unwrap().prompt;
    assert!(!prompt.contains("MEMORY_MARKER"));
    assert!(!prompt.contains("Every evening, Iona"));
    assert!(!prompt.contains("PRIVATE_PROVIDER_NOTE"));
    store
        .finish_response(&job, opinion(&job, &read.receipt_id, "expired evidence"))
        .await
        .unwrap();
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // The authorized journal still preserves the original opinion.
    assert!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.payload.to_string().contains("MEMORY_MARKER"))
    );
    store.close().await;
}

#[tokio::test]
async fn bounded_import_revision_conflicts_and_v5_migration_preserve_existing_work() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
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
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::raw_sql(
        "DROP TABLE opinions; DROP TABLE encounters; DROP TABLE works; PRAGMA user_version = 5;",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let store = Store::open(root.path()).await.unwrap();
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let mut changed = story();
    changed.body.push_str("new revision");
    assert!(matches!(
        store.grant_work(&owner(), &id, "changed", &changed).await,
        Err(Error::Conflict)
    ));
    changed.body = "x".repeat(256 * 1024 + 1);
    assert!(matches!(
        store.grant_work(&owner(), &id, "too-big", &changed).await,
        Err(Error::Invalid)
    ));
    for n in 0..31 {
        let mut work = story();
        work.work_id = format!("work-{n}");
        store
            .grant_work(&owner(), &id, &format!("work-{n}"), &work)
            .await
            .unwrap();
    }
    let mut extra = story();
    extra.work_id = "overflow".into();
    assert!(matches!(
        store.grant_work(&owner(), &id, "overflow", &extra).await,
        Err(Error::Overloaded)
    ));
    assert_eq!(
        store.inspect_library(&owner(), &id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        32
    );
    store.close().await;
}

#[tokio::test]
async fn failed_read_observation_rolls_back_experience_and_allows_safe_replay() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TRIGGER reject_read_result BEFORE INSERT ON wake_inputs BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").execute(&pool).await.unwrap();
    let work = story();
    let action = Action::Read {
        work_id: work.work_id.clone(),
        revision: work.revision(),
    };
    assert!(
        store
            .finish_response(&job, response(&job, action.clone()))
            .await
            .is_err()
    );
    assert!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        !store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "work_read")
    );
    sqlx::query("DROP TRIGGER reject_read_result")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    store
        .finish_response(&job, response(&job, action))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn seeded_decay_extremes_survive_search_pause_and_restart_without_refreshing_strength() {
    for (forgetfulness, expected) in [(0.0, 1.0), (0.5, 0.5), (1.0, 0.25)] {
        let root = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let source = include_str!("../../examples/mara.toml").replace(
            "forgetfulness = 0.50",
            &format!("forgetfulness = {forgetfulness}"),
        );
        let id = store
            .create(&owner(), "a", &source, "UTC")
            .await
            .unwrap()
            .id;
        store
            .grant_work(&owner(), &id, "grant", &story())
            .await
            .unwrap();
        step(&store).await;
        step(&store).await;
        clock.advance(Duration::from_secs(12 * 3600));
        store
            .transition(&owner(), &id, "pause", "paused")
            .await
            .unwrap();
        clock.advance(Duration::from_secs(86400));
        let before = store
            .inspect_memories(&owner(), &id, Some("lantern"))
            .await
            .unwrap();
        assert!((before["items"][0]["strength"].as_f64().unwrap() - expected).abs() < 1e-9);
        store.close().await;
        drop(store);
        let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let after = store
            .inspect_memories(&owner(), &id, Some("lantern"))
            .await
            .unwrap();
        assert_eq!(before, after);
        store.close().await;
    }
}

fn reflection(job: &Job, evidence: &[&str]) -> Response {
    response(
        job,
        Action::Reflect {
            evidence_ids: evidence.iter().map(|s| (*s).into()).collect(),
            body: "REFLECTION_MARKER: I may have mistaken a habit for a commitment.".into(),
        },
    )
}

#[tokio::test]
async fn reflection_replay_restart_and_pause_preserve_sources_without_reinforcement() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let read = step(&store).await;
    clock.advance(Duration::from_secs(6 * 3600));
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, reflection(&job, &[&read.receipt_id]))
        .await
        .unwrap();
    store
        .finish_response(&job, reflection(&job, &[&read.receipt_id]))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(6 * 3600));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    let before = store
        .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
        .await
        .unwrap();
    assert_eq!(before["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        before["items"][0]["evidence_ids"],
        serde_json::json!([read.receipt_id])
    );
    // Six-hour-old reflection is limited by its twelve-hour-old source.
    assert!((before["items"][0]["strength"].as_f64().unwrap() - 0.5).abs() < 1e-9);
    let participant = Principal {
        role: Role::Participant,
        life_scope: id.clone(),
        ..owner()
    };
    assert!(
        store
            .events(&participant, &id, 0)
            .await
            .unwrap()
            .iter()
            .all(|e| !e.payload.to_string().contains("REFLECTION_MARKER"))
    );
    assert!(matches!(
        store.inspect_memories(&participant, &id, None).await,
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "reflection_recorded")
            .count(),
        1
    );
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(86400));
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(
        before,
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()
    );
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "next", "continue")
        .await
        .unwrap();
    let next = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&next).await.unwrap().prompt;
    assert!(prompt.contains("REFLECTION_MARKER"));
    assert!(!prompt.contains("PRIVATE_PROVIDER_NOTE"));
    // A reflection cannot corroborate itself or become an independent episode.
    store
        .finish_response(&next, reflection(&next, &[&job.receipt_id]))
        .await
        .unwrap();
    assert_eq!(
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    clock.advance(Duration::from_secs(120 * 3600));
    assert!(
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store.close().await;
}

#[tokio::test]
async fn reflection_all_sources_must_remain_granted_and_revoke_fences_followups() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    let mut other = story();
    other.work_id = "other".into();
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let first = step(&store).await;
    store
        .grant_work(&owner(), &id, "other", &other)
        .await
        .unwrap();
    let second = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &second,
            response(
                &second,
                Action::Read {
                    work_id: other.work_id.clone(),
                    revision: other.revision(),
                },
            ),
        )
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let mut result = reflection(&job, &[&first.receipt_id, &second.receipt_id]);
    result.decision.next_wake_seconds = Some(60);
    store.finish_response(&job, result).await.unwrap();
    assert_eq!(
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store
        .deliver(&owner(), &id, "next", "continue")
        .await
        .unwrap();
    let stale = store.claim().await.unwrap().unwrap();
    store
        .revoke_work(&owner(), &id, "revoke", &other.work_id)
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(
                &stale,
                reflection(&stale, &[&first.receipt_id, &second.receipt_id])
            )
            .await,
        Err(Error::Stale)
    ));
    assert!(
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null());
    let next = store.claim().await.unwrap().unwrap();
    assert!(
        !store
            .inference_request(&next)
            .await
            .unwrap()
            .prompt
            .contains("REFLECTION_MARKER")
    );
    store
        .finish_response(
            &next,
            reflection(&next, &[&first.receipt_id, &second.receipt_id]),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "reflection_recorded")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn reflection_v6_migration_and_failed_commit_preserve_exactly_one_authored_record() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a").await;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let read = step(&store).await;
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
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::raw_sql(
        "DROP TABLE reflection_sources; DROP TABLE reflections; PRAGMA user_version = 6;",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let store = Store::open(root.path()).await.unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let pool = sqlx::SqlitePool::connect(&url).await.unwrap();
    sqlx::raw_sql("CREATE TRIGGER reject_reflection BEFORE INSERT ON reflection_sources BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").execute(&pool).await.unwrap();
    let seq = store.get(&owner(), &id).await.unwrap().sequence;
    assert!(
        store
            .finish_response(&job, reflection(&job, &[&read.receipt_id]))
            .await
            .is_err()
    );
    assert_eq!(seq, store.get(&owner(), &id).await.unwrap().sequence);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reflections")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    sqlx::query("DROP TRIGGER reject_reflection")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    store
        .finish_response(&job, reflection(&job, &[&read.receipt_id]))
        .await
        .unwrap();
    assert_eq!(
        store
            .inspect_memories(&owner(), &id, Some("REFLECTION_MARKER"))
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    let other = create(&store, "other-life").await;
    store
        .grant_work(&owner(), &other, "other-grant", &story())
        .await
        .unwrap();
    let foreign = store.claim().await.unwrap().unwrap();
    assert_eq!(foreign.life_id, other);
    store
        .finish_response(&foreign, reflection(&foreign, &[&read.receipt_id]))
        .await
        .unwrap();
    assert!(
        store
            .inspect_memories(&owner(), &other, None)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store.close().await;
}

#[tokio::test]
async fn paged_reading_can_reflect_resume_and_revisit_without_exposing_unread_text() {
    use replicant_engine::continuity::SearchOptions;
    use serde_json::Value;

    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::default());
    let mut store = Store::with_clock(root.path(), clock.clone()).await.unwrap();
    let id = create(&store, "paged").await;
    let mut work = story();
    let first = format!("First page {}", "a".repeat(8191 - "First page ".len()));
    let second = format!("🦋 VERMILION {}", "b".repeat(8192 - "🦋 VERMILION ".len()));
    let third = "The ending.";
    work.body = format!("{first}{second}{third}");
    let read = |page| match page {
        None => Action::Read {
            work_id: work.work_id.clone(),
            revision: work.revision(),
        },
        Some(page) => Action::ReadPage {
            work_id: work.work_id.clone(),
            revision: work.revision(),
            page,
        },
    };
    store
        .grant_work(&owner(), &id, "grant-paged", &work)
        .await
        .unwrap();
    let start = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&start, response(&start, read(None)))
        .await
        .unwrap();
    let page = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt).unwrap();
    let result = &prompt["reading"]["read_result"];
    assert_eq!(result["text"], first);
    assert_eq!(result["next_page"], 2);
    assert_eq!(result["page_count"], 3);
    let search = store
        .search_lexical_memories(&owner(), &id, &SearchOptions::new("VERMILION"))
        .await
        .unwrap();
    assert!(search["items"].as_array().unwrap().is_empty());
    let mut reflection = response(
        &page,
        Action::Reflect {
            evidence_ids: vec![start.receipt_id.clone()],
            body: "A takeaway from the opening page.".into(),
        },
    );
    reflection.decision.next_wake_seconds = Some(1);
    store.finish_response(&page, reflection).await.unwrap();

    store.close().await;
    drop(store);
    store = Store::with_clock(root.path(), clock.clone()).await.unwrap();
    clock.advance(Duration::from_secs(2));
    let followup = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&followup).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["reading"]["catalog"][0]["current_page"], 1);
    assert!(
        prompt["reading"]["memories"]
            .to_string()
            .contains("takeaway from the opening page")
    );
    store
        .finish_response(&followup, response(&followup, read(None)))
        .await
        .unwrap();
    let page = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["reading"]["read_result"]["text"], second);
    assert_eq!(prompt["reading"]["read_result"]["previous_page"], 1);
    let search = store
        .search_lexical_memories(&owner(), &id, &SearchOptions::new("VERMILION"))
        .await
        .unwrap();
    assert!(search["items"].to_string().contains("VERMILION"));
    store
        .finish_response(&page, response(&page, read(Some(3))))
        .await
        .unwrap();
    let page = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["reading"]["read_result"]["text"], third);
    assert!(prompt["reading"]["read_result"]["next_page"].is_null());
    store
        .finish_response(&page, response(&page, read(Some(2))))
        .await
        .unwrap();
    let page = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&page).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["reading"]["read_result"]["text"], second);
}

fn notebook(operation: replicant_engine::policy::NotebookAction) -> Action {
    Action::Notebook { operation }
}

async fn wake_for(store: &Store, life: &str, key: &str) -> Job {
    store
        .deliver(&owner(), life, key, "A new observation.")
        .await
        .unwrap();
    store.claim().await.unwrap().unwrap()
}

async fn reading_prompt(store: &Store, job: &Job) -> serde_json::Value {
    serde_json::from_str(&store.inference_request(job).await.unwrap().prompt).unwrap()
}

#[tokio::test]
async fn marginalia_reappears_on_its_page_and_notebook_search_survives_restart() {
    use replicant_engine::policy::NotebookAction;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n",
    )
    .unwrap();
    let clock = Arc::new(TestClock::default());
    let mut store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
    let id = create(&store, "notebook").await;
    let mut work = story();
    work.body = format!("Opening {}\nDifferent ending.", "x".repeat(8192));
    store
        .grant_work(&owner(), &id, "grant-notebook", &work)
        .await
        .unwrap();
    let first = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &first,
            response(
                &first,
                Action::Read {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                },
            ),
        )
        .await
        .unwrap();
    let page = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &page,
            response(
                &page,
                notebook(NotebookAction::MarginNote {
                    encounter_id: first.receipt_id.clone(),
                    body: "Lantern marginalia NOTE_CANARY".into(),
                }),
            ),
        )
        .await
        .unwrap();
    let annotated = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &annotated).await;
    assert_eq!(view["reading"]["read_result"]["page"], 1);
    assert_eq!(
        view["reading"]["read_result"]["margin_notes"][0]["body"],
        "Lantern marginalia NOTE_CANARY"
    );
    assert!(
        !view["reading"]["read_result"]["text"]
            .as_str()
            .unwrap()
            .contains("Different ending")
    );
    store
        .finish_response(
            &annotated,
            response(
                &annotated,
                Action::Reflect {
                    evidence_ids: vec![first.receipt_id],
                    body: "A lantern reflection that I want to keep.".into(),
                },
            ),
        )
        .await
        .unwrap();
    let writing = wake_for(&store, &id, "free-note").await;
    store
        .finish_response(
            &writing,
            response(
                &writing,
                notebook(NotebookAction::Write {
                    body: format!("Independent lantern {} OPEN_ENTRY_CANARY", "x".repeat(700)),
                }),
            ),
        )
        .await
        .unwrap();
    assert!(
        !format!("{:?}", store.events(&owner(), &id, 0).await.unwrap()).contains("NOTE_CANARY")
    );

    clock.advance(Duration::from_secs(35 * 60));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(2 * 86_400));
    store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    let search = wake_for(&store, &id, "search-notebook").await;
    let view = reading_prompt(&store, &search).await;
    assert_eq!(view["duration"]["last_read"]["ago"], "35 minutes");
    assert_eq!(view["duration"]["since_creator_message"], "35 minutes");
    let find = notebook(NotebookAction::Search {
        query: "lantern".into(),
    });
    store
        .finish_response(&search, response(&search, find.clone()))
        .await
        .unwrap();
    let found = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &found).await;
    let results = view["notebook"]["lookup_result"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(results.len(), 3);
    assert!(
        results
            .iter()
            .any(|row| row["kind"] == "margin_note" && row["page"] == 1)
    );
    assert!(results.iter().any(|row| row["kind"] == "reflection"));
    let note = results.iter().find(|row| row["kind"] == "note").unwrap();
    assert!(!note["body"].as_str().unwrap().contains("OPEN_ENTRY_CANARY"));
    store
        .finish_response(
            &found,
            response(
                &found,
                notebook(NotebookAction::Open {
                    entry_id: note["entry_id"].as_str().unwrap().into(),
                }),
            ),
        )
        .await
        .unwrap();
    let opened = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &opened).await;
    assert!(
        view["notebook"]["lookup_result"]["items"][0]["body"]
            .as_str()
            .unwrap()
            .contains("OPEN_ENTRY_CANARY")
    );
    store
        .finish_response(
            &opened,
            response(
                &opened,
                Action::ReadPage {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                    page: 1,
                },
            ),
        )
        .await
        .unwrap();
    let revisit = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &revisit).await;
    assert_eq!(
        view["reading"]["read_result"]["margin_notes"][0]["body"],
        "Lantern marginalia NOTE_CANARY"
    );

    store
        .revoke_work(&owner(), &id, "revoke-notebook", &work.work_id)
        .await
        .unwrap();
    assert!(matches!(
        store.inference_request(&revisit).await,
        Err(Error::Stale)
    ));
    let search = wake_for(&store, &id, "search-revoked").await;
    store
        .finish_response(&search, response(&search, find))
        .await
        .unwrap();
    let found = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &found).await;
    let entries = view["notebook"]["lookup_result"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["kind"], "note");
}

#[tokio::test]
async fn provisional_assessments_can_be_revised_and_open_questions_can_be_resolved() {
    use replicant_engine::policy::NotebookAction;

    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::default());
    let mut store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
    let id = create(&store, "pending-ideas").await;
    let mut work = story();
    work.body = format!(
        "Opening {}\nThen the ending changed my view.",
        "x".repeat(8192)
    );
    store
        .grant_work(&owner(), &id, "grant-opinion", &work)
        .await
        .unwrap();
    let first = store.claim().await.unwrap().unwrap();
    let next_page = Action::Read {
        work_id: work.work_id.clone(),
        revision: work.revision(),
    };
    store
        .finish_response(&first, response(&first, next_page.clone()))
        .await
        .unwrap();
    let opening = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &opening,
            response(
                &opening,
                Action::AssessReading {
                    encounter_id: first.receipt_id,
                    assessment: "Threshold: a provisional reading of the opening.".into(),
                    provisional: true,
                    revises: None,
                },
            ),
        )
        .await
        .unwrap();
    let question = wake_for(&store, &id, "question").await;
    store
        .finish_response(
            &question,
            response(
                &question,
                notebook(NotebookAction::OpenQuestion {
                    body: "What changes at the threshold?".into(),
                }),
            ),
        )
        .await
        .unwrap();

    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(3600));
    store = Store::with_clock(dir.path(), clock).await.unwrap();
    let continue_reading = wake_for(&store, &id, "continue-reading").await;
    let view = reading_prompt(&store, &continue_reading).await;
    assert_eq!(
        view["notebook"]["open_questions"][0]["entry_id"],
        question.receipt_id
    );
    assert_eq!(view["notebook"]["open_questions"][0]["open_for"], "1 hour");
    assert!(
        view["reading"]["memories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["memory_id"] == opening.receipt_id && item["provisional"] == true })
    );
    store
        .finish_response(&continue_reading, response(&continue_reading, next_page))
        .await
        .unwrap();
    let ending = store.claim().await.unwrap().unwrap();
    assert_eq!(
        reading_prompt(&store, &ending).await["reading"]["read_result"]["page"],
        2
    );
    store
        .finish_response(
            &ending,
            response(
                &ending,
                Action::AssessReading {
                    encounter_id: continue_reading.receipt_id,
                    assessment: "Threshold: the ending changed the interpretation.".into(),
                    provisional: false,
                    revises: Some(opening.receipt_id.clone()),
                },
            ),
        )
        .await
        .unwrap();
    let search = wake_for(&store, &id, "find-earlier-opinion").await;
    let view = reading_prompt(&store, &search).await;
    assert!(
        !view["reading"]["memories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["memory_id"] == opening.receipt_id)
    );
    let find = notebook(NotebookAction::Search {
        query: "threshold".into(),
    });
    store
        .finish_response(&search, response(&search, find.clone()))
        .await
        .unwrap();
    let found = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &found).await;
    let results = view["notebook"]["lookup_result"]["items"]
        .as_array()
        .unwrap();
    assert!(
        results
            .iter()
            .any(|item| item["entry_id"] == opening.receipt_id && item["status"] == "superseded")
    );
    assert!(
        results
            .iter()
            .any(|item| item["entry_id"] == ending.receipt_id && item["status"] == "current")
    );
    assert!(
        results
            .iter()
            .any(|item| item["entry_id"] == question.receipt_id && item["status"] == "unresolved")
    );
    store
        .finish_response(
            &found,
            response(
                &found,
                notebook(NotebookAction::ResolveQuestion {
                    entry_id: question.receipt_id.clone(),
                    resolution: "The threshold is where the final evidence changes my view.".into(),
                }),
            ),
        )
        .await
        .unwrap();
    let verify = wake_for(&store, &id, "verify-resolution").await;
    let view = reading_prompt(&store, &verify).await;
    assert_eq!(view["notebook"]["open_questions"], serde_json::json!([]));
    store
        .finish_response(&verify, response(&verify, find))
        .await
        .unwrap();
    let found = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &found).await;
    assert!(
        view["notebook"]["lookup_result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| {
                item["entry_id"] == question.receipt_id
                    && item["status"] == "resolved"
                    && item["resolution"]
                        .as_str()
                        .unwrap()
                        .contains("final evidence")
            })
    );
}

#[tokio::test]
async fn reading_assessments_use_a_four_kib_byte_limit_and_report_the_failed_check() {
    use replicant_engine::policy::NotebookAction;
    use serde_json::{Value, json};

    let root = tempfile::tempdir().unwrap();
    let store = Store::with_clock(root.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&store, "assessment-limit").await;
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let read = step(&store).await;
    let assessment = "é".repeat(2048);
    let observation = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&observation).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["reading"]["assessment_limit_bytes"], 4096);
    store
        .finish_response(
            &observation,
            response(
                &observation,
                Action::AssessReading {
                    encounter_id: read.receipt_id.clone(),
                    assessment: assessment.clone(),
                    provisional: true,
                    revises: None,
                },
            ),
        )
        .await
        .unwrap();

    store
        .deliver(&owner(), &id, "open-assessment", "Open your assessment.")
        .await
        .unwrap();
    let open = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &open,
            response(
                &open,
                Action::Notebook {
                    operation: NotebookAction::Open {
                        entry_id: observation.receipt_id,
                    },
                },
            ),
        )
        .await
        .unwrap();
    let wake = store.claim().await.unwrap().unwrap();
    let request = store.inference_request(&wake).await.unwrap();
    let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
    assert_eq!(
        prompt["notebook"]["lookup_result"]["items"][0]["body"],
        assessment
    );
    store
        .finish_response(&wake, opinion(&wake, &read.receipt_id, &assessment))
        .await
        .unwrap();

    store
        .deliver(&owner(), &id, "too-long", "Another assessment.")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let oversized = format!("{assessment}x");
    store
        .finish_response(&job, opinion(&job, &read.receipt_id, &oversized))
        .await
        .unwrap();
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "opinion_recorded")
            .count(),
        2
    );
    let held = events
        .iter()
        .find(|e| e.kind == "policy_audit" && e.cause == job.receipt_id)
        .unwrap();
    assert_eq!(held.payload["verdict"], "hold_for_review");
    assert_eq!(
        held.payload["assessment_check"],
        json!({
            "bytes":4097, "max_bytes":4096, "issue":"assessment_too_long"
        })
    );
    assert!(!held.payload.to_string().contains("PRIVATE_PROVIDER_NOTE"));
    assert!(!held.payload.to_string().contains(&assessment));

    // Emulate an archived decision from before the limit and audit fields changed.
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    let historical = format!("{}x", "é".repeat(1137));
    sqlx::query("UPDATE decisions SET decision=json_set(decision,'$.action.assessment',?) WHERE decision_id=?")
        .bind(historical).bind(&job.receipt_id).execute(&db).await.unwrap();
    sqlx::query("UPDATE events SET payload=json_remove(payload,'$.assessment_check') WHERE event_kind='policy_audit' AND cause_id=?")
        .bind(&job.receipt_id).execute(&db).await.unwrap();
    let events = store.events(&owner(), &id, 0).await.unwrap();
    let historical = events
        .iter()
        .find(|e| e.kind == "policy_audit" && e.cause == job.receipt_id)
        .unwrap();
    assert_eq!(
        historical.payload["assessment_check"],
        json!({
            "bytes":2275, "max_bytes":2048, "issue":"assessment_too_long"
        })
    );
}

#[tokio::test]
async fn notebook_entries_can_be_listed_revised_and_deleted() {
    use replicant_engine::policy::NotebookAction;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n",
    )
    .unwrap();
    let clock = Arc::new(TestClock::default());
    let store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
    let id = create(&store, "notebook").await;
    let mut ids = Vec::new();
    for index in 0..21 {
        clock.advance(Duration::from_secs(1));
        let job = wake_for(&store, &id, &format!("write-{index}")).await;
        let body = format!("Entry number {index}.");
        let write = notebook(NotebookAction::Write { body });
        store
            .finish_response(&job, response(&job, write))
            .await
            .unwrap();
        ids.push(job.receipt_id);
    }
    let list = |page| notebook(NotebookAction::List { page });
    let job = wake_for(&store, &id, "list").await;
    store
        .finish_response(&job, response(&job, list(None)))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &job).await;
    let result = &view["notebook"]["lookup_result"];
    assert_eq!(result["items"].as_array().unwrap().len(), 20);
    assert_eq!(result["items"][0]["entry_id"], ids[20]);
    assert_eq!(result["next_page"], 2);
    store
        .finish_response(&job, response(&job, list(Some(2))))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let view = reading_prompt(&store, &job).await;
    let result = &view["notebook"]["lookup_result"];
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["items"][0]["entry_id"], ids[0]);
    assert!(result["next_page"].is_null());

    assert_eq!(result["action"], "list");
    assert_eq!(result["new"], true);
    assert_eq!(view["wake"]["kind"], "notebook_result");
    assert!(view["notebook_focus"].is_string());
    assert_eq!(view["recent_actions"]["items"][0]["about"], "page 2");
    // Saved times are local, so the life does not have to guess them.
    for at in [
        &view["clock"]["now"],
        &view["clock"]["created_at"],
        &result["items"][0]["written_at"],
        &view["notebook"]["recent_entries"][0]["written_at"],
        &view["recent_actions"]["items"][0]["at"],
    ] {
        assert_eq!(at.as_str().map(str::len), Some("2026-12-17 10:43".len()));
    }

    // A short ID works, alone or padded with zeros.
    let revise = notebook(NotebookAction::Revise {
        entry_id: ids[20][..8].into(),
        body: "The better text.".into(),
    });
    store
        .finish_response(&job, response(&job, revise))
        .await
        .unwrap();
    let delete = notebook(NotebookAction::Delete {
        entry_id: format!("{}-0000-0000-0000-000000000000", &ids[19][..8]),
    });
    let job = wake_for(&store, &id, "delete").await;
    store
        .finish_response(&job, response(&job, delete.clone()))
        .await
        .unwrap();
    // A second delete finds no entry. It is held and does not fail the turn.
    let job = wake_for(&store, &id, "delete-again").await;
    store
        .finish_response(&job, response(&job, delete))
        .await
        .unwrap();
    let job = wake_for(&store, &id, "look").await;
    let view = reading_prompt(&store, &job).await;
    // The list stays in view while the life works on its entries.
    let result = &view["notebook"]["lookup_result"];
    assert_eq!(result["page"], 2);
    assert_eq!(result["new"], false);
    let recent = view["notebook"]["recent_entries"].as_array().unwrap();
    assert_eq!(recent[0]["body"], "The better text.");
    assert_eq!(recent[1]["entry_id"], ids[18]);
    let actions = &view["recent_actions"]["items"];
    assert_eq!(actions[0]["outcome"], "not_allowed");
    assert!(actions[0]["reason"].as_str().unwrap().contains("the ID"));
    assert_eq!(actions[1]["outcome"], "done");
    assert_eq!(actions[1]["about"], ids[19]);
    store.close().await;

    // The earlier text and the deleted entry stay in the database.
    let path = dir.path().join("lives").join(&id).join("life.sqlite");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
        .await
        .unwrap();
    let kept: Vec<(String, String)> =
        sqlx::query_as("SELECT change, body FROM notebook_history ORDER BY rowid")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        kept,
        [
            ("revised".into(), "Entry number 20.".into()),
            ("deleted".into(), "Entry number 19.".into())
        ]
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notebook_entries")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 21);
    pool.close().await;
}
