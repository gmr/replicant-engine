use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Appraisal, Decision, Response, Usage},
    policy::Action,
    reading_demo::story,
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
async fn create(store: &Store, key: &str, seed: &str) -> String {
    store.create(&owner(), key, seed, "UTC").await.unwrap().id
}
fn response(job: &Job, action: Action, appraisal: Option<Appraisal>) -> Response {
    Response {
        life_id: job.life_id.clone(),
        epoch: job.epoch as u64,
        decision: Decision {
            relationship: None,
            goal: None,
            action,
            appraisal,
            interruption: None,
            review: None,
            request_dream: false,
            recall_plan: None,
            dream: None,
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
fn appraisal(source: &str) -> Appraisal {
    Appraisal {
        encounter_id: source.into(),
        valence_impulse: -0.2,
        arousal_impulse: 0.2,
        curiosity_delta: 0.2,
    }
}
async fn read(store: &Store, id: &str) -> Job {
    let work = story();
    store
        .grant_work(&owner(), id, "grant", &work)
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    assert_eq!(job.life_id, id);
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Read {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                },
                None,
            ),
        )
        .await
        .unwrap();
    job
}
async fn state(store: &Store, id: &str) -> Value {
    store.inspect_status(&owner(), id).await.unwrap()["affect"].clone()
}
fn close_to(actual: &Value, expected: f64) {
    assert!(
        (actual.as_f64().unwrap() - expected).abs() < 1e-9,
        "{actual} != {expected}"
    );
}
const SEED: &str = include_str!("../../examples/mara.toml");

#[tokio::test]
async fn mood_halves_once_in_active_time_and_observation_restart_never_reapply_impulses() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a", SEED).await;
    let first = read(&store, &id).await;
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    store
        .finish_response(
            &job,
            response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    let initial = state(&store, &id).await;
    close_to(&initial["mood"]["valence"], -0.02);
    close_to(&initial["mood"]["arousal"], 0.37);
    close_to(&initial["curiosity"]["unmet_need"], 0.7);
    close_to(&initial["curiosity"]["pressure"], 0.56);
    clock.advance(Duration::from_secs(90 * 60));
    let seq = store.get(&owner(), &id).await.unwrap().sequence;
    let half = state(&store, &id).await;
    close_to(&half["mood"]["valence"], 0.04);
    close_to(&half["mood"]["arousal"], 0.31);
    assert_eq!(half, state(&store, &id).await);
    assert_eq!(seq, store.get(&owner(), &id).await.unwrap().sequence);
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    assert_eq!(half, state(&store, &id).await);
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(half, state(&store, &id).await);
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(90 * 60));
    close_to(&state(&store, &id).await["mood"]["valence"], 0.07);
    store.deliver(&owner(), &id, "next", "hello").await.unwrap();
    let next = store.claim().await.unwrap().unwrap();
    let prompt: Value =
        serde_json::from_str(&store.inference_request(&next).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["felt_state"]["curiosity"], "strong");
    for forbidden in [
        "sensitivity",
        "baseline_valence",
        "reactivity",
        "unmet_need",
        "INTP",
        "personality",
    ] {
        assert!(!prompt.to_string().contains(forbidden));
    }
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "appraisal_applied")
            .count(),
        1
    );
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
    let original: String = sqlx::query_scalar("SELECT original_seed FROM identity")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(original, SEED);
    let expanded: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
        .fetch_one(&db)
        .await
        .unwrap();
    let expanded: Value = serde_json::from_str(&expanded).unwrap();
    assert_eq!(
        expanded["personality"]["coordinates"],
        serde_json::json!([-0.4, 0.65, 0.35, -0.25])
    );
    close_to(&expanded["drives"]["curiosity"], 0.8);
    db.close().await;
    store.close().await;
}

