use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Decision, Response, Usage},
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
async fn sleep(store: &Store, seconds: u64) -> Job {
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: seconds,
                },
            ),
        )
        .await
        .unwrap();
    job
}

#[tokio::test]
async fn conversation_interrupts_once_after_two_hours_and_preserves_burst_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    let old = sleep(&store, 8 * 3600).await;
    clock.advance(Duration::from_secs(2 * 3600));
    assert!(store.claim().await.unwrap().is_none());
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["work_state"], "asleep");
    assert_eq!(status["sleep"]["rest_ms"], 7200000);
    assert_eq!(before, store.get(&owner(), &id).await.unwrap().sequence);
    let denied = Principal {
        actor_id: "stranger".into(),
        ..owner()
    };
    assert!(matches!(
        store.deliver(&denied, &id, "bad", "hello").await,
        Err(Error::Denied)
    ));
    assert_eq!(before, store.get(&owner(), &id).await.unwrap().sequence);
    let receipt = store
        .deliver(&owner(), &id, "message", "Are you up?")
        .await
        .unwrap();
    assert_eq!(
        receipt,
        store
            .deliver(&owner(), &id, "message", "Are you up?")
            .await
            .unwrap()
    );
    store
        .deliver(&owner(), &id, "second", "I finished that book.")
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "awake");
    assert_eq!(status["sleep"]["wake_reason"], "message");
    assert_eq!(status["sleep"]["rest_ms"], 7200000);
    assert!(matches!(
        store
            .finish_response(&old, response(&old, Action::Wait {}))
            .await,
        Err(Error::Stale)
    ));
    assert!(matches!(
        store
            .capture_reasoning(&old, "fixture", "fixture", "late dream")
            .await,
        Err(Error::Stale)
    ));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(
        receipt,
        store
            .deliver(&owner(), &id, "message", "Are you up?")
            .await
            .unwrap()
    );
    for _ in 0..2 {
        let job = store.claim().await.unwrap().unwrap();
        if job.receipt_id == receipt["receipt_id"].as_str().unwrap() {
            let prompt: serde_json::Value =
                serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
            assert_eq!(prompt["wake"]["kind"], "interrupted_sleep");
            assert_eq!(prompt["message"], "Are you up?");
            assert_eq!(prompt["sleep"]["rest_ms"], 7200000);
        }
        store
            .finish_response(&job, response(&job, Action::Wait {}))
            .await
            .unwrap();
    }
    assert!(store.claim().await.unwrap().is_none());
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "sleep_ended").count(), 1);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "wake" && e.payload["kind"] == "interrupted_sleep")
            .count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 2);
    store.close().await;
}

#[tokio::test]
async fn pause_freezes_sleep_and_due_wake_commits_even_when_inference_budget_is_exhausted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "host_tokens_per_wall_hour = 32768\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    sleep(&store, 10).await;
    clock.advance(Duration::from_secs(3));
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(100));
    assert!(matches!(
        store.deliver(&owner(), &id, "paused", "hello").await,
        Err(Error::Stale)
    ));
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["sleep"]["remaining_ms"],
        7000
    );
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(6));
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(1));
    assert!(store.claim().await.unwrap().is_none());
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "awake");
    assert_eq!(status["sleep"]["rest_ms"], 10000);
    assert_eq!(status["sleep"]["wake_reason"], "completed");
    assert_eq!(status["work_state"], "host_budget_exhausted");
    clock.advance(Duration::from_secs(3600));
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "sleep_completed");
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn sleep_rejects_invalid_duration_conflicting_followup_and_pending_human_input() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = create(&store, "a").await;
    let job = store.claim().await.unwrap().unwrap();
    for duration_seconds in [0, 86400, u64::MAX] {
        assert!(matches!(
            store
                .finish_response(&job, response(&job, Action::Sleep { duration_seconds }))
                .await,
            Err(Error::Rejected(_))
        ));
    }
    let mut conflicting = response(
        &job,
        Action::Sleep {
            duration_seconds: 10,
        },
    );
    conflicting.decision.next_wake_seconds = Some(5);
    assert!(matches!(
        store.finish_response(&job, conflicting).await,
        Err(Error::Rejected(_))
    ));
    store
        .deliver(&owner(), &id, "new", "arrived during inference")
        .await
        .unwrap();
    assert!(matches!(
        store
            .finish_response(
                &job,
                response(
                    &job,
                    Action::Sleep {
                        duration_seconds: 10
                    }
                )
            )
            .await,
        Err(Error::Conflict)
    ));
    assert!(store.inspect_status(&owner(), &id).await.unwrap()["sleep"].is_null());
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: 10,
                },
            ),
        )
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "remove", "removed")
        .await
        .unwrap();
    store.close().await;
    drop(store);
    let store = Store::open(dir.path()).await.unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
}

