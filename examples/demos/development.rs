//! Scripted consolidation from distinct readings across two active days.
use replicant_engine::{
    clock::TestClock,
    continuity::{Job, Principal, Role, Store},
    inference::{Provider, Script, ScriptedProvider},
    reading_demo::story,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

async fn decide(store: &Store, output: Value) -> Result<Job, Box<dyn std::error::Error>> {
    let job = store.claim().await?.ok_or("missing decision")?;
    let request = store.inference_request(&job).await?;
    let provider = ScriptedProvider::new([Script {
        life_id: job.life_id.clone(),
        prompt: request.prompt.clone(),
        output: output.to_string(),
        delay: Duration::ZERO,
    }]);
    store
        .finish_response(
            &job,
            provider.generate(request, CancellationToken::new()).await?,
        )
        .await?;
    Ok(job)
}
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
    let seed = include_str!("../mara.toml").replace("extraversion = -0.40", "extraversion = -0.21");
    let life = store.create(&owner, "create", &seed, "UTC").await?;
    store
        .grant_work(&owner, &life.id, "grant", &story())
        .await?;
    let mut ids = Vec::new();
    for day in 0..3 {
        if day > 0 {
            clock.advance(Duration::from_secs(24 * 3600));
        }
        let job = decide(&store, json!({"action": {"kind": "read", "work_id": story().work_id, "revision": story().revision()}, "note": "", "next_wake_seconds": null})).await?;
        ids.push(job.receipt_id);
    }
    decide(&store, json!({"action": {"kind": "sleep", "duration_seconds": 28800}, "note": "", "next_wake_seconds": null})).await?;
    let status = store.inspect_status(&owner, &life.id).await?;
    let ratings: Vec<_> = ids
        .iter()
        .map(|id| json!({"encounter_id": id, "importance": 0.8, "reason": "A recurring interest."}))
        .collect();
    decide(&store, json!({"action": {"kind": "wait"}, "review": {"cycle_id": status["sleep"]["cycle_id"], "ratings": ratings,
        "development": {"supporting": ids, "conflicting": [], "changes": [{"target": "extraversion", "delta": 0.05}, {"target": "curiosity", "delta": -0.05}],
            "self_image": {"body": "I keep returning to uncertain endings.", "confidence": 0.7}, "reason": "Three distinct choices spanning two active days."}}, "note": "", "next_wake_seconds": null})).await?;
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    store
        .deliver(&owner, &life.id, "interrupt", "Are you up?")
        .await?;
    let job = store.claim().await?.ok_or("wake")?;
    let prompt: Value = serde_json::from_str(&store.inference_request(&job).await?.prompt)?;
    assert_eq!(prompt["interruption"]["social_pull"], "balanced");
    assert_eq!(
        prompt["self_image"]["body"],
        "I keep returning to uncertain endings."
    );
    assert!(!prompt.to_string().contains("coordinates"));
    let events = store.events(&owner, &life.id, 0).await?;
    let consolidated = events
        .iter()
        .find(|e| e.kind == "development_consolidated")
        .ok_or("consolidation event")?;
    let status = store.inspect_status(&owner, &life.id).await?;
    assert_eq!(status["affect"]["curiosity"]["sensitivity"], 0.75);
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "scope": "Disposable store, injected time, scripted proposals; no live model",
            "rule_version": "development-v1", "independent_encounters": 3, "span_active_hours": 48,
            "updates": consolidated.payload["updates"], "core_values_changed": consolidated.payload["core_values_changed"],
            "restarts": 1, "interruption_social_pull": prompt["interruption"]["social_pull"],
            "self_image_origin": prompt["self_image"]["origin"], "numeric_traits_in_prompt": false
        }))?
    );
    store.close().await;
    Ok(())
}