#[tokio::test]
async fn invalid_duplicate_foreign_and_revoked_appraisals_cannot_change_state() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a", SEED).await;
    let first = read(&store, &id).await;
    let job = store.claim().await.unwrap().unwrap();
    let before = state(&store, &id).await;
    for value in [f64::NAN, f64::INFINITY, 0.251, -0.251] {
        let mut bad = appraisal(&first.receipt_id);
        bad.valence_impulse = value;
        assert!(matches!(
            store
                .finish_response(&job, response(&job, Action::Wait {}, Some(bad)))
                .await,
            Err(Error::Rejected(_))
        ));
    }
    assert!(matches!(
        store
            .finish_response(
                &job,
                response(&job, Action::Wait {}, Some(appraisal("invented")))
            )
            .await,
        Err(Error::Rejected(_))
    ));
    close_to(
        &state(&store, &id).await["mood"]["valence"],
        before["mood"]["valence"].as_f64().unwrap(),
    );
    store
        .finish_response(
            &job,
            response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    store
        .deliver(&owner(), &id, "repeat", "again")
        .await
        .unwrap();
    let repeated = store.claim().await.unwrap().unwrap();
    assert!(matches!(
        store
            .finish_response(
                &repeated,
                response(
                    &repeated,
                    Action::Wait {},
                    Some(appraisal(&first.receipt_id))
                )
            )
            .await,
        Err(Error::Conflict)
    ));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(
                &repeated,
                response(
                    &repeated,
                    Action::Wait {},
                    Some(appraisal(&first.receipt_id))
                )
            )
            .await,
        Err(Error::Stale)
    ));
    let other = create(&store, "other", SEED).await;
    let foreign = store.claim().await.unwrap().unwrap();
    assert_eq!(foreign.life_id, other);
    assert!(matches!(
        store
            .finish_response(
                &foreign,
                response(
                    &foreign,
                    Action::Wait {},
                    Some(appraisal(&first.receipt_id))
                )
            )
            .await,
        Err(Error::Rejected(_))
    ));
    store
        .finish_response(&foreign, response(&foreign, Action::Wait {}, None))
        .await
        .unwrap();
    let other_read = read(&store, &other).await;
    store
        .revoke_work(&owner(), &other, "revoke", &story().work_id)
        .await
        .unwrap();
    store
        .deliver(&owner(), &other, "after-revoke", "hello")
        .await
        .unwrap();
    let current = store.claim().await.unwrap().unwrap();
    assert!(matches!(
        store
            .finish_response(
                &current,
                response(
                    &current,
                    Action::Wait {},
                    Some(appraisal(&other_read.receipt_id))
                )
            )
            .await,
        Err(Error::Rejected(_))
    ));
    close_to(&state(&store, &other).await["mood"]["valence"], 0.1);
    store.close().await;
}