#[tokio::test]
async fn missed_sleep_deadline_credits_intended_rest_once_without_inventing_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    sleep(&store, 8 * 3600).await;
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(7 * 86400));
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    // A delivery after the deadline is not classified as an interruption.
    store.deliver(&owner(), &id, "late", "hello").await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["rest_ms"], 8 * 3600000);
    assert_eq!(status["sleep"]["wake_reason"], "completed");
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "sleep_started").count(),
        1
    );
    assert_eq!(events.iter().filter(|e| e.kind == "sleep_ended").count(), 1);
    store.close().await;
}

#[tokio::test]
async fn exhausted_host_does_not_prevent_other_lives_finishing_sleep() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("engine.toml"),
        "host_tokens_per_wall_hour = 65536\n",
    )
    .unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&store, "a").await;
    let b = create(&store, "b").await;
    sleep(&store, 10).await;
    sleep(&store, 10).await;
    clock.advance(Duration::from_secs(10));
    assert!(store.claim().await.unwrap().is_none());
    for id in [&a, &b] {
        let status = store.inspect_status(&owner(), id).await.unwrap();
        assert_eq!(status["sleep"]["state"], "awake");
        assert_eq!(status["work_state"], "host_budget_exhausted");
    }
    store.close().await;
}

#[tokio::test]
async fn v4_migration_preserves_a_scheduled_wake_without_inventing_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = create(&store, "a").await;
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
    sqlx::raw_sql("DROP TABLE sleep_cycles; PRAGMA user_version = 4;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let store = Store::open(dir.path()).await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert!(status["sleep"].is_null());
    assert_eq!(status["next_wake_active_ms"], 0);
    sleep(&store, 10).await;
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["work_state"],
        "asleep"
    );
    store.close().await;
}

#[tokio::test]
async fn rest_pressure_projects_without_events_and_survives_interruption_pause_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "rest").await;
    clock.advance(Duration::from_secs(16 * 3600));
    let sequence = store.get(&owner(), &id).await.unwrap().sequence;
    for _ in 0..2 {
        let status = store.inspect_status(&owner(), &id).await.unwrap();
        assert_eq!(status["rest"]["pressure"], 1.0);
        assert_eq!(status["sequence"], sequence);
    }
    sleep(&store, 8 * 3600).await;
    clock.advance(Duration::from_secs(2 * 3600));
    store
        .deliver(&owner(), &id, "interrupt", "Are you up?")
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["rest"]["pressure"],
        0.75
    );
    store
        .transition(&owner(), &id, "pause-rest", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["rest"]["pressure"],
        0.75
    );
    store
        .transition(&owner(), &id, "resume-rest", "running")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["felt_state"]["rest"], "exhausted");
    assert!(prompt["rest"].is_null());
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: 6 * 3600,
                },
            ),
        )
        .await
        .unwrap();
    clock.advance(Duration::from_secs(6 * 3600));
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["rest"]["pressure"],
        0.0
    );
    clock.advance(Duration::from_secs(8 * 3600));
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["rest"]["pressure"],
        0.5
    );
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["rest"]["pressure"],
        0.5
    );
    store.close().await;
}

#[tokio::test]
async fn rest_migration_does_not_invent_prior_sleep_or_awake_pressure() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "migration").await;
    clock.advance(Duration::from_secs(16 * 3600));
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
    sqlx::raw_sql("DROP TABLE rest; PRAGMA user_version = 9;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["rest"]["pressure"], 0.0);
    assert_eq!(status["rest"]["updated_active_ms"], 16 * 3_600_000);
    store.close().await;
}

