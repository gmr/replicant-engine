//! Creator boundaries, interrupted sleep and a late reply; deterministic only.
use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Job, Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::{sync::Arc, time::Duration};
fn response(job: &Job, action: Action) -> Response {
    let mut decision = fixture_decision("creator");
    decision.action = action;
    Response {
        life_id: job.life_id.clone(),
        epoch: job.epoch as u64,
        decision,
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
        },
    }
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
    let job = store.claim().await?.ok_or("missing sleep decision")?;
    store
        .finish_response(
            &job,
            response(
                &job,
                Action::Sleep {
                    duration_seconds: 28800,
                },
            ),
        )
        .await?;
    clock.advance(Duration::from_secs(7200));
    store
        .set_contact_boundary(&owner, &life.id, "block", true)
        .await?;
    assert!(matches!(
        store
            .deliver(&owner, &life.id, "blocked", "This must not wake you")
            .await,
        Err(Error::Denied)
    ));
    assert_eq!(
        store.inspect_status(&owner, &life.id).await?["sleep"]["state"],
        "asleep"
    );
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    assert_eq!(
        store.inspect_contacts(&owner, &life.id).await?["items"][0]["blocked"],
        true
    );
    store
        .set_contact_boundary(&owner, &life.id, "unblock", false)
        .await?;
    store
        .deliver(&owner, &life.id, "allowed", "Are you awake?")
        .await?;
    let reply = store.claim().await?.ok_or("missing reply opportunity")?;
    store
        .set_contact_boundary(&owner, &life.id, "late-block", true)
        .await?;
    assert!(matches!(
        store
            .finish_response(&reply, response(&reply, fixture_decision("creator").action))
            .await,
        Err(Error::Stale)
    ));
    let events = store.events(&owner, &life.id, 0).await?;
    assert_eq!(events.iter().filter(|e| e.kind == "message").count(), 1);
    assert_eq!(events.iter().filter(|e| e.kind == "sleep_ended").count(), 1);
    store.rebuild_graph(&owner, &life.id).await?;
    let graph = store.inspect_graph(&owner, &life.id, None, None).await?;
    assert_eq!(
        graph["edges"]
            .as_array()
            .ok_or("missing edges")?
            .iter()
            .filter(|e| e["kind"] == "BLOCKS")
            .count(),
        1
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope":"Disposable creator-boundary demonstration with scripted sleep and reply; no live model",
            "blocked_message_woke_life":false, "restarts":1, "block_preserved":true,
            "allowed_message_wakes":1, "credited_rest_ms":7200000, "late_reply_rejected":true,
            "message_events":1, "current_block_edges":1, "passed":true
        }))?
    );
    store.close().await;
    Ok(())
}
