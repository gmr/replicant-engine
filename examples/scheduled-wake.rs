//! Offline scheduler demonstration, using only a disposable store and injected time.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    daemon::App,
    inference::{Provider, Script, ScriptedProvider},
};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "demo-creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let life = store
        .create(&owner, "create", include_str!("mara.toml"), "UTC")
        .await?;
    store
        .deliver(
            &owner,
            &life.id,
            "message",
            "Take some time before deciding.",
        )
        .await?;
    let job = store.claim().await?.ok_or("missing input")?;
    let request = store.inference_request(&job).await?;
    let provider = ScriptedProvider::new([Script {
        life_id: life.id.clone(),
        prompt: request.prompt.clone(),
        output: r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":10}"#.into(),
        delay: Duration::ZERO,
    }]);
    store
        .finish_response(
            &job,
            provider.generate(request, CancellationToken::new()).await?,
        )
        .await?;
    clock.advance(Duration::from_secs(3));
    store
        .transition(&owner, &life.id, "pause", "paused")
        .await?;
    clock.advance(Duration::from_secs(3600));
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    store
        .transition(&owner, &life.id, "resume", "running")
        .await?;
    clock.advance(Duration::from_secs(7));
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    let completed = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if store.inspect_decisions(&owner, &life.id, 0).await?.len() == 2 {
                return Ok::<_, replicant_engine::continuity::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    app.shutdown.cancel();
    worker.await?;
    completed??;
    let events = store.events(&owner, &life.id, 0).await?;
    let status = store.inspect_status(&owner, &life.id).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope": "Disposable offline store, injected clock, scripted decisions; no HTTP client or live model",
            "active_ms": status["active_ms"], "paused_wall_seconds": 3600,
            "restarts": 1, "wake_events": events.iter().filter(|e| e.kind == "wake").count(),
            "message_events": events.iter().filter(|e| e.kind == "message").count(),
            "decisions": store.inspect_decisions(&owner, &life.id, 0).await?.len(),
            "reserved_tokens": status["budget"]["reserved"],
            "final_work_state": status["work_state"], "next_wake_active_ms": status["next_wake_active_ms"]
        }))?
    );
    store.close().await;
    Ok(())
}