#[tokio::test]
async fn paired_interruption_context_changes_with_personality_without_forcing_a_reply() {
    let mut contexts = Vec::new();
    for (extraversion, judging, welcome, return_to_sleep) in
        [("0.80", "-0.80", 0.6, false), ("-0.80", "0.80", -0.6, true)]
    {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let seed = include_str!("../../examples/mara.toml")
            .replace("type = \"INTP\"", "")
            .replace(
                "extraversion = -0.40",
                &format!("extraversion = {extraversion}"),
            )
            .replace("judging = -0.25", &format!("judging = {judging}"));
        let id = store
            .create(&owner(), "paired", &seed, "UTC")
            .await
            .unwrap()
            .id;
        clock.advance(Duration::from_secs(16 * 3600));
        sleep(&store, 8 * 3600).await;
        clock.advance(Duration::from_secs(2 * 3600));
        store
            .deliver(&owner(), &id, "interrupt", "Are you up?")
            .await
            .unwrap();
        let job = store.claim().await.unwrap().unwrap();
        let prompt: serde_json::Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        let mut context = prompt["interruption"].clone();
        let cycle = context["cycle_id"].as_str().unwrap().to_owned();
        assert_eq!(context["rest_ms"], 7_200_000);
        assert_eq!(context["remaining_sleep_ms"], 21_600_000);
        assert_eq!(context["rest"], "exhausted");
        assert!(!prompt.to_string().contains("coordinates"));
        context.as_object_mut().unwrap().remove("cycle_id");
        contexts.push(context);
        let mut output = response(
            &job,
            if return_to_sleep {
                Action::Sleep {
                    duration_seconds: 6 * 3600,
                }
            } else {
                Action::Wait {}
            },
        );
        output.decision.interruption = Some(replicant_engine::inference::InterruptionAppraisal {
            cycle_id: "forged-cycle".into(),
            welcome,
        });
        let before = store.get(&owner(), &id).await.unwrap().sequence;
        assert!(matches!(
            store
                .finish_response(
                    &job,
                    Response {
                        decision: output.decision.clone(),
                        ..response(&job, Action::Wait {})
                    }
                )
                .await,
            Err(Error::Invalid)
        ));
        assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
        output.decision.interruption.as_mut().unwrap().cycle_id = cycle;
        store
            .finish_response(
                &job,
                Response {
                    decision: output.decision.clone(),
                    ..response(&job, Action::Wait {})
                },
            )
            .await
            .unwrap();
        // Sleep changes epoch; a replay is stale, while an unchanged epoch is idempotent.
        if return_to_sleep {
            assert!(matches!(
                store.finish_response(&job, output).await,
                Err(Error::Stale)
            ));
        } else {
            store.finish_response(&job, output).await.unwrap();
        }
        store.close().await;
        drop(store);
        let store = Store::with_clock(dir.path(), Arc::new(clock))
            .await
            .unwrap();
        let events = store.events(&owner(), &id, 0).await.unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "interruption_appraised")
                .count(),
            1
        );
        assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
        assert_eq!(
            store.inspect_status(&owner(), &id).await.unwrap()["work_state"],
            if return_to_sleep { "asleep" } else { "idle" }
        );
        store
            .deliver(&owner(), &id, "later", "Another message.")
            .await
            .unwrap();
        let job = store.claim().await.unwrap().unwrap();
        let mut invalid = response(&job, Action::Wait {});
        invalid.decision.interruption = Some(replicant_engine::inference::InterruptionAppraisal {
            cycle_id: events
                .iter()
                .find(|e| e.kind == "interruption_appraised")
                .unwrap()
                .payload["cycle_id"]
                .as_str()
                .unwrap()
                .into(),
            welcome: 0.0,
        });
        assert!(matches!(
            store.finish_response(&job, invalid).await,
            Err(Error::Invalid)
        ));
        store.close().await;
    }
    assert_ne!(contexts[0]["social_pull"], contexts[1]["social_pull"]);
    assert_ne!(contexts[0]["routine_pull"], contexts[1]["routine_pull"]);
    for key in [
        "rest",
        "mood",
        "rest_ms",
        "remaining_sleep_ms",
        "rule_version",
    ] {
        assert_eq!(contexts[0][key], contexts[1][key]);
    }
}

