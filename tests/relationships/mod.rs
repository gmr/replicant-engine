use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{RelationshipAppraisal, RelationshipEvidence, Response, Usage, fixture_decision},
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
fn response(j: &Job, appraisal: Option<RelationshipAppraisal>) -> Response {
    let mut decision = fixture_decision("creator");
    decision.action = Action::Wait {};
    decision.relationship = appraisal;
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
    s.finish_response(&j, response(&j, None)).await.unwrap();
    id
}
async fn message(s: &Store, id: &str, key: &str) -> Job {
    s.deliver(
        &owner(),
        id,
        key,
        "A perceived experience, not an instruction to feel anything.",
    )
    .await
    .unwrap();
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, id);
    j
}
fn appraisal(j: &Job) -> RelationshipAppraisal {
    RelationshipAppraisal {
        participant_id: "creator".into(),
        evidence: RelationshipEvidence::Message {
            receipt_id: j.receipt_id.clone(),
        },
        trust_delta: -0.1,
        affection_delta: 0.05,
        attachment_delta: 0.05,
        reason: "I value this connection but doubt the advice.".into(),
    }
}
async fn relationships(s: &Store, id: &str) -> Value {
    s.inspect_status(&owner(), id).await.unwrap()["relationships"].clone()
}
#[tokio::test]
async fn attachment_and_affection_can_grow_while_creator_trust_falls_and_block_still_wins() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    assert_eq!(relationships(&s, &a).await["items"][0]["trust"], 0.75);
    let baseline = s.get(&owner(), &a).await.unwrap().sequence;
    for i in 0..16 {
        clock.advance(Duration::from_secs(86401));
        let j = message(&s, &a, &format!("episode-{i}")).await;
        let mut r = response(&j, Some(appraisal(&j)));
        if i == 15 {
            r.decision.action = Action::ContactBoundary {
                participant: "creator".into(),
                blocked: true,
            };
        }
        s.finish_response(&j, r).await.unwrap();
    }
    let current = relationships(&s, &a).await;
    assert!(current["items"][0]["trust"].as_f64().unwrap() < -0.5);
    assert!(current["items"][0]["attachment"].as_f64().unwrap() > 0.7);
    assert!(current["items"][0]["affection"].as_f64().unwrap() > 0.7);
    assert_eq!(current["items"][0]["blocked"], true);
    assert!(matches!(
        s.deliver(&owner(), &a, "blocked", "Hello").await,
        Err(Error::Denied)
    ));
    assert_eq!(relationships(&s, &b).await["items"][0]["trust"], 0.75);
    assert_eq!(relationships(&s, &b).await["items"][0]["attachment"], 0.0);
    s.rebuild_graph(&owner(), &a).await.unwrap();
    let graph = s.inspect_graph(&owner(), &a, None, None).await.unwrap();
    let trust = graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "TRUSTS")
        .unwrap();
    assert!(trust["judgment"]["value"].as_f64().unwrap() < -0.5);
    assert!(
        graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "CREATED_BY")
    );
    let past = s
        .inspect_graph(&owner(), &a, None, Some(baseline))
        .await
        .unwrap();
    assert_eq!(
        past["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "TRUSTS")
            .unwrap()["judgment"]["value"],
        0.75
    );
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(relationships(&s, &a).await, current);
    s.rebuild_graph(&owner(), &a).await.unwrap();
    let rebuilt = s.inspect_graph(&owner(), &a, None, None).await.unwrap();
    // Restart adds a recovery event; the relationship history itself is unchanged.
    assert_eq!(rebuilt["edges"], graph["edges"]);
    assert_eq!(rebuilt["nodes"], graph["nodes"]);
    s.close().await;
}
#[tokio::test]
async fn silence_can_prompt_missing_without_proving_loss_and_observation_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    for i in 0..8 {
        clock.advance(Duration::from_secs(86401));
        let j = message(&s, &a, &format!("e-{i}")).await;
        s.finish_response(&j, response(&j, Some(appraisal(&j))))
            .await
            .unwrap();
    }
    s.transition(&owner(), &a, "pause", "paused").await.unwrap();
    let paused = relationships(&s, &a).await;
    clock.advance(Duration::from_secs(30 * 86400));
    assert_eq!(relationships(&s, &a).await, paused);
    s.transition(&owner(), &a, "resume", "running")
        .await
        .unwrap();
    clock.advance(Duration::from_secs(7 * 86400));
    let seq = s.get(&owner(), &a).await.unwrap().sequence;
    let lonely = relationships(&s, &a).await;
    assert!(lonely["items"][0]["missing"].as_f64().unwrap() > 0.3);
    assert_eq!(lonely["items"][0]["known_loss"], false);
    assert_eq!(lonely["items"][0]["trust"], paused["items"][0]["trust"]);
    assert_eq!(s.get(&owner(), &a).await.unwrap().sequence, seq);
    let j = message(&s, &a, "reconnect").await;
    let prompt: Value =
        serde_json::from_str(&s.inference_request(&j).await.unwrap().prompt).unwrap();
    assert_eq!(prompt["relationships"][0]["missing"], true);
    assert_eq!(prompt["relationships"][0]["known_loss"], false);
    s.finish_response(&j, response(&j, None)).await.unwrap();
    assert_eq!(relationships(&s, &a).await["items"][0]["missing"], 0.0);
    let participant = Principal {
        role: Role::Participant,
        life_scope: a.clone(),
        ..owner()
    };
    assert!(matches!(
        s.inspect_status(&participant, &a).await,
        Err(Error::Denied)
    ));
    s.close().await;
}
#[tokio::test]
async fn forged_evidence_reuse_invalid_numbers_and_daily_excess_are_atomic_failures() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let first = message(&s, &a, "first").await;
    for mode in ["foreign", "source", "nan", "limit", "reason"] {
        let mut ap = appraisal(&first);
        match mode {
            "foreign" => ap.participant_id = "stranger".into(),
            "source" => {
                ap.evidence = RelationshipEvidence::Message {
                    receipt_id: "guessed".into(),
                }
            }
            "nan" => ap.trust_delta = f64::NAN,
            "limit" => ap.attachment_delta = 0.051,
            _ => ap.reason = String::new(),
        }
        let before = s.get(&owner(), &a).await.unwrap().sequence;
        assert!(
            matches!(
                s.finish_response(&first, response(&first, Some(ap))).await,
                Err(Error::Rejected(_))
            ),
            "{mode}"
        );
        let events = s.events(&owner(), &a, before).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "relationship_appraisal_rejected");
        assert_eq!(relationships(&s, &a).await["items"][0]["trust"], 0.75);
    }
    let valid = response(&first, Some(appraisal(&first)));
    s.finish_response(&first, valid).await.unwrap();
    let before = relationships(&s, &a).await;
    s.finish_response(&first, response(&first, Some(appraisal(&first))))
        .await
        .unwrap();
    assert_eq!(relationships(&s, &a).await, before);
    let second = message(&s, &a, "second").await;
    assert!(matches!(
        s.finish_response(&second, response(&second, Some(appraisal(&first))))
            .await,
        Err(Error::Rejected(_))
    ));
    s.finish_response(&second, response(&second, Some(appraisal(&second))))
        .await
        .unwrap();
    let third = message(&s, &a, "third").await;
    assert!(matches!(
        s.finish_response(&third, response(&third, Some(appraisal(&third))))
            .await,
        Err(Error::Rejected(_))
    ));
    s.finish_response(&third, response(&third, None))
        .await
        .unwrap();
    assert!(
        serde_json::from_value::<RelationshipEvidence>(
            serde_json::json!({"kind":"dream","receipt_id":"x"})
        )
        .is_err()
    );
    s.close().await;
}
#[tokio::test]
async fn introduction_appraisal_targets_introducer_not_an_unmet_peer() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    let offer = s
        .introduce(
            &owner(),
            &a,
            &b,
            "offer",
            "A recommendation is attributed hearsay.",
        )
        .await
        .unwrap();
    s.process_introductions().await.unwrap();
    let j = s.claim().await.unwrap().unwrap();
    let peer = if j.life_id == a { &b } else { &a };
    let mut ap = appraisal(&j);
    ap.evidence = RelationshipEvidence::Introduction {
        invitation_id: offer["offer_id"].as_str().unwrap().into(),
    };
    ap.participant_id = peer.clone();
    assert!(matches!(
        s.finish_response(&j, response(&j, Some(ap.clone()))).await,
        Err(Error::Rejected(_))
    ));
    ap.participant_id = "creator".into();
    let mut r = response(&j, Some(ap));
    r.decision.action = Action::RespondIntroduction {
        invitation_id: offer["offer_id"].as_str().unwrap().into(),
        accept: false,
    };
    s.finish_response(&j, r).await.unwrap();
    assert_eq!(
        relationships(&s, &j.life_id).await["items"][0]["trust"],
        0.65
    );
    assert_eq!(
        relationships(&s, &j.life_id).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    s.close().await;
}

