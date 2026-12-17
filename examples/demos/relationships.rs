//! Directed feelings under scripted experiences; not a live behavioral result.
use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Principal, Role, Store},
    inference::{RelationshipAppraisal, RelationshipEvidence, Response, Usage, fixture_decision},
    policy::Action,
};
use std::{sync::Arc, time::Duration};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Synthetic Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let mut lives = Vec::new();
    for key in ["a", "b"] {
        let id = store
            .create(&owner, key, include_str!("../mara.toml"), "UTC")
            .await?
            .id;
        let job = store.claim().await?.ok_or("missing wake")?;
        let mut decision = fixture_decision("creator");
        decision.action = Action::Wait {};
        store
            .finish_response(
                &job,
                Response {
                    life_id: job.life_id.clone(),
                    epoch: job.epoch as u64,
                    decision,
                    usage: Usage {
                        input_tokens: 1,
                        output_tokens: 1,
                    },
                },
            )
            .await?;
        lives.push(id);
    }
    for index in 0..16 {
        clock.advance(Duration::from_secs(86401));
        store
            .deliver(
                &owner,
                &lives[0],
                &format!("episode-{index}"),
                "A scripted social experience.",
            )
            .await?;
        let job = store.claim().await?.ok_or("missing experience")?;
        assert_eq!(job.life_id, lives[0]);
        let mut decision = fixture_decision("creator");
        decision.action = if index == 15 {
            Action::ContactBoundary {
                participant: "creator".into(),
                blocked: true,
            }
        } else {
            Action::Wait {}
        };
        decision.relationship = Some(RelationshipAppraisal {
            participant_id: "creator".into(),
            evidence: RelationshipEvidence::Message {
                receipt_id: job.receipt_id.clone(),
            },
            trust_delta: -0.1,
            affection_delta: 0.05,
            attachment_delta: 0.05,
            reason: "I value this connection while doubting the advice.".into(),
        });
        store
            .finish_response(
                &job,
                Response {
                    life_id: job.life_id.clone(),
                    epoch: job.epoch as u64,
                    decision,
                    usage: Usage {
                        input_tokens: 1,
                        output_tokens: 1,
                    },
                },
            )
            .await?;
    }
    assert!(matches!(
        store.deliver(&owner, &lives[0], "blocked", "Hello").await,
        Err(Error::Denied)
    ));
    store
        .transition(&owner, &lives[0], "pause", "paused")
        .await?;
    let paused = store.inspect_status(&owner, &lives[0]).await?["relationships"].clone();
    clock.advance(Duration::from_secs(30 * 86400));
    assert_eq!(
        store.inspect_status(&owner, &lives[0]).await?["relationships"],
        paused
    );
    store
        .transition(&owner, &lives[0], "resume", "running")
        .await?;
    clock.advance(Duration::from_secs(7 * 86400));
    let before = store.inspect_status(&owner, &lives[0]).await?["relationships"].clone();
    let control = store.inspect_status(&owner, &lives[1]).await?["relationships"].clone();
    assert!(before["items"][0]["trust"].as_f64().unwrap() < -0.5);
    assert!(before["items"][0]["attachment"].as_f64().unwrap() > 0.7);
    assert_eq!(before["items"][0]["known_loss"], false);
    assert_eq!(control["items"][0]["trust"], 0.75);
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock)).await?;
    assert_eq!(
        store.inspect_status(&owner, &lives[0]).await?["relationships"],
        before
    );
    let events = store.events(&owner, &lives[0], 0).await?;
    let appraisals = events
        .iter()
        .filter(|e| e.kind == "relationship_appraised")
        .count();
    assert_eq!(appraisals, 16);
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Scripted directed relationships in disposable stores with injected time; no live model or spontaneous attachment claim","rule_version":"relationship-appraisal-v1","appraisals":appraisals,"trust":before["items"][0]["trust"],"affection":before["items"][0]["affection"],"attachment":before["items"][0]["attachment"],"missing_after_active_week":before["items"][0]["missing"],"known_loss":false,"blocked_delivery_rejected":true,"unrelated_life_unchanged":true,"paused_wall_days":30,"restarts":1,"passed":true})
        )?
    );
    store.close().await;
    Ok(())
}
