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
async fn create(s: &Store) -> String {
    s.create(
        &owner(),
        "create",
        include_str!("../../examples/mara.toml"),
        "UTC",
    )
    .await
    .unwrap()
    .id
}
fn response(j: &Job, a: Action) -> Response {
    let mut d = fixture_decision("creator");
    d.action = a;
    Response {
        life_id: j.life_id.clone(),
        epoch: j.epoch as u64,
        decision: d,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
async fn queued(s: &Store, id: &str) {
    let first = s.claim().await.unwrap().unwrap();
    s.finish_response(&first, response(&first, Action::Wait {}))
        .await
        .unwrap();
    s.set_contact_mute(&owner(), id, "mute", true)
        .await
        .unwrap();
    s.deliver(&owner(), id, "message", "A question")
        .await
        .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    s.finish_response(&j, response(&j, fixture_decision("creator").action))
        .await
        .unwrap();
}
#[tokio::test]
async fn muted_messages_wait_unread_through_sleep_restart_and_only_enter_context_after_unmute() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&s).await;
    let j = s.claim().await.unwrap().unwrap();
    let mut mute = response(
        &j,
        Action::ContactMute {
            participant: "creator".into(),
            muted: true,
        },
    );
    mute.decision.next_wake_seconds = Some(1);
    s.finish_response(&j, mute).await.unwrap();
    clock.advance(Duration::from_secs(1));
    let j = s.claim().await.unwrap().unwrap();
    s.finish_response(
        &j,
        response(
            &j,
            Action::Sleep {
                duration_seconds: 28800,
            },
        ),
    )
    .await
    .unwrap();
    clock.advance(Duration::from_secs(7200));
    s.deliver(&owner(), &id, "muted", "UNREAD_CANARY")
        .await
        .unwrap();
    assert!(s.claim().await.unwrap().is_none());
    let status = s.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(status["sleep"]["state"], "asleep");
    assert_eq!(status["contact_waiting"]["muted_inputs"], 1);
    assert_eq!(status["queue"]["pending"], 0);
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(21600));
    let j = s.claim().await.unwrap().unwrap();
    assert!(
        !s.inference_request(&j)
            .await
            .unwrap()
            .prompt
            .contains("UNREAD_CANARY")
    );
    s.finish_response(
        &j,
        response(
            &j,
            Action::ContactMute {
                participant: "creator".into(),
                muted: false,
            },
        ),
    )
    .await
    .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    assert!(
        s.inference_request(&j)
            .await
            .unwrap()
            .prompt
            .contains("UNREAD_CANARY")
    );
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    assert!(s.claim().await.unwrap().is_none());
    assert_eq!(
        s.inspect_status(&owner(), &id).await.unwrap()["contact_waiting"]["muted_inputs"],
        0
    );
    assert_eq!(
        s.events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "sleep_ended")
            .count(),
        1
    );
    s.close().await;
}
#[tokio::test]
async fn queued_reply_survives_restart_waits_for_resume_and_satisfies_connection_once() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&s).await;
    queued(&s, &id).await;
    let before = s.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(before["contact_waiting"]["outgoing_pending"], 1);
    assert_eq!(before["drives"]["needs"]["connection"]["unmet_need"], 0.5);
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    s.transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    s.set_contact_mute(&owner(), &id, "unmute", false)
        .await
        .unwrap();
    assert!(s.claim().await.unwrap().is_none());
    assert_eq!(
        s.inspect_status(&owner(), &id).await.unwrap()["contact_waiting"]["outgoing_pending"],
        1
    );
    s.transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    assert!(s.claim().await.unwrap().is_none());
    let after = s.inspect_status(&owner(), &id).await.unwrap();
    assert_eq!(after["contact_waiting"]["outgoing_pending"], 0);
    assert_eq!(after["drives"]["needs"]["connection"]["unmet_need"], 0.3);
    assert_eq!(after["drives"]["needs"]["rest"]["unmet_need"], 0.05);
    assert!(s.claim().await.unwrap().is_none());
    assert_eq!(s.inspect_status(&owner(), &id).await.unwrap(), after);
    assert_eq!(
        s.events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message")
            .count(),
        2
    );
    s.close().await;
}
#[tokio::test]
async fn late_block_cancels_queued_reply_and_changed_payload_cannot_bypass_dispatch_policy() {
    for tamper in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
            .await
            .unwrap();
        let id = create(&s).await;
        queued(&s, &id).await;
        if tamper {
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
            sqlx::query("UPDATE contact_outbox SET body = 'UNAPPROVED_CANARY'")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        } else {
            s.set_contact_boundary(&owner(), &id, "block", true)
                .await
                .unwrap();
            s.set_contact_boundary(&owner(), &id, "unblock", false)
                .await
                .unwrap();
        }
        s.set_contact_mute(&owner(), &id, "unmute", false)
            .await
            .unwrap();
        assert!(s.claim().await.unwrap().is_none());
        let events = s.events(&owner(), &id, 0).await.unwrap();
        assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
        assert!(
            !serde_json::to_string(&events)
                .unwrap()
                .contains("UNAPPROVED_CANARY")
        );
        let status = s.inspect_status(&owner(), &id).await.unwrap();
        assert_eq!(status["contact_waiting"]["outgoing_pending"], 0);
        assert_eq!(status["drives"]["needs"]["connection"]["unmet_need"], 0.5);
        s.close().await;
    }
}
#[tokio::test]
async fn full_muted_mailbox_does_not_prevent_self_scheduled_unmute() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("engine.toml"), "max_pending_inputs = 2\n").unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = create(&s).await;
    let j = s.claim().await.unwrap().unwrap();
    let mut mute = response(
        &j,
        Action::ContactMute {
            participant: "creator".into(),
            muted: true,
        },
    );
    mute.decision.next_wake_seconds = Some(1);
    s.finish_response(&j, mute).await.unwrap();
    s.deliver(&owner(), &id, "one", "UNREAD_ONE").await.unwrap();
    s.deliver(&owner(), &id, "two", "UNREAD_TWO").await.unwrap();
    assert!(matches!(
        s.deliver(&owner(), &id, "three", "UNREAD_THREE").await,
        Err(Error::Overloaded)
    ));
    clock.advance(Duration::from_secs(1));
    let j = s.claim().await.unwrap().unwrap();
    assert!(
        !s.inference_request(&j)
            .await
            .unwrap()
            .prompt
            .contains("UNREAD_")
    );
    s.finish_response(
        &j,
        response(
            &j,
            Action::ContactMute {
                participant: "creator".into(),
                muted: false,
            },
        ),
    )
    .await
    .unwrap();
    assert!(s.claim().await.unwrap().is_some());
    s.close().await;
}
#[tokio::test]
async fn mute_fences_inflight_result_but_retries_input_instead_of_discarding_it() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&s).await;
    let first = s.claim().await.unwrap().unwrap();
    s.finish_response(&first, response(&first, Action::Wait {}))
        .await
        .unwrap();
    s.deliver(&owner(), &id, "message", "A question")
        .await
        .unwrap();
    let old = s.claim().await.unwrap().unwrap();
    s.set_contact_mute(&owner(), &id, "mute", true)
        .await
        .unwrap();
    assert!(matches!(
        s.finish_response(&old, response(&old, fixture_decision("creator").action))
            .await,
        Err(Error::Stale)
    ));
    let new = s.claim().await.unwrap().unwrap();
    assert_eq!(new.receipt_id, old.receipt_id);
    assert_ne!(new.reservation_id, old.reservation_id);
    s.finish_response(&new, response(&new, fixture_decision("creator").action))
        .await
        .unwrap();
    assert_eq!(
        s.inspect_status(&owner(), &id).await.unwrap()["contact_waiting"]["outgoing_pending"],
        1
    );
    s.close().await;
}