#[tokio::test]
async fn failed_appraisal_audit_rolls_back_state_and_source_consumption() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path()).await.unwrap();
    let id = create(&store, "a", SEED).await;
    let first = read(&store, &id).await;
    let job = store.claim().await.unwrap().unwrap();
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
    sqlx::raw_sql("CREATE TRIGGER fail_appraisal BEFORE INSERT ON events WHEN NEW.event_kind = 'appraisal_applied' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").execute(&db).await.unwrap();
    let seq = store.get(&owner(), &id).await.unwrap().sequence;
    assert!(
        store
            .finish_response(
                &job,
                response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id)))
            )
            .await
            .is_err()
    );
    assert_eq!(seq, store.get(&owner(), &id).await.unwrap().sequence);
    close_to(&state(&store, &id).await["mood"]["valence"], 0.1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM appraisals")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(count, 0);
    sqlx::query("DROP TRIGGER fail_appraisal")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    store
        .finish_response(
            &job,
            response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    store.close().await;
}

#[tokio::test]
async fn v7_migration_initializes_baselines_without_inventing_appraisals_and_clamps_valid_updates()
{
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let seed = SEED
        .replace("baseline_valence = 0.10", "baseline_valence = -0.99")
        .replace("baseline_arousal = 0.25", "baseline_arousal = 0.99");
    let id = create(&store, "a", &seed).await;
    let first = read(&store, &id).await;
    let seq = store.get(&owner(), &id).await.unwrap().sequence;
    store.close().await;
    drop(store);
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
    sqlx::raw_sql("DROP TABLE appraisals; DROP TABLE affect; PRAGMA user_version = 7;")
        .execute(&db)
        .await
        .unwrap();
    db.close().await;
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    close_to(&state(&store, &id).await["mood"]["valence"], -0.99);
    assert_eq!(seq + 1, store.get(&owner(), &id).await.unwrap().sequence); // recovery only
    assert!(
        !store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "appraisal_applied")
    );
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(&job, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    let current = state(&store, &id).await;
    close_to(&current["mood"]["valence"], -1.0);
    close_to(&current["mood"]["arousal"], 1.0);
    store.close().await;
}

#[tokio::test]
async fn policy_denial_does_not_consume_appraisal_and_expired_sources_cannot_update_state() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a", SEED).await;
    let first = read(&store, &id).await;
    let denied = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &denied,
            response(
                &denied,
                Action::Send {
                    recipient: "unpermitted".into(),
                    body: "unassessed".into(),
                },
                Some(appraisal(&first.receipt_id)),
            ),
        )
        .await
        .unwrap();
    close_to(&state(&store, &id).await["curiosity"]["unmet_need"], 0.5);
    store
        .deliver(&owner(), &id, "retry", "continue")
        .await
        .unwrap();
    let valid = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &valid,
            response(&valid, Action::Wait {}, Some(appraisal(&first.receipt_id))),
        )
        .await
        .unwrap();
    close_to(&state(&store, &id).await["curiosity"]["unmet_need"], 0.7);
    store
        .deliver(&owner(), &id, "read-again", "read")
        .await
        .unwrap();
    let second = store.claim().await.unwrap().unwrap();
    let work = story();
    store
        .finish_response(
            &second,
            response(
                &second,
                Action::Read {
                    work_id: work.work_id.clone(),
                    revision: work.revision(),
                },
                None,
            ),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(120 * 3600));
    let expired = store.claim().await.unwrap().unwrap();
    assert!(matches!(
        store
            .finish_response(
                &expired,
                response(
                    &expired,
                    Action::Wait {},
                    Some(appraisal(&second.receipt_id))
                )
            )
            .await,
        Err(Error::Rejected(_))
    ));
    close_to(&state(&store, &id).await["curiosity"]["unmet_need"], 0.7);
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "appraisal_applied")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn final_page_appraises_once_per_visit_and_a_reread_settles_in_active_time() {
    use replicant_engine::inference::{Provider, Script, ScriptedProvider};
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(TestClock::default());
    let store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
    let id = create(&store, "paginated", SEED).await;
    let mut work = story();
    work.body = "A complete sentence.\n".repeat(500);
    store
        .grant_work(&owner(), &id, "reading", &work)
        .await
        .unwrap();

    let choose = |page| Action::ReadPage {
        work_id: work.work_id.clone(),
        revision: work.revision(),
        page,
    };
    let mut action = choose(1);
    let mut final_encounter = None;
    for turn in 0..4 {
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        let proposal = match turn {
            0 => response(&job, action.clone(), None),
            1 => {
                assert_eq!(prompt["reading"]["read_result"]["page"], 1);
                assert_eq!(prompt["reading"]["read_result"]["page_count"], 2);
                assert!(prompt.get("appraisal_opportunity").is_none());
                action = choose(2);
                response(&job, action.clone(), None)
            }
            2 => {
                let encounter = prompt["appraisal_opportunity"]["encounter_id"]
                    .as_str()
                    .unwrap();
                final_encounter = Some(encounter.to_owned());
                response(&job, action.clone(), Some(appraisal(encounter)))
            }
            _ => {
                let encounter = prompt["appraisal_opportunity"]["encounter_id"]
                    .as_str()
                    .unwrap();
                assert_ne!(Some(encounter), final_encounter.as_deref());
                response(&job, Action::Wait {}, Some(appraisal(encounter)))
            }
        };
        let result = ScriptedProvider::new([Script {
            life_id: job.life_id.clone(),
            prompt: request.prompt.clone(),
            output: serde_json::to_string(&proposal.decision).unwrap(),
            delay: Duration::ZERO,
        }])
        .generate(request, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
        store.finish_response(&job, result).await.unwrap();
        if turn == 2 {
            close_to(&state(&store, &id).await["mood"]["valence"], -0.02);
        }
    }
    let events = store.events(&owner(), &id, 0).await.unwrap();
    let applied: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "appraisal_applied")
        .collect();
    assert_eq!(applied.len(), 2);
    assert_ne!(
        applied[0].payload["encounter_id"],
        applied[1].payload["encounter_id"]
    );
    assert!(events.iter().any(|event| event.kind == "appraisal_skipped"
        && event.payload["reason"] == "reading_incomplete"));
    close_to(&state(&store, &id).await["mood"]["valence"], -0.14);
    clock.advance(Duration::from_secs(90 * 60));
    close_to(&state(&store, &id).await["mood"]["valence"], -0.02);

    store
        .deliver(
            &owner(),
            &id,
            "rejected-appraisal",
            "Reconsider the same encounter",
        )
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let source = final_encounter.unwrap();
    assert!(matches!(
        store
            .finish_response(
                &job,
                response(&job, Action::Wait {}, Some(appraisal(&source)))
            )
            .await,
        Err(Error::Conflict)
    ));
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert!(events.iter().any(|event| event.kind == "appraisal_rejected"
        && event.payload["reason"] == "encounter_already_appraised"));
}
