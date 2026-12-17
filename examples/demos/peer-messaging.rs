//! Disposable scripted peer exchange. No production model or unrestricted prose.
use replicant_engine::{
    clock::TestClock,
    continuity::{PEER_FIXTURE_MESSAGE, Principal, Role, Store},
    inference::{FixtureProvider, Provider, Response, Usage, fixture_decision},
    policy::Action,
};
use std::{sync::Arc, time::Duration};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
async fn step(s: &Store, action: Action) -> Result<()> {
    let j = s.claim().await?.ok_or("missing opportunity")?;
    let mut decision = fixture_decision("creator");
    decision.action = action;
    s.finish_response(
        &j,
        Response {
            life_id: j.life_id.clone(),
            epoch: j.epoch as u64,
            decision,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
        },
    )
    .await?;
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let mut ids = vec![];
    for key in ["a", "b"] {
        ids.push(
            s.create(&owner, key, include_str!("../mara.toml"), "UTC")
                .await?
                .id,
        );
        step(&s, Action::Wait {}).await?;
    }
    let (a, b) = (&ids[0], &ids[1]);
    let offer = s
        .introduce(&owner, a, b, "intro", "You both enjoy reading.")
        .await?;
    s.process_introductions().await?;
    for _ in 0..2 {
        step(
            &s,
            Action::RespondIntroduction {
                invitation_id: offer["offer_id"].as_str().ok_or("offer missing")?.into(),
                accept: true,
            },
        )
        .await?;
    }
    s.process_introductions().await?;
    s.deliver(&owner, b, "opt-in", "Choose freely.").await?;
    step(
        &s,
        Action::ContactProactive {
            participant: a.clone(),
            enabled: true,
        },
    )
    .await?;
    s.deliver(&owner, a, "approach", "Choose freely.").await?;
    step(
        &s,
        Action::Approach {
            recipient: b.clone(),
            body: PEER_FIXTURE_MESSAGE.into(),
            reason: "Meet after our introduction".into(),
        },
    )
    .await?;
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock)).await?;
    let provider = FixtureProvider {
        delay: Duration::ZERO,
    };
    for _ in 0..6 {
        s.process_peer_messages().await?;
        let j = s.claim().await?.ok_or("missing peer message")?;
        let request = s.inference_request(&j).await?;
        let response = provider
            .generate(request, tokio_util::sync::CancellationToken::new())
            .await?;
        s.finish_response(&j, response).await?;
    }
    s.process_peer_messages().await?;
    assert!(s.claim().await?.is_none());
    let mut messages = 0;
    let mut visible = 0;
    for id in [a, b] {
        let events = s.events(&owner, id, 0).await?;
        messages += events
            .iter()
            .filter(|e| e.kind == "message" && e.payload["sender_id"] == *id)
            .count();
        let participant = Principal {
            role: Role::Participant,
            life_scope: id.clone(),
            ..owner.clone()
        };
        visible += s
            .events(&participant, id, 0)
            .await?
            .iter()
            .filter(|e| e.kind == "message" && e.payload["sender_id"] == *id)
            .count();
        assert_eq!(
            s.inspect_status(&owner, id).await?["contact_waiting"]["outgoing_pending"],
            0
        );
    }
    assert_eq!(messages, 6);
    assert_eq!(visible, 0);
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Scripted peer routing with disposable storage and fixed assessed text; no live model","lives":2,"restarts":1,"peer_messages":messages,"messages_visible_to_creator_participant":visible,"pending_messages":0,"stopped_at_exchange_limit":true,"passed":true})
        )?
    );
    s.close().await;
    Ok(())
}