#[tokio::test]
async fn restore_preserves_mute_but_never_revives_deferred_delivery() {
    use replicant_engine::continuity::{create_backup_key, restore_backup};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let s = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&s).await;
    queued(&s, &id).await;
    s.transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    let key = dir.path().join("key");
    create_backup_key(&key).unwrap();
    let archive = dir.path().join("archive");
    s.backup_life(&owner(), &id, &archive, &key).await.unwrap();
    let target = dir.path().join("restored");
    restore_backup(&archive, &key, &source.join("reasoning.key"), &target)
        .await
        .unwrap();
    let r = Store::with_clock(&target, Arc::new(TestClock::default()))
        .await
        .unwrap();
    assert_eq!(
        r.inspect_contacts(&owner(), &id).await.unwrap()["items"][0]["muted"],
        true
    );
    assert_eq!(
        r.inspect_status(&owner(), &id).await.unwrap()["contact_waiting"]["outgoing_pending"],
        0
    );
    r.set_contact_mute(&owner(), &id, "unmute", false)
        .await
        .unwrap();
    r.transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    assert!(r.claim().await.unwrap().is_none());
    assert_eq!(
        r.events(&owner(), &id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message")
            .count(),
        1
    );
    r.close().await;
    s.close().await;
}
#[tokio::test]
async fn muted_outbox_limit_rolls_back_an_excess_send() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("engine.toml"), "max_pending_inputs = 1\n").unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = create(&s).await;
    queued(&s, &id).await;
    s.deliver(&owner(), &id, "second", "Another question")
        .await
        .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    let sequence = s.get(&owner(), &id).await.unwrap().sequence;
    assert!(matches!(
        s.finish_response(&j, response(&j, fixture_decision("creator").action))
            .await,
        Err(Error::Overloaded)
    ));
    assert_eq!(s.get(&owner(), &id).await.unwrap().sequence, sequence);
    assert_eq!(
        s.inspect_status(&owner(), &id).await.unwrap()["contact_waiting"]["outgoing_pending"],
        1
    );
    s.close().await;
}
