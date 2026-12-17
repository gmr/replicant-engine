//! Muted reply, restart and deferred delivery; no live model.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::sync::Arc;
async fn step(s: &Store, wait: bool) -> Result<(), Box<dyn std::error::Error>> {
    let j = s.claim().await?.ok_or("missing opportunity")?;
    let mut d = fixture_decision("creator");
    if wait {
        d.action = Action::Wait {};
    }
    s.finish_response(
        &j,
        Response {
            life_id: j.life_id.clone(),
            epoch: j.epoch as u64,
            decision: d,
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
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let id = s
        .create(&owner, "create", include_str!("../mara.toml"), "UTC")
        .await?
        .id;
    step(&s, true).await?;
    s.set_contact_mute(&owner, &id, "mute", true).await?;
    s.deliver(&owner, &id, "message", "I will read your reply later.")
        .await?;
    step(&s, false).await?;
    let queued = s.inspect_status(&owner, &id).await?;
    assert_eq!(queued["contact_waiting"]["outgoing_pending"], 1);
    assert_eq!(queued["drives"]["needs"]["connection"]["unmet_need"], 0.5);
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock)).await?;
    s.set_contact_mute(&owner, &id, "unmute", false).await?;
    assert!(s.claim().await?.is_none());
    let delivered = s.inspect_status(&owner, &id).await?;
    assert_eq!(delivered["contact_waiting"]["outgoing_pending"], 0);
    assert_eq!(
        delivered["drives"]["needs"]["connection"]["unmet_need"],
        0.3
    );
    assert_eq!(
        delivered["budget"]["reserved"],
        queued["budget"]["reserved"]
    );
    assert!(s.claim().await?.is_none());
    let events = s.events(&owner, &id, 0).await?;
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 2);
    s.rebuild_graph(&owner, &id).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Scripted muted-reply demonstration with disposable storage; no live model","restarts":1,"queued_replies":1,"delivered_replies":1,"new_inference_for_delivery":false,"connection_need_before_delivery":0.5,"connection_need_after_delivery":0.3,"duplicate_deliveries":0,"passed":true})
        )?
    );
    s.close().await;
    Ok(())
}