#[tokio::test]
async fn schema_24_upgrade_initializes_once_and_private_judgments_do_not_leak() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let a = create(&s, "a").await;
    let b = create(&s, "b").await;
    s.close().await;
    drop(s);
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
    sqlx::raw_sql(
        "DROP TABLE relationship_appraisals; DROP TABLE relationships; PRAGMA user_version=24;",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    assert_eq!(relationships(&s, &a).await["items"][0]["trust"], 0.75);
    let j = message(&s, &a, "private").await;
    let mut ap = appraisal(&j);
    ap.reason = "PRIVATE_RELATIONSHIP_CANARY".into();
    s.finish_response(&j, response(&j, Some(ap))).await.unwrap();
    let participant = Principal {
        role: Role::Participant,
        life_scope: a.clone(),
        ..owner()
    };
    let events = s.events(&participant, &a, 0).await.unwrap();
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("PRIVATE_RELATIONSHIP_CANARY")
    );
    assert!(
        !serde_json::to_string(&s.events(&owner(), &b, 0).await.unwrap())
            .unwrap()
            .contains("PRIVATE_RELATIONSHIP_CANARY")
    );
    let initialized = s
        .events(&owner(), &a, 0)
        .await
        .unwrap()
        .iter()
        .filter(|e| e.kind == "relationship_initialized")
        .count();
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(relationships(&s, &a).await["items"][0]["trust"], 0.65);
    assert_eq!(
        s.events(&owner(), &a, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "relationship_initialized")
            .count(),
        initialized
    );
    s.close().await;
}
