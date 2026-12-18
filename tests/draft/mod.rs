use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, Response, Usage},
    policy::{Action, Inspiration},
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
            note: "PRIVATE_REASONING".into(),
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
async fn setup(store: &Store) -> (String, String, Job) {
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
                Action::Create {
                    title: "A new ending".into(),
                    body: "PRIVATE_DRAFT: The book remained unfinished.".into(),
                    inspirations: vec![Inspiration::Encounter(read.receipt_id.clone())],
                },
            ),
        )
        .await
        .unwrap();
    (id, read.receipt_id, job)
}
async fn next(store: &Store, id: &str, key: &str) -> Job {
    store
        .deliver(&owner(), id, key, "Continue when you want.")
        .await
        .unwrap();
    store.claim().await.unwrap().unwrap()
}
#[tokio::test]
async fn private_revisions_survive_restart_preserve_parents_and_reject_stale_bases() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounter, created) = setup(&store).await;
    store
        .finish_response(&created, response(&created, Action::Wait {}))
        .await
        .unwrap();
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let first = store.inspect_drafts(&owner(), &id, None).await.unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert!(!first.to_string().contains("PRIVATE_REASONING"));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    let parent = first["items"][0]["revision"].as_str().unwrap().to_owned();
    assert_eq!(parent.len(), 64);
    let draft_id = created.receipt_id;
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let job = next(&store, &id, "revise").await;
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["drafts"][0]["revision"], parent);
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Revise {
                    draft_id: draft_id.clone(),
                    base_revision: parent.clone(),
                    title: "An open ending".into(),
                    body: "The reader chose where the story stopped.".into(),
                    inspirations: vec![],
                },
            ),
        )
        .await
        .unwrap();
    let versions = store
        .inspect_drafts(&owner(), &id, Some(&draft_id))
        .await
        .unwrap();
    assert_eq!(versions["items"].as_array().unwrap().len(), 2);
    assert_eq!(versions["items"][0]["parent_revision"], parent);
    assert_eq!(versions["items"][0]["inspirations"][0]["id"], encounter);
    assert_eq!(
        versions["items"][1]["body"],
        "PRIVATE_DRAFT: The book remained unfinished."
    );
    let job = next(&store, &id, "stale-base").await;
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Revise {
                    draft_id: draft_id.clone(),
                    base_revision: parent,
                    title: "Bad overwrite".into(),
                    body: "Discard all previous work.".into(),
                    inspirations: vec![],
                },
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .inspect_drafts(&owner(), &id, Some(&draft_id))
            .await
            .unwrap(),
        versions
    );
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "draft_revision_created")
            .count(),
        2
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
async fn source_revocation_and_lifecycle_fences_prevent_revision_or_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let (id, _, created) = setup(&store).await;
    let draft = store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"][0].clone();
    let job = next(&store, &id, "late").await;
    let proposal = Action::Revise {
        draft_id: created.receipt_id.clone(),
        base_revision: draft["revision"].as_str().unwrap().into(),
        title: "Attempt".into(),
        body: "PRIVATE_DRAFT revision".into(),
        inspirations: vec![],
    };
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(&job, response(&job, proposal.clone()))
            .await,
        Err(Error::Stale)
    ));
    let job = store.claim().await.unwrap().unwrap();
    assert!(
        !store
            .inference_request(&job)
            .await
            .unwrap()
            .prompt
            .contains("PRIVATE_DRAFT")
    );
    store
        .finish_response(&job, response(&job, proposal))
        .await
        .unwrap();
    assert!(
        store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "draft_revision_created")
            .count(),
        1
    );
    let scoped = Principal {
        life_scope: "another-life".into(),
        role: Role::Observer,
        ..owner()
    };
    assert!(matches!(
        store
            .inspect_drafts(&scoped, &id, Some(&created.receipt_id))
            .await,
        Err(Error::Denied)
    ));
    let participant = Principal {
        role: Role::Participant,
        ..owner()
    };
    assert!(matches!(
        store.inspect_drafts(&participant, &id, None).await,
        Err(Error::Denied)
    ));
    let job = next(&store, &id, "pause").await;
    store
        .transition(&owner(), &id, "pause-state", "paused")
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(
                &job,
                response(
                    &job,
                    Action::Create {
                        title: "Late".into(),
                        body: "Late content".into(),
                        inspirations: vec![]
                    }
                )
            )
            .await,
        Err(Error::Stale)
    ));
    store.close().await;
}

