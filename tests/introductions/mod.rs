use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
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
async fn create(s: &Store, key: &str) -> String {
    let id = s
        .create(
            &owner(),
            key,
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, id);
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    id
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
async fn respond(s: &Store, offer: &str, ids: &[String], accept: bool) {
    let mut remaining = ids.len();
    while remaining > 0 {
        let j = s.claim().await.unwrap().unwrap();
        assert!(ids.contains(&j.life_id));
        s.finish_response(
            &j,
            response(
                &j,
                Action::RespondIntroduction {
                    invitation_id: offer.into(),
                    accept,
                },
            ),
        )
        .await
        .unwrap();
        remaining -= 1;
    }
}
async fn invite(s: &Store, a: &str, b: &str, key: &str) -> String {
    let value = s
        .introduce(&owner(), a, b, key, "You both enjoy reading.")
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    value["offer_id"].as_str().unwrap().into()
}
async fn state(s: &Store, id: &str) -> Value {
    s.inspect_invitations(&owner(), id).await.unwrap()
}
#[tokio::test]
async fn mutual_consent_establishes_once_and_a_known_replicant_can_introduce_two_contacts() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let c = create(&s, "c").await;
    let ab = invite(&s, &a, &b, "ab").await;
    assert!(
        state(&s, &a).await["acquaintances"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let first = s.claim().await.unwrap().unwrap();
    s.finish_response(
        &first,
        response(
            &first,
            Action::RespondIntroduction {
                invitation_id: ab.clone(),
                accept: true,
            },
        ),
    )
    .await
    .unwrap();
    s.process_introductions().await.unwrap();
    assert!(
        state(&s, &a).await["acquaintances"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let second = s.claim().await.unwrap().unwrap();
    s.finish_response(
        &second,
        response(
            &second,
            Action::RespondIntroduction {
                invitation_id: ab.clone(),
                accept: true,
            },
        ),
    )
    .await
    .unwrap();
    s.process_introductions().await.unwrap();
    let bc = invite(&s, &b, &c, "bc").await;
    respond(&s, &bc, &[b.clone(), c.clone()], true).await;
    s.process_introductions().await.unwrap();
    assert_eq!(
        state(&s, &b).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    s.deliver(&owner(), &b, "opportunity", "Choose what you want to do.")
        .await
        .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, b);
    s.finish_response(
        &j,
        response(
            &j,
            Action::Introduce {
                left: a.clone(),
                right: c.clone(),
            },
        ),
    )
    .await
    .unwrap();
    s.process_introductions().await.unwrap();
    let ac = state(&s, &a).await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(state(&s, &a).await["items"][0]["introducer_id"], b);
    respond(&s, &ac, &[a.clone(), c.clone()], true).await;
    s.process_introductions().await.unwrap();
    let before = state(&s, &a).await;
    s.process_introductions().await.unwrap();
    assert_eq!(state(&s, &a).await, before);
    assert_eq!(before["acquaintances"].as_array().unwrap().len(), 2);
    for id in [&a, &b, &c] {
        s.rebuild_graph(&owner(), id).await.unwrap();
        let graph = s.inspect_graph(&owner(), id, None, None).await.unwrap();
        assert_eq!(
            graph["edges"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["kind"] == "KNOWS")
                .count(),
            2
        );
        assert!(
            !graph["edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["kind"] == "INVITED")
        );
        assert_eq!(
            s.events(&owner(), id, 0)
                .await
                .unwrap()
                .iter()
                .filter(|e| e.kind == "acquaintance_established")
                .count(),
            2
        );
    }
    s.close().await;
}
#[tokio::test]
async fn decline_and_late_block_never_establish_a_contact() {
    for block in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
            .await
            .unwrap();
        let a = create(&s, "a").await;
        let b = create(&s, "b").await;
        let offer = invite(&s, &a, &b, "offer").await;
        let j = s.claim().await.unwrap().unwrap();
        s.finish_response(
            &j,
            response(
                &j,
                Action::RespondIntroduction {
                    invitation_id: offer.clone(),
                    accept: true,
                },
            ),
        )
        .await
        .unwrap();
        let j = s.claim().await.unwrap().unwrap();
        let action = if block {
            Action::ContactBoundary {
                participant: if j.life_id == a { b.clone() } else { a.clone() },
                blocked: true,
            }
        } else {
            Action::RespondIntroduction {
                invitation_id: offer,
                accept: false,
            }
        };
        s.finish_response(&j, response(&j, action)).await.unwrap();
        if block {
            // Unblocking before the broker runs must not revive the invitation.
            s.deliver(&owner(), &j.life_id, "unblock-opportunity", "Choose freely")
                .await
                .unwrap();
            let next = s.claim().await.unwrap().unwrap();
            assert_eq!(next.life_id, j.life_id);
            s.finish_response(
                &next,
                response(
                    &next,
                    Action::ContactBoundary {
                        participant: if j.life_id == a { b.clone() } else { a.clone() },
                        blocked: false,
                    },
                ),
            )
            .await
            .unwrap();
        }
        s.process_introductions().await.unwrap();
        for id in [&a, &b] {
            s.rebuild_graph(&owner(), id).await.unwrap();
            let graph = s.inspect_graph(&owner(), id, None, None).await.unwrap();
            assert!(
                !graph["edges"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["kind"] == "KNOWS" || e["kind"] == "INVITED")
            );
            let view = state(&s, id).await;
            assert!(view["acquaintances"].as_array().unwrap().is_empty());
            assert!(matches!(
                view["items"][0]["status"].as_str(),
                Some("declined" | "cancelled")
            ));
        }
        s.close().await;
    }
}
#[tokio::test]
async fn guessed_peers_agent_introducers_unrelated_operators_and_insufficient_scope_are_denied() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    for p in [
        Principal {
            role: Role::Agent,
            life_scope: format!("{a},{b}"),
            ..owner()
        },
        Principal {
            actor_id: "unrelated".into(),
            ..owner()
        },
        Principal {
            role: Role::Participant,
            life_scope: a.clone(),
            ..owner()
        },
    ] {
        assert!(matches!(
            s.introduce(&p, &a, &b, "offer", "Hello").await,
            Err(Error::Denied)
        ));
    }
    let human = Principal {
        role: Role::Participant,
        life_scope: format!("{a},{b}"),
        ..owner()
    };
    let token = s.issue_credential(&human).await.unwrap();
    let human = s.authenticate(&token).await.unwrap();
    assert!(s.introduce(&human, &a, &b, "offer", "Hello").await.is_ok());
    s.deliver(&owner(), &a, "guess", "Choose freely")
        .await
        .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    s.finish_response(
        &j,
        response(
            &j,
            Action::Introduce {
                left: b.clone(),
                right: uuid::Uuid::new_v4().to_string(),
            },
        ),
    )
    .await
    .unwrap();
    assert!(
        !s.events(&owner(), &a, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "introduction_offered" && e.cause == j.receipt_id)
    );
    s.close().await;
}
#[tokio::test]
async fn invitations_do_not_interrupt_sleep_and_expire_using_active_time() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    s.deliver(&owner(), &a, "sleep", "Choose freely")
        .await
        .unwrap();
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
    invite(&s, &a, &b, "offer").await;
    assert_eq!(
        s.inspect_status(&owner(), &a).await.unwrap()["sleep"]["state"],
        "asleep"
    );
    s.transition(&owner(), &a, "pause-a", "paused")
        .await
        .unwrap();
    s.transition(&owner(), &b, "pause-b", "paused")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(8 * 86400));
    s.process_introductions().await.unwrap();
    assert_eq!(state(&s, &a).await["items"][0]["status"], "pending");
    s.transition(&owner(), &a, "resume-a", "running")
        .await
        .unwrap();
    s.transition(&owner(), &b, "resume-b", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(7 * 86400));
    s.process_introductions().await.unwrap();
    assert_eq!(state(&s, &a).await["items"][0]["status"], "expired");
    assert!(
        state(&s, &b).await["acquaintances"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.close().await;
}
#[tokio::test]
async fn partial_commit_replays_without_duplicate_invitations_or_contacts() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let source = if a < b { a.clone() } else { b.clone() };
    let peer = if a < b { b.clone() } else { a.clone() };
    let offer = s
        .introduce(&owner(), &a, &b, "offer", "A public introduction.")
        .await
        .unwrap()["offer_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&source)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE commit_fault (id TEXT REFERENCES identity(life_id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_intro AFTER INSERT ON invitations BEGIN INSERT INTO commit_fault VALUES ('missing'); END;").execute(&pool).await.unwrap();
    assert!(s.process_introductions().await.is_err());
    assert!(
        state(&s, &source).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(state(&s, &peer).await["items"].as_array().unwrap().len(), 1);
    sqlx::query("DROP TRIGGER fail_intro")
        .execute(&pool)
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    respond(&s, &offer, &[a.clone(), b.clone()], true).await;
    sqlx::raw_sql("CREATE TRIGGER fail_contact AFTER INSERT ON acquaintances BEGIN INSERT INTO commit_fault VALUES ('missing'); END;").execute(&pool).await.unwrap();
    assert!(s.process_introductions().await.is_err());
    assert!(
        state(&s, &source).await["acquaintances"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state(&s, &peer).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    sqlx::raw_sql("DROP TRIGGER fail_contact; DROP TABLE commit_fault;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    for id in [&a, &b] {
        assert_eq!(
            state(&s, id).await["acquaintances"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let events = s.events(&owner(), id, 0).await.unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "introduction_received")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "acquaintance_established")
                .count(),
            1
        );
    }
    s.close().await;
}

#[tokio::test]
async fn restoring_one_life_retains_history_but_requires_fresh_social_consent() {
    use replicant_engine::continuity::{create_backup_key, restore_backup};
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let s = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let c = create(&s, "c").await;
    let offer = invite(&s, &a, &b, "ab").await;
    respond(&s, &offer, &[a.clone(), b], true).await;
    s.process_introductions().await.unwrap();
    invite(&s, &a, &c, "ac").await;
    s.transition(&owner(), &a, "pause", "paused").await.unwrap();
    let key = dir.path().join("key");
    create_backup_key(&key).unwrap();
    let archive = dir.path().join("archive");
    s.backup_life(&owner(), &a, &archive, &key).await.unwrap();
    let target = dir.path().join("restored");
    restore_backup(&archive, &key, &source.join("reasoning.key"), &target)
        .await
        .unwrap();
    let r = Store::with_clock(&target, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let restored = state(&r, &a).await;
    assert!(restored["acquaintances"].as_array().unwrap().is_empty());
    assert!(
        restored["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["status"] == "cancelled")
    );
    r.process_introductions().await.unwrap();
    r.rebuild_graph(&owner(), &a).await.unwrap();
    let graph = r.inspect_graph(&owner(), &a, None, None).await.unwrap();
    assert!(
        !graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "KNOWS" || e["kind"] == "INVITED")
    );
    assert!(
        r.events(&owner(), &a, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "acquaintance_established")
    );
    r.close().await;
    s.close().await;
}

async fn act(s: &Store, id: &str, key: &str, action: Action) {
    s.deliver(&owner(), id, key, "Choose freely").await.unwrap();
    let job = s.claim().await.unwrap().unwrap();
    assert_eq!(job.life_id, id);
    s.finish_response(&job, response(&job, action))
        .await
        .unwrap();
}
async fn database(root: &std::path::Path, id: &str) -> sqlx::SqlitePool {
    sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.join("lives").join(id).join("life.sqlite").display()
    ))
    .await
    .unwrap()
}
#[tokio::test]
async fn queued_human_offer_does_not_survive_block_unblock_or_refresh_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let offer = s.introduce(&owner(), &a, &b, "old", "Hello").await.unwrap();
    // Choose the recipient that does not store the offer.
    let target = if a < b { &b } else { &a };
    s.set_contact_boundary(&owner(), target, "block", true)
        .await
        .unwrap();
    s.set_contact_boundary(&owner(), target, "unblock", false)
        .await
        .unwrap();
    assert_eq!(
        s.introduce(&owner(), &a, &b, "retry-new-key", "Hello")
            .await
            .unwrap()["offer_id"],
        offer["offer_id"]
    );
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    for id in [&a, &b] {
        assert!(state(&s, id).await["items"].as_array().unwrap().is_empty());
        assert!(
            !s.events(&owner(), id, 0)
                .await
                .unwrap()
                .iter()
                .any(|e| e.kind == "introduction_received")
        );
    }
    let fresh = invite(&s, &a, &b, "fresh").await;
    assert_ne!(fresh, offer["offer_id"].as_str().unwrap());
    respond(&s, &fresh, &[a.clone(), b.clone()], true).await;
    s.process_introductions().await.unwrap();
    assert_eq!(
        state(&s, &a).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    s.close().await;
}
#[tokio::test]
async fn queued_replicant_offer_is_fenced_by_both_directions_and_route_replacement() {
    for mutation in ["target_block", "source_block", "new_route"] {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
            .await
            .unwrap();
        let a = create(&s, "a").await;
        let b = create(&s, "b").await;
        let c = create(&s, "c").await;
        for (peer, key) in [(&a, "ab"), (&c, "bc")] {
            let offer = invite(&s, &b, peer, key).await;
            respond(&s, &offer, &[b.clone(), peer.clone()], true).await;
            s.process_introductions().await.unwrap();
        }
        act(
            &s,
            &b,
            "offer",
            Action::Introduce {
                left: a.clone(),
                right: c.clone(),
            },
        )
        .await;
        if mutation == "new_route" {
            // A freshly negotiated relationship has a new route, even when both
            // sides agree on it. It cannot authorize an older queued offer.
            for (id, peer) in [(&a, &b), (&b, &a)] {
                let pool = database(dir.path(), id).await;
                sqlx::query("UPDATE acquaintances SET route_id='new-consent' WHERE peer_id=?")
                    .bind(peer)
                    .execute(&pool)
                    .await
                    .unwrap();
                pool.close().await;
            }
        } else {
            let (id, peer) = if mutation == "target_block" {
                (&a, &b)
            } else {
                (&b, &a)
            };
            act(
                &s,
                id,
                "block",
                Action::ContactBoundary {
                    participant: peer.clone(),
                    blocked: true,
                },
            )
            .await;
            act(
                &s,
                id,
                "unblock",
                Action::ContactBoundary {
                    participant: peer.clone(),
                    blocked: false,
                },
            )
            .await;
        }
        // A second proposal before the broker runs must retain the old fences.
        act(
            &s,
            &b,
            "repeat",
            Action::Introduce {
                left: a.clone(),
                right: c.clone(),
            },
        )
        .await;
        s.process_introductions().await.unwrap();
        for id in [&a, &c] {
            let view = state(&s, id).await;
            assert_eq!(view["items"].as_array().unwrap().len(), 1, "{mutation}");
            assert_eq!(view["acquaintances"].as_array().unwrap().len(), 1);
            assert!(
                !view["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["introducer_id"] == b)
            );
        }
        s.close().await;
    }
}
#[tokio::test]
async fn schema_23_pending_offers_require_fresh_consent_but_established_contacts_survive() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let c = create(&s, "c").await;
    let established = invite(&s, &a, &b, "ab").await;
    respond(&s, &established, &[a.clone(), b.clone()], true).await;
    s.process_introductions().await.unwrap();
    let old = s.introduce(&owner(), &a, &c, "ac", "Hello").await.unwrap();
    s.close().await;
    drop(s);
    for id in [&a, &b, &c] {
        let pool = database(dir.path(), id).await;
        sqlx::raw_sql("DROP TABLE introduction_fences; PRAGMA user_version=23;")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
    }
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    assert_eq!(
        s.introduce(&owner(), &a, &c, "retry", "Hello")
            .await
            .unwrap()["offer_id"],
        old["offer_id"]
    );
    s.process_introductions().await.unwrap();
    assert_eq!(
        state(&s, &a).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        state(&s, &b).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(state(&s, &c).await["items"].as_array().unwrap().is_empty());
    let fresh = invite(&s, &a, &c, "fresh").await;
    assert_ne!(fresh, old["offer_id"].as_str().unwrap());
    respond(&s, &fresh, &[a.clone(), c.clone()], true).await;
    s.process_introductions().await.unwrap();
    assert_eq!(
        state(&s, &a).await["acquaintances"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    s.close().await;
}