#[tokio::test]
async fn local_bedtime_context_tracks_midnight_and_dst_without_creating_sleep() {
    for (instant, bedtime, hours, tendency, local_suffix) in [
        (
            "2026-12-13T03:00:00Z",
            "23:00",
            "8",
            "approaching_bedtime",
            "22:00:00-05:00",
        ),
        (
            "2026-12-13T04:00:00Z",
            "23:00",
            "8",
            "usual_rest_window",
            "23:00:00-05:00",
        ),
        (
            "2026-12-13T11:59:00Z",
            "23:00",
            "8",
            "usual_rest_window",
            "06:59:00-05:00",
        ),
        (
            "2026-12-13T12:00:00Z",
            "23:00",
            "8",
            "outside_rest_window",
            "07:00:00-05:00",
        ),
        (
            "2026-03-08T06:30:00Z",
            "02:30",
            "0.5",
            "approaching_bedtime",
            "01:30:00-05:00",
        ),
        (
            "2026-03-08T07:30:00Z",
            "02:30",
            "0.5",
            "outside_rest_window",
            "03:30:00-04:00",
        ),
        (
            "2026-11-01T05:30:00Z",
            "23:00",
            "8",
            "usual_rest_window",
            "01:30:00-04:00",
        ),
        (
            "2026-11-01T06:30:00Z",
            "23:00",
            "8",
            "usual_rest_window",
            "01:30:00-05:00",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let clock = TestClock::default();
        let timestamp = chrono::DateTime::parse_from_rfc3339(instant)
            .unwrap()
            .timestamp() as u64;
        clock.advance(Duration::from_secs(timestamp));
        let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
            .await
            .unwrap();
        let seed = include_str!("../../examples/mara.toml")
            .replace("23:00", bedtime)
            .replace("target_hours = 8", &format!("target_hours = {hours}"));
        let id = store
            .create(&owner(), "bedtime", &seed, "UTC")
            .await
            .unwrap()
            .id;
        let before = store.get(&owner(), &id).await.unwrap().sequence;
        let status = store.inspect_status(&owner(), &id).await.unwrap();
        let routine = &status["daily_routine"];
        assert_eq!(routine["tendency"], tendency);
        assert!(
            routine["local_time"]
                .as_str()
                .unwrap()
                .ends_with(local_suffix)
        );
        assert!(status["sleep"].is_null());
        assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
        let job = store.claim().await.unwrap().unwrap();
        let prompt: serde_json::Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert_eq!(&prompt["daily_routine"], routine);
        store
            .finish_response(&job, response(&job, Action::Wait {}))
            .await
            .unwrap();
        assert!(store.claim().await.unwrap().is_none());
        assert!(store.inspect_status(&owner(), &id).await.unwrap()["sleep"].is_null());
        store.close().await;
    }
}

#[tokio::test]
async fn idle_bedtime_is_budgeted_once_per_local_night_and_missed_nights_are_not_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let start = chrono::DateTime::parse_from_rfc3339("2026-12-13T03:30:00Z")
        .unwrap()
        .timestamp() as u64;
    clock.advance(Duration::from_secs(start));
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "bedtime").await;
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    clock.advance(Duration::from_secs(30 * 60));
    let before = store.get(&owner(), &id).await.unwrap().sequence;
    store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(store.get(&owner(), &id).await.unwrap().sequence, before);
    let job = store.claim().await.unwrap().unwrap();
    let prompt: serde_json::Value =
        serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["wake"]["kind"], "bedtime");
    assert!(prompt["message"].is_null());
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(7 * 86400));
    assert!(store.claim().await.unwrap().is_none());
    store
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    assert!(store.claim().await.unwrap().is_none());
    let events = store.events(&owner(), &id, 0).await.unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "bedtime_opportunity")
            .count(),
        2
    );
    assert_eq!(
        events.iter().filter(|e| e.kind == "work_reserved").count(),
        3
    );
    assert_eq!(
        events.iter().filter(|e| e.kind == "sleep_started").count(),
        0
    );
    store.close().await;
}