#[tokio::test]
async fn drafts_do_not_restore_forgotten_source_details_to_model_context() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, _, _) = setup(&store).await;
    clock.advance(Duration::from_secs(96 * 3600));
    let job = next(&store, &id, "later").await;
    let prompt = store.inference_request(&job).await.unwrap().prompt;
    assert!(!prompt.contains("PRIVATE_DRAFT"));
    // Authorized historical inspection remains distinct from model recall.
    assert_eq!(
        store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn invalid_inspiration_and_content_limits_never_commit_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let (id, encounter, _) = setup(&store).await;
    for (key, action) in [
        (
            "false-origin",
            Action::Create {
                title: "Invalid".into(),
                body: "A real encounter mislabeled as a dream.".into(),
                inspirations: vec![Inspiration::Dream(encounter)],
            },
        ),
        (
            "foreign",
            Action::Create {
                title: "Invalid".into(),
                body: "Unknown source".into(),
                inspirations: vec![Inspiration::Encounter("other-life-source".into())],
            },
        ),
        (
            "oversize",
            Action::Create {
                title: "Invalid".into(),
                body: "x".repeat(8193),
                inspirations: vec![],
            },
        ),
    ] {
        let job = next(&store, &id, key).await;
        store
            .finish_response(&job, response(&job, action))
            .await
            .unwrap();
        assert_eq!(
            store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "draft_revision_created")
            .count(),
        1
    );
    // The life is told why, not only that a risk needs evidence.
    let held = store.events(&owner(), &id, 0).await.unwrap();
    let reason = held
        .iter()
        .rev()
        .find(|e| e.kind == "policy_audit")
        .unwrap()
        .payload["hold_reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("8193 bytes, and the limit is 8192"),
        "{reason}"
    );
    store.close().await;
}

#[tokio::test]
async fn schema_fourteen_migration_preserves_pending_read_and_allows_private_creation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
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
    sqlx::raw_sql("DROP TABLE draft_sources; DROP TABLE draft_revisions; DROP TABLE drafts; PRAGMA user_version = 14;").execute(&pool).await.unwrap();
    pool.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(
        prompt["reading"]["read_result"]["encounter_id"],
        read.receipt_id
    );
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Create {
                    title: "After migration".into(),
                    body: "The remembered book inspired this draft.".into(),
                    inspirations: vec![Inspiration::Encounter(read.receipt_id)],
                },
            ),
        )
        .await
        .unwrap();
    assert_eq!(
        store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn source_revocation_cancels_scheduled_and_claimed_writing_completions() {
    for claim_before_revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let (id, _, _) = setup(&store).await;
        assert!(
            store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_number()
        );
        let claimed = if claim_before_revoke {
            store.claim().await.unwrap()
        } else {
            None
        };
        store
            .revoke_work(&owner(), &id, "revoke", &story().work_id)
            .await
            .unwrap();
        assert!(
            store.inspect_status(&owner(), &id).await.unwrap()["next_wake_active_ms"].is_null()
        );
        assert!(store.claim().await.unwrap().is_none());
        if let Some(job) = claimed {
            assert!(matches!(
                store
                    .finish_response(&job, response(&job, Action::Wait {}))
                    .await,
                Err(Error::Stale)
            ));
        }
        assert!(
            store.inspect_drafts(&owner(), &id, None).await.unwrap()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        store.close().await;
    }
}
