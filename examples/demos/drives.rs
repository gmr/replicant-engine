//! Current needs across ignored/answered messages, elapsed active time and restart.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::{sync::Arc, time::Duration};
async fn step(store: &Store, answer: bool) -> Result<(), Box<dyn std::error::Error>> {
    let job = store.claim().await?.ok_or("missing expected decision")?;
    let mut decision = fixture_decision("creator");
    if !answer {
        decision.action = Action::Wait {};
    }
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
    Ok(())
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let clock = TestClock::default();
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    let life = store
        .create(&owner, "create", include_str!("../mara.toml"), "UTC")
        .await?;
    step(&store, false).await?;
    let initial = store.inspect_status(&owner, &life.id).await?["drives"].clone();
    store
        .deliver(&owner, &life.id, "ignored", "Are you there?")
        .await?;
    step(&store, false).await?;
    assert_eq!(
        store.inspect_status(&owner, &life.id).await?["drives"],
        initial
    );
    store
        .deliver(&owner, &life.id, "answered", "We can talk when you want.")
        .await?;
    step(&store, true).await?;
    let answered = store.inspect_status(&owner, &life.id).await?["drives"].clone();
    assert_eq!(answered["needs"]["connection"]["unmet_need"], 0.3);
    // A reply does not make a life tired. Only time awake does.
    assert_eq!(answered["needs"]["rest"]["unmet_need"], 0.0);
    clock.advance(Duration::from_secs(12 * 3600));
    let elapsed = store.inspect_status(&owner, &life.id).await?["drives"].clone();
    store
        .transition(&owner, &life.id, "pause", "paused")
        .await?;
    clock.advance(Duration::from_secs(86400));
    assert_eq!(
        store.inspect_status(&owner, &life.id).await?["drives"],
        elapsed
    );
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    assert_eq!(
        store.inspect_status(&owner, &life.id).await?["drives"],
        elapsed
    );
    let events = store.events(&owner, &life.id, 0).await?;
    assert_eq!(
        events.iter().filter(|e| e.kind == "drives_updated").count(),
        1
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope": "Scripted current-needs demonstration, disposable store and injected time; no live model",
            "rule_version": "current-drives-v1", "initial": initial, "after_exchange": answered,
            "after_12_active_hours": elapsed, "ignored_message_changed_needs": false,
            "pause_wall_hours": 24, "pause_changed_needs": false, "restarts": 1,
            "completed_activity_updates": 1, "restart_preserved_needs": true, "passed": true
        }))?
    );
    store.close().await;
    Ok(())
}