#[tokio::test]
async fn repeated_dst_bedtime_and_backward_clock_cannot_duplicate_opportunity() {
    use std::sync::atomic::{AtomicU64, Ordering};
    struct AdjustableClock(Arc<AtomicU64>);
    impl replicant_engine::clock::Clock for AdjustableClock {
        fn now(&self) -> Duration {
            Duration::from_secs(self.0.load(Ordering::SeqCst))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let start = chrono::DateTime::parse_from_rfc3339("2026-11-01T05:00:00Z")
        .unwrap()
        .timestamp() as u64;
    let seconds = Arc::new(AtomicU64::new(start));
    let store = Store::with_clock(dir.path(), Arc::new(AdjustableClock(seconds.clone())))
        .await
        .unwrap();
    let seed = include_str!("../../examples/mara.toml").replace("23:00", "01:30");
    let id = store
        .create(&owner(), "fall", &seed, "UTC")
        .await
        .unwrap()
        .id;
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    seconds.store(start + 1800, Ordering::SeqCst);
    let job = store.claim().await.unwrap().unwrap();
    store
        .finish_response(&job, response(&job, Action::Wait {}))
        .await
        .unwrap();
    seconds.store(start + 5400, Ordering::SeqCst);
    assert_eq!(
        store.inspect_status(&owner(), &id).await.unwrap()["daily_routine"]["local_time"],
        "2026-11-01T01:30:00-05:00"
    );
    assert!(store.claim().await.unwrap().is_none());
    seconds.store(start + 1800, Ordering::SeqCst);
    assert!(store.claim().await.unwrap().is_none());
    assert_eq!(
        store
            .events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "bedtime_opportunity")
            .count(),
        1
    );
    store.close().await;
}

#[tokio::test]
async fn refresh_ends_sleep_and_removes_all_tiredness_once() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    clock.advance(Duration::from_secs(15 * 3600));
    sleep(&store, 8 * 3600).await;
    clock.advance(Duration::from_secs(60));
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["rest"]["felt"], "exhausted");
    let observer = Principal {
        role: Role::Observer,
        ..owner()
    };
    assert!(matches!(
        store.refresh(&observer, &id, "refresh").await,
        Err(Error::Denied)
    ));
    let life = store.refresh(&owner(), &id, "refresh").await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "awake");
    assert_eq!(status["sleep"]["wake_reason"], "refreshed_by_creator");
    assert_eq!(status["rest"]["pressure"], 0.0);
    // A replay changes nothing.
    let again = store.refresh(&owner(), &id, "refresh").await.unwrap();
    assert_eq!(life.epoch, again.epoch);
    let wake = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&wake).await.unwrap().prompt;
    let prompt: serde_json::Value = serde_json::from_str(&prompt).unwrap();
    assert_eq!(prompt["felt_state"]["rest"], "rested");
    assert_eq!(prompt["daily_routine"]["tendency"], "outside_rest_window");
    let choice = prompt["sleep_choice"].as_str().unwrap();
    assert!(choice.contains("nap (1800") && !choice.contains("28800"));
    // The same life hears about a full night when its bedtime comes.
    store.release(&wake).await.unwrap();
    clock.advance(Duration::from_secs(13 * 3600));
    let wake = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&wake).await.unwrap().prompt;
    let prompt: serde_json::Value = serde_json::from_str(&prompt).unwrap();
    assert!(prompt["sleep_choice"].as_str().unwrap().contains("28800"));
    store.close().await;
}

#[tokio::test]
async fn the_creator_can_put_a_life_to_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&store, "a").await;
    // A message that waits for an answer is never dropped.
    store.deliver(&owner(), &id, "hi", "Hello").await.unwrap();
    let put = async |key: &str, seconds| store.put_to_sleep(&owner(), &id, key, seconds).await;
    assert!(matches!(put("busy", None).await, Err(Error::Conflict)));
    while let Some(job) = store.claim().await.unwrap() {
        let prompt = store.inference_request(&job).await.unwrap().prompt;
        if prompt.contains("Hello") {
            assert!(matches!(put("busy", None).await, Err(Error::Conflict)));
        }
        let mut wait = response(&job, Action::Wait {});
        wait.decision.next_wake_seconds = Some(60);
        store.finish_response(&job, wait).await.unwrap();
    }
    clock.advance(Duration::from_secs(60));
    let interrupted = store.claim().await.unwrap().unwrap();
    let observer = Principal {
        role: Role::Observer,
        ..owner()
    };
    assert!(matches!(
        store.put_to_sleep(&observer, &id, "no", None).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        put("long", Some(86400)).await,
        Err(Error::Invalid)
    ));
    let life = put("sleep", Some(3600)).await.unwrap();
    let late = response(&interrupted, Action::Wait {});
    assert!(store.finish_response(&interrupted, late).await.is_err());
    assert_eq!(put("sleep", Some(3600)).await.unwrap().epoch, life.epoch);
    assert!(matches!(put("twice", None).await, Err(Error::Conflict)));
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "asleep");
    assert_eq!(status["sleep"]["started_by"], "creator");
    assert_eq!(status["sleep"]["remaining_ms"], 3_600_000);
    // The dream runs during the sleep.
    let dream = store.claim().await.unwrap().unwrap();
    let prompt = store.inference_request(&dream).await.unwrap().prompt;
    assert!(prompt.contains("dream_task"));
    store.release(&dream).await.unwrap();
    clock.advance(Duration::from_secs(3600));
    store.claim().await.unwrap();
    let status = store.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["wake_reason"], "completed");
    store.close().await;
}
