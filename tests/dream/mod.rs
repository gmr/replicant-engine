use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, Dream, GoalChange, Response, Usage},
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
    let mut output = response(
        &job,
        Action::Sleep {
            duration_seconds: 8 * 3600,
        },
    );
    output.decision.request_dream = true;
    store.finish_response(&job, output).await.unwrap();
    let review = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&review).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "sleep_review");
    // A dream cannot replace the review or skip its independent validation.
    let mut invalid = response(&review, Action::Wait {});
    invalid.decision.dream = Some(Dream {
        cycle_id: prompt["sleep_review"]["cycle_id"].as_str().unwrap().into(),
        evidence_ids: vec![read.receipt_id.clone()],
        scene: "Imagined scene".into(),
        remembered: None,
    });
    assert!(matches!(
        store.finish_response(&review, invalid).await,
        Err(Error::Rejected(_))
    ));
    store
        .finish_response(&review, response(&review, Action::Wait {}))
        .await
        .unwrap();
    let dream = store.claim().await.unwrap().unwrap();
    (id, read.receipt_id, dream)
}
async fn output(store: &Store, job: &Job, evidence: &str, remembered: Option<&str>) -> Response {
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "dream");
    assert!(prompt.get("reading").is_none());
    assert!(prompt.get("goals").is_none());
    assert!(prompt.get("message").is_none());
    let mut result = response(job, Action::Wait {});
    result.decision.dream = Some(Dream {
        cycle_id: prompt["dream_task"]["cycle_id"].as_str().unwrap().into(),
        evidence_ids: vec![evidence.into()],
        scene: "PRIVATE_SCENE: Jo borrowed a book and rewrote every ending.".into(),
        remembered: remembered.map(str::to_owned),
    });
    result
}
#[tokio::test]
async fn dream_recall_is_imagined_only_after_waking_and_cannot_establish_a_goal() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounter, job) = setup(&store).await;
    let result = output(
        &store,
        &job,
        &encounter,
        Some("I imagined a book whose endings changed."),
    )
    .await;
    store.finish_response(&job, result).await.unwrap();
    let memories = store.inspect_memories(&owner(), &id, None).await.unwrap();
    assert!(
        !memories["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["origin"] == "dream")
    );
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(8 * 3600));
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let wake = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&wake).await.unwrap().prompt).unwrap();
    let dream = prompt["reading"]["memories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["origin"] == "dream")
        .unwrap();
    assert_eq!(
        dream["assessment"],
        "I imagined a book whose endings changed."
    );
    assert_eq!(dream["independent_evidence"], false);
    assert!(!prompt.to_string().contains("PRIVATE_SCENE"));
    let mut invalid = response(&wake, Action::Wait {});
    invalid.decision.goal = Some(GoalChange::SetReading {
        encounter_id: job.receipt_id.clone(),
        intention: "Prove the dream happened".into(),
        expires_after_seconds: 3600,
    });
    assert!(matches!(
        store.finish_response(&wake, invalid).await,
        Err(Error::Invalid)
    ));
    store
        .finish_response(
            &wake,
            response(
                &wake,
                Action::Create {
                    title: "The changing ending".into(),
                    body: "An imagined ending became a private story.".into(),
                    inspirations: vec![replicant_engine::policy::Inspiration::Dream(
                        job.receipt_id.clone(),
                    )],
                },
            ),
        )
        .await
        .unwrap();
    let draft = store.inspect_drafts(&owner(), &id, None).await.unwrap();
    assert_eq!(draft["items"][0]["inspirations"][0]["kind"], "dream");
    assert_eq!(draft["items"][0]["independent_evidence"], false);
    let memories = store
        .inspect_memories(&owner(), &id, Some("endings"))
        .await
        .unwrap();
    assert!(
        memories["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["origin"] == "dream")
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
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "dream_recorded")
            .count(),
        1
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
async fn interrupted_dream_output_is_discarded_and_cannot_send_or_reuse_foreign_sources() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounter, job) = setup(&store).await;
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let invalid = output(&store, &job, "other-life-encounter", Some("invented")).await;
    assert!(matches!(
        store.finish_response(&job, invalid).await,
        Err(Error::Rejected(_))
    ));
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    assert!(matches!(
        store
            .finish_response(
                &job,
                response(
                    &job,
                    replicant_engine::inference::fixture_decision("creator").action
                )
            )
            .await,
        Err(Error::Rejected(_))
    ));
    let late = output(&store, &job, &encounter, Some("discard this")).await;
    clock.advance(Duration::from_secs(2 * 3600));
    store
        .deliver(&owner(), &id, "interrupt", "Are you up?")
        .await
        .unwrap();
    assert!(matches!(
        store.finish_response(&job, late).await,
        Err(Error::Stale)
    ));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let wake = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&wake).await.unwrap().prompt;
    assert!(!prompt.contains("discard this"));
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "dream_recorded")
            .count(),
        0
    );
    store.close().await;
}

