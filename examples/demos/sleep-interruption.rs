//! Disposable, deterministic two-hours-into-eight-hours interruption demonstration.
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
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let life = store
        .create(&owner, "create", include_str!("../mara.toml"), "UTC")
        .await?;
    let job = store.claim().await?.ok_or("missing first wake")?;
    let request = store.inference_request(&job).await?;
    let provider = ScriptedProvider::new([Script { life_id: life.id.clone(), prompt: request.prompt.clone(), output: r#"{"action":{"kind":"sleep","duration_seconds":28800},"note":"","next_wake_seconds":null}"#.into(), delay: Duration::ZERO }]);
    store
        .finish_response(
            &job,
            provider.generate(request, CancellationToken::new()).await?,
        )
        .await?;
    clock.advance(Duration::from_secs(7200));
    let receipt = store
        .deliver(
            &owner,
            &life.id,
            "message",
            "Are you up? I finished that book.",
        )
        .await?;
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    let replay = store
        .deliver(
            &owner,
            &life.id,
            "message",
            "Are you up? I finished that book.",
        )
        .await?;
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
    let status = store.inspect_status(&owner, &life.id).await?;
    let events = store.events(&owner, &life.id, 0).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope": "Disposable store, injected clock, scripted sleep and fixed reply; no live model or user data",
            "intended_sleep_ms": 28800000, "credited_rest_ms": status["sleep"]["rest_ms"],
            "wake_reason": status["sleep"]["wake_reason"], "final_sleep_state": status["sleep"]["state"],
            "receipt_stable_after_restart": receipt == replay,
            "sleep_end_events": events.iter().filter(|e| e.kind == "sleep_ended").count(),
            "interruption_events": events.iter().filter(|e| e.kind == "wake" && e.payload["kind"] == "interrupted_sleep").count(),
            "message_events": events.iter().filter(|e| e.kind == "message").count(),
            "decisions": store.inspect_decisions(&owner, &life.id, 0).await?.len()
        }))?
    );
    store.close().await;
    Ok(())
}
