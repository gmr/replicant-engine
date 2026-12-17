//! Scripted mutual-consent introductions in disposable stores; no live model.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::sync::Arc;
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
    for key in ["a", "b", "c"] {
        ids.push(
            s.create(&owner, key, include_str!("../mara.toml"), "UTC")
                .await?
                .id,
        );
        step(&s, Action::Wait {}).await?;
    }
    for (index, (a, b)) in [(0, 1), (1, 2)].into_iter().enumerate() {
        let offer = s
            .introduce(
                &owner,
                &ids[a],
                &ids[b],
                &format!("pair-{index}"),
                "You both enjoy reading.",
            )
            .await?;
        s.process_introductions().await?;
        for _ in 0..2 {
            step(
                &s,
                Action::RespondIntroduction {
                    invitation_id: offer["offer_id"].as_str().ok_or("missing offer")?.into(),
                    accept: true,
                },
            )
            .await?;
        }
        s.process_introductions().await?;
    }
    s.deliver(&owner, &ids[1], "opportunity", "Choose freely.")
        .await?;
    step(
        &s,
        Action::Introduce {
            left: ids[0].clone(),
            right: ids[2].clone(),
        },
    )
    .await?;
    s.process_introductions().await?;
    let invitations = s.inspect_invitations(&owner, &ids[0]).await?;
    let offer = invitations["items"][0]["id"]
        .as_str()
        .ok_or("missing invitation")?
        .to_owned();
    assert_eq!(invitations["items"][0]["introducer_id"], ids[1]);
    for _ in 0..2 {
        step(
            &s,
            Action::RespondIntroduction {
                invitation_id: offer.clone(),
                accept: true,
            },
        )
        .await?;
    }
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock)).await?;
    s.process_introductions().await?;
    s.process_introductions().await?;
    let mut established = 0;
    for id in &ids {
        assert_eq!(
            s.inspect_invitations(&owner, id).await?["acquaintances"]
                .as_array()
                .ok_or("missing acquaintances")?
                .len(),
            2
        );
        established += s
            .events(&owner, id, 0)
            .await?
            .iter()
            .filter(|e| e.kind == "acquaintance_established")
            .count();
        s.rebuild_graph(&owner, id).await?;
    }
    assert_eq!(established, 6);
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Scripted human and replicant introductions; no live model or peer messaging","lives":3,"human_introductions":2,"replicant_introductions":1,"mutual_acceptances":3,"directed_acquaintances":established,"restarts":1,"duplicate_establishments":0,"passed":true})
        )?
    );
    s.close().await;
    Ok(())
}