#[tokio::test]
async fn forgotten_or_declined_dreams_do_not_enter_ordinary_recall() {
    for decline in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let (id, encounter, job) = setup(&store).await;
        let result = if decline {
            response(&job, Action::Wait {})
        } else {
            output(&store, &job, &encounter, None).await
        };
        store.finish_response(&job, result).await.unwrap();
        clock.advance(Duration::from_secs(8 * 3600));
        let wake = store.claim().await.unwrap().unwrap();
        store
            .finish_response(&wake, response(&wake, Action::Wait {}))
            .await
            .unwrap();
        assert!(
            !store.inspect_memories(&owner(), &id, None).await.unwrap()["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["origin"] == "dream")
        );
        assert_eq!(
            store
                .events(&owner(), &id, 0)
                .await
                .unwrap()
                .iter()
                .filter(|e| e.kind == "dream_recorded")
                .count(),
            usize::from(!decline)
        );
        store.close().await;
    }
}

#[tokio::test]
async fn a_failed_sleep_review_does_not_hold_back_the_dream() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::with_clock(root.path(), Arc::new(TestClock::default()))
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
    store
        .grant_work(&owner(), &id, "grant", &story())
        .await
        .unwrap();
    let read = store.claim().await.unwrap().unwrap();
    let work = Action::Read {
        work_id: story().work_id,
        revision: story().revision(),
    };
    store
        .finish_response(&read, response(&read, work))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let mut sleep = response(
        &job,
        Action::Sleep {
            duration_seconds: 8 * 3600,
        },
    );
    sleep.decision.request_dream = true;
    store.finish_response(&job, sleep).await.unwrap();
    let mut next = store.claim().await.unwrap().unwrap();
    for _ in 0..10 {
        let prompt: serde_json::Value =
            serde_json::from_str(&store.inference_request(&next).await.unwrap().prompt).unwrap();
        if prompt["wake"]["kind"] != "sleep_review" {
            break;
        }
        let error =
            replicant_engine::inference::InferenceError::DecodeFailed("trailing_text".into());
        store.fail_inference(&next, &error).await.unwrap();
        // Before the fix, nothing could be claimed here: the dream waited for
        // the review, which nothing would run again.
        next = store
            .claim()
            .await
            .unwrap()
            .expect("the dream is claimable");
    }
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&next).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "dream");
}

#[tokio::test]
async fn dream_restart_and_deadline_fence_old_attempts_without_blocking_wake() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounter, old) = setup(&store).await;
    let late = output(&store, &old, &encounter, Some("old attempt")).await;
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
    let result = output(&store, &job, &encounter, Some("past deadline")).await;
    clock.advance(Duration::from_secs(8 * 3600));
    assert!(matches!(
        store.finish_response(&job, result).await,
        Err(Error::Stale)
    ));
    let wake = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&wake, response(&wake, Action::Wait {}))
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "awake");
    assert_eq!(status["dream"]["status"], "cancelled");
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn revoking_a_dream_source_fences_generation_and_removes_it_from_retry_context() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let (id, encounter, old) = setup(&store).await;
    let late = output(&store, &old, &encounter, Some("revoked source")).await;
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    assert!(matches!(
        store.finish_response(&old, late).await,
        Err(Error::Stale)
    ));
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert!(
        prompt["dream_task"]["sources"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let invalid = output(&store, &job, &encounter, Some("revoked source")).await;
    assert!(matches!(
        store.finish_response(&job, invalid).await,
        Err(Error::Rejected(_))
    ));
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["dream"]["status"],
        "declined"
    );
    store.close().await;
}
