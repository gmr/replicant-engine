use replicant_engine::{
    clock::TestClock,
    continuity::{Job, PEER_FIXTURE_MESSAGE, Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::{sync::Arc, time::Duration};
pub(super) fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
pub(super) fn response(j: &Job, action: Action) -> Response {
    let mut decision = fixture_decision("creator");
    decision.action = action;
    Response {
        life_id: j.life_id.clone(),
        epoch: j.epoch as u64,
        decision,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
}
pub(super) async fn finish(s: &Store, action: Action) -> Job {
    let j = s.claim().await.unwrap().unwrap();
    s.finish_response(&j, response(&j, action)).await.unwrap();
    j
}
pub(super) async fn act(s: &Store, id: &str, action: Action) {
    s.deliver(
        &owner(),
        id,
        &uuid::Uuid::new_v4().to_string(),
        "Choose freely.",
    )
    .await
    .unwrap();
    let j = finish(s, action).await;
    assert_eq!(j.life_id, id);
}
pub(super) async fn setup() -> (tempfile::TempDir, TestClock, Arc<Store>, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let mut ids = vec![];
    for key in ["a", "b"] {
        ids.push(
            s.create(
                &owner(),
                key,
                include_str!("../../examples/mara.toml"),
                "UTC",
            )
            .await
            .unwrap()
            .id,
        );
        finish(&s, Action::Wait {}).await;
    }
    let offer = s
        .introduce(&owner(), &ids[0], &ids[1], "intro", "An introduction.")
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    for _ in 0..2 {
        finish(
            &s,
            Action::RespondIntroduction {
                invitation_id: offer["offer_id"].as_str().unwrap().into(),
                accept: true,
            },
        )
        .await;
    }
    s.process_introductions().await.unwrap();
    (dir, clock, s, ids[0].clone(), ids[1].clone())
}
fn approach(peer: &str, reason: &str) -> Action {
    Action::Approach {
        recipient: peer.into(),
        body: PEER_FIXTURE_MESSAGE.into(),
        reason: reason.into(),
    }
}
fn reply(peer: &str) -> Action {
    Action::Send {
        recipient: peer.into(),
        body: PEER_FIXTURE_MESSAGE.into(),
    }
}
pub(super) async fn opt(s: &Store, id: &str, peer: &str, enabled: bool) {
    act(
        s,
        id,
        Action::ContactProactive {
            participant: peer.into(),
            enabled,
        },
    )
    .await;
}
async fn outgoing(s: &Store, id: &str) -> usize {
    s.events(&owner(), id, 0)
        .await
        .unwrap()
        .iter()
        .filter(|e| e.kind == "message" && e.payload["sender_id"] == id)
        .count()
}
async fn pending(s: &Store, id: &str) -> i64 {
    s.inspect_status(&owner(), id).await.unwrap()["contact_waiting"]["outgoing_pending"]
        .as_i64()
        .unwrap()
}
#[tokio::test]
async fn peer_send_requires_opt_in_or_real_reply_and_never_discloses_arbitrary_prose() {
    let (_dir, _clock, s, a, b) = setup().await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    assert_eq!(pending(&s, &a).await, 0);
    opt(&s, &b, &a, true).await;
    act(&s, &a, reply(&b)).await; // An ordinary creator message is not a peer reply.
    assert_eq!(pending(&s, &a).await, 0);
    act(
        &s,
        &a,
        Action::Approach {
            recipient: b.clone(),
            body: "PRIVATE_CANARY".into(),
            reason: "Meet".into(),
        },
    )
    .await;
    act(&s, &a, approach(&uuid::Uuid::new_v4().to_string(), "Guess")).await;
    assert_eq!(pending(&s, &a).await, 0);
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    assert_eq!(pending(&s, &a).await, 1);
    assert_eq!(outgoing(&s, &a).await, 0);
    s.process_peer_messages().await.unwrap();
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, b);
    let prompt: serde_json::Value =
        serde_json::from_str(&s.inference_request(&j).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["message_sender"]["id"], a);
    assert_eq!(prompt["message_sender"]["kind"], "replicant");
    assert_eq!(prompt["message"], PEER_FIXTURE_MESSAGE);
    assert!(!prompt.to_string().contains("PRIVATE_CANARY"));
    let creator = Principal {
        role: Role::Participant,
        life_scope: b.clone(),
        ..owner()
    };
    assert!(
        !s.events(&creator, &b, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "message" && e.payload["sender_id"] == a)
    );
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    assert_eq!(outgoing(&s, &a).await, 1);
    s.close().await;
}
#[tokio::test]
async fn six_message_limit_daily_approach_and_new_reason_survive_restart() {
    let (dir, clock, s, a, b) = setup().await;
    opt(&s, &a, &b, true).await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    s.process_peer_messages().await.unwrap();
    for hop in 2..=6 {
        let recipient = if hop % 2 == 0 { &a } else { &b };
        finish(&s, reply(recipient)).await;
        s.process_peer_messages().await.unwrap();
    }
    // Six is the complete exchange, not six messages in each direction.
    finish(&s, reply(&b)).await;
    assert_eq!(pending(&s, &a).await, 0);
    assert_eq!(outgoing(&s, &a).await, 3);
    assert_eq!(outgoing(&s, &b).await, 3);
    act(&s, &b, approach(&a, "A different topic")).await;
    assert_eq!(pending(&s, &b).await, 0);
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    clock.advance(Duration::from_secs(86400));
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    assert_eq!(pending(&s, &a).await, 0);
    act(&s, &a, approach(&b, "A new reading opportunity")).await;
    assert_eq!(pending(&s, &a).await, 1);
    s.process_peer_messages().await.unwrap();
    assert_eq!(outgoing(&s, &a).await, 4);
    s.close().await;
}
#[tokio::test]
async fn paused_or_muted_recipient_defers_delivery_then_unmuted_message_wakes_sleep() {
    let (_dir, clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    act(
        &s,
        &b,
        Action::ContactMute {
            participant: a.clone(),
            muted: true,
        },
    )
    .await;
    act(
        &s,
        &b,
        Action::Sleep {
            duration_seconds: 28800,
        },
    )
    .await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    s.process_peer_messages().await.unwrap();
    assert_eq!(pending(&s, &a).await, 1);
    assert_eq!(
        s.inspect_status(&owner(), &b).await.unwrap()["sleep"]["state"],
        "asleep"
    );
    // An ordinary human message wakes B so it can choose to unmute A.
    act(
        &s,
        &b,
        Action::ContactMute {
            participant: a.clone(),
            muted: false,
        },
    )
    .await;
    act(
        &s,
        &b,
        Action::Sleep {
            duration_seconds: 28800,
        },
    )
    .await;
    s.transition(&owner(), &b, "pause", "paused").await.unwrap();
    clock.advance(Duration::from_secs(3600));
    s.process_peer_messages().await.unwrap();
    assert_eq!(pending(&s, &a).await, 1);
    s.transition(&owner(), &b, "resume", "running")
        .await
        .unwrap();
    s.process_peer_messages().await.unwrap();
    assert_eq!(pending(&s, &a).await, 0);
    assert_eq!(
        s.inspect_status(&owner(), &b).await.unwrap()["sleep"]["state"],
        "awake"
    );
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, b);
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    s.close().await;
}
#[tokio::test]
async fn block_or_opt_out_then_reversal_never_revives_queued_messages() {
    for change in ["recipient-block", "source-block", "opt-out"] {
        let (_dir, _clock, s, a, b) = setup().await;
        opt(&s, &b, &a, true).await;
        act(&s, &a, approach(&b, "Meet after our introduction")).await;
        let (actor, peer) = if change == "source-block" {
            (&a, &b)
        } else {
            (&b, &a)
        };
        if change == "opt-out" {
            opt(&s, actor, peer, false).await;
            opt(&s, actor, peer, true).await;
        } else {
            act(
                &s,
                actor,
                Action::ContactBoundary {
                    participant: peer.clone(),
                    blocked: true,
                },
            )
            .await;
            act(
                &s,
                actor,
                Action::ContactBoundary {
                    participant: peer.clone(),
                    blocked: false,
                },
            )
            .await;
        }
        s.process_peer_messages().await.unwrap();
        assert_eq!(pending(&s, &a).await, 0);
        assert_eq!(outgoing(&s, &a).await, 0);
        assert!(s.claim().await.unwrap().is_none());
        s.close().await;
    }
}
#[tokio::test]
async fn recipient_commit_then_source_failure_reconciles_once_before_reply_delivery() {
    let (dir, clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&a)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE commit_fault(id TEXT REFERENCES identity(life_id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_ack AFTER UPDATE OF status ON contact_outbox WHEN NEW.status='delivered' BEGIN INSERT INTO commit_fault VALUES ('missing'); END;").execute(&pool).await.unwrap();
    assert!(s.process_peer_messages().await.is_err());
    assert_eq!(outgoing(&s, &a).await, 0);
    let j = finish(&s, reply(&a)).await;
    assert_eq!(j.life_id, b);
    assert_eq!(pending(&s, &b).await, 1);
    sqlx::raw_sql("DROP TRIGGER fail_ack; DROP TABLE commit_fault;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    s.process_peer_messages().await.unwrap();
    s.process_peer_messages().await.unwrap();
    assert_eq!(outgoing(&s, &a).await, 1);
    assert_eq!(outgoing(&s, &b).await, 1);
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, a);
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    assert!(s.claim().await.unwrap().is_none());
    s.close().await;
}
#[tokio::test]
async fn two_concurrent_approaches_share_the_same_pair_rate_limit() {
    let (_dir, _clock, s, a, b) = setup().await;
    opt(&s, &a, &b, true).await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    act(&s, &b, approach(&a, "Compare our reading interests")).await;
    assert_eq!(pending(&s, &a).await + pending(&s, &b).await, 2);
    s.process_peer_messages().await.unwrap();
    assert_eq!(outgoing(&s, &a).await + outgoing(&s, &b).await, 1);
    assert_eq!(pending(&s, &a).await + pending(&s, &b).await, 0);
    s.close().await;
}

#[tokio::test]
async fn sender_block_during_peer_inference_fences_reply_even_after_unblocking() {
    let (_dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    s.process_peer_messages().await.unwrap();
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, b);
    act(
        &s,
        &a,
        Action::ContactBoundary {
            participant: b.clone(),
            blocked: true,
        },
    )
    .await;
    act(
        &s,
        &a,
        Action::ContactBoundary {
            participant: b.clone(),
            blocked: false,
        },
    )
    .await;
    s.finish_response(&j, response(&j, reply(&a)))
        .await
        .unwrap();
    s.process_peer_messages().await.unwrap();
    assert_eq!(outgoing(&s, &b).await, 0);
    assert_eq!(pending(&s, &b).await, 0);
    s.close().await;
}
#[tokio::test]
async fn queued_payload_is_reassessed_and_source_pause_defers_without_new_inference() {
    let (dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    s.transition(&owner(), &a, "pause", "paused").await.unwrap();
    s.process_peer_messages().await.unwrap();
    assert_eq!(pending(&s, &a).await, 1);
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&a)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE contact_outbox SET body='PRIVATE_CANARY' WHERE status='pending'")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    s.transition(&owner(), &a, "resume", "running")
        .await
        .unwrap();
    s.process_peer_messages().await.unwrap();
    assert_eq!(pending(&s, &a).await, 0);
    assert_eq!(outgoing(&s, &a).await, 0);
    assert!(
        !s.events(&owner(), &b, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.payload.to_string().contains("PRIVATE_CANARY"))
    );
    s.close().await;
}

#[tokio::test]
async fn daemon_routes_fixture_replies_to_peer_and_stops_the_exchange() {
    let (_dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    act(&s, &a, approach(&b, "Meet after our introduction")).await;
    let app = replicant_engine::daemon::App::new(s.clone(), Duration::from_millis(1));
    let worker = tokio::spawn(app.clone().worker());
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let events = s.events(&owner(), &a, 0).await.unwrap();
            let incoming_six = events.iter().find(|e| {
                e.kind == "message"
                    && e.payload["sender_id"] == b
                    && e.payload["automatic_message_number"] == 6
            });
            if let Some(last) = incoming_six {
                let pool = sqlx::SqlitePool::connect(&format!(
                    "sqlite://{}",
                    _dir.path()
                        .join("lives")
                        .join(&a)
                        .join("life.sqlite")
                        .display()
                ))
                .await
                .unwrap();
                let status: String =
                    sqlx::query_scalar("SELECT job_status FROM inbox WHERE receipt_id=?")
                        .bind(&last.cause)
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                pool.close().await;
                if status == "done" {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    app.shutdown.cancel();
    worker.await.unwrap();
    assert_eq!(outgoing(&s, &a).await, 3);
    assert_eq!(outgoing(&s, &b).await, 3);
    assert_eq!(pending(&s, &a).await + pending(&s, &b).await, 0);
    for id in [&a, &b] {
        let participant = Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner()
        };
        assert!(
            !s.events(&participant, id, 0)
                .await
                .unwrap()
                .iter()
                .any(|e| e.payload["sender_id"] == *id)
        );
    }
    s.close().await;
}
