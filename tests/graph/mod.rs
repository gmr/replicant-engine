use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, Response, Usage},
    policy::Action,
    reading_demo::story,
};
use std::sync::Arc;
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
            note: "SECRET_PROVIDER_NOTE".into(),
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
async fn setup(store: &Store, key: &str, opinion: &str) -> (String, String) {
    let id = store
        .create(
            &owner(),
            key,
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    store
        .grant_work(&owner(), &id, &format!("grant-{key}"), &story())
        .await
        .unwrap();
    let read = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &read,
            response(
                &read,
                Action::Read {
                    work_id: story().work_id,
                    revision: story().revision(),
                },
            ),
        )
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Opinion {
                    work_id: story().work_id,
                    revision: story().revision(),
                    encounter_id: read.receipt_id.clone(),
                    assessment: opinion.into(),
                },
            ),
        )
        .await
        .unwrap();
    (id, read.receipt_id)
}
#[tokio::test]
async fn graph_rebuild_is_deterministic_read_only_and_preserves_historical_opinions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let (id, encounter) = setup(&store, "a", "The ending seems comforting.").await;
    let first_sequence = store.get(&owner(), &id).await.unwrap().sequence;
    store
        .deliver(&owner(), &id, "reconsider", "MESSAGE_CANARY")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Opinion {
                    work_id: story().work_id,
                    revision: story().revision(),
                    encounter_id: encounter.clone(),
                    assessment: "The ending now seems unsettling.".into(),
                },
            ),
        )
        .await
        .unwrap();
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    let absent = store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert_eq!(absent["available"], false);
    assert!(!dir.path().join("lives").join(&id).join("graph").exists());
    store.rebuild_graph(&owner(), &id).await.unwrap();
    let graph = store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert_eq!(graph["lag_events"], 0);
    assert_eq!(graph["projected_sequence"], sequence);
    assert_eq!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["kind"] == "opinion")
            .count(),
        2
    );
    assert_eq!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "EXPRESSES")
            .count(),
        1
    );
    assert!(!graph.to_string().contains("SECRET_PROVIDER_NOTE"));
    assert!(!graph.to_string().contains("MESSAGE_CANARY"));
    let past = store
        .inspect_graph(&owner(), &id, None, Some(first_sequence))
        .await
        .unwrap();
    assert!(past.to_string().contains("comforting"));
    assert!(!past.to_string().contains("unsettling"));
    let expansion = store
        .inspect_graph(&owner(), &id, Some(&format!("encounter:{encounter}")), None)
        .await
        .unwrap();
    assert!(
        expansion["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "SUPPORTED_BY")
    );
    assert!(matches!(
        store
            .inspect_graph(&owner(), &id, None, Some(sequence + 1))
            .await,
        Err(Error::Conflict)
    ));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    assert!(store.claim().await.unwrap().is_none());
    store.rebuild_graph(&owner(), &id).await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap(),
        graph
    );
    let path = dir
        .path()
        .join("lives")
        .join(&id)
        .join("graph")
        .join("projection.grafeo");
    let bytes = std::fs::read(&path).unwrap();
    store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    store.close().await;
}

#[tokio::test]
async fn graph_recovers_missing_snapshot_and_checkpoint_lag_without_duplicate_effects() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let (id, _) = setup(&store, "a", "A private assessment.").await;
    store.project_graphs().await.unwrap();
    let graph = store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert_eq!(graph["available"], true);
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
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
    sqlx::query("UPDATE graph_checkpoint SET event_seq = 0, event_id = ''")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    store.project_graphs().await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap(),
        graph
    );
    std::fs::remove_file(
        dir.path()
            .join("lives")
            .join(&id)
            .join("graph")
            .join("projection.grafeo"),
    )
    .unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap()["available"],
        false
    );
    store.project_graphs().await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap(),
        graph
    );
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, sequence);
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn graph_isolation_fails_closed_for_foreign_scope_and_swapped_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let (a, _) = setup(&store, "a", "A_PRIVATE_CANARY").await;
    let (b, _) = setup(&store, "b", "B_PRIVATE_CANARY").await;
    store.project_graphs().await.unwrap();
    let graph = store.inspect_graph(&owner(), &a, None, None).await.unwrap();
    assert!(graph.to_string().contains("A_PRIVATE_CANARY"));
    assert!(!graph.to_string().contains("B_PRIVATE_CANARY"));
    let observer = Principal {
        role: Role::Observer,
        life_scope: a.clone(),
        ..owner()
    };
    assert!(matches!(
        store.inspect_graph(&observer, &b, None, None).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.rebuild_graph(&observer, &a).await,
        Err(Error::Denied)
    ));
    let a_path = dir
        .path()
        .join("lives")
        .join(&a)
        .join("graph")
        .join("projection.grafeo");
    let b_path = dir
        .path()
        .join("lives")
        .join(&b)
        .join("graph")
        .join("projection.grafeo");
    std::fs::copy(a_path, b_path).unwrap();
    assert!(matches!(
        store.inspect_graph(&owner(), &b, None, None).await,
        Err(Error::Projection)
    ));
    store.rebuild_graph(&owner(), &b).await.unwrap();
    assert!(
        !store
            .inspect_graph(&owner(), &b, None, None)
            .await
            .unwrap()
            .to_string()
            .contains("A_PRIVATE_CANARY")
    );
    store.close().await;
}

#[tokio::test]
async fn background_projection_batches_show_lag_and_rebuild_is_not_inference() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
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
    for n in 0..60 {
        store
            .transition(&owner(), &id, &format!("pause-{n}"), "paused")
            .await
            .unwrap();
        store
            .transition(&owner(), &id, &format!("resume-{n}"), "running")
            .await
            .unwrap();
    }
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    store.project_graphs().await.unwrap();
    let first = store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert_eq!(first["projected_sequence"], 100);
    assert_eq!(first["lag_events"], sequence - 100);
    // New entities after reopening a snapshot must retain unique native IDs.
    store
        .grant_work(&owner(), &id, "later-work", &story())
        .await
        .unwrap();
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
    store.project_graphs().await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap()["lag_events"],
        0
    );
    let graph = store
        .inspect_graph(&owner(), &id, None, None)
        .await
        .unwrap();
    assert!(
        graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "encounter")
    );
    store.rebuild_graph(&owner(), &id).await.unwrap();
    assert_eq!(
        store
            .inspect_graph(&owner(), &id, None, None)
            .await
            .unwrap(),
        graph
    );
    assert_eq!(
        store
            .inspect_decisions(&owner(), &id, 0)
            .await
            .unwrap()
            .len(),
        1
    );
    store.close().await;
}
