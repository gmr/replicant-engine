//! Deterministic review demonstration in a disposable store; no live-model claims.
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
    let life = store
        .create(&owner, "create", include_str!("../mara.toml"), "UTC")
        .await?;
    store
        .grant_work(&owner, &life.id, "grant", &story())
        .await?;
    let mut encounters = Vec::new();
    for _ in 0..3 {
        let job = decide(&store, json!({"action": {"kind": "read", "work_id": story().work_id, "revision": story().revision()}, "note": "", "next_wake_seconds": null})).await?;
        encounters.push(job.receipt_id);
    }
    clock.advance(Duration::from_secs(12 * 3600));
    decide(&store, json!({"action": {"kind": "sleep", "duration_seconds": 28800}, "note": "", "next_wake_seconds": null})).await?;
    let status = store.inspect_status(&owner, &life.id).await?;
    let ratings: Vec<_> = encounters.iter().zip([0.8, 0.45, 0.1]).map(|(id, importance)| json!({"encounter_id": id, "importance": importance, "reason": "Scripted comparison of consolidation rules."})).collect();
    decide(&store, json!({"action": {"kind": "wait"}, "review": {"cycle_id": status["sleep"]["cycle_id"], "ratings": ratings}, "note": "", "next_wake_seconds": null})).await?;
    let after_review = store.inspect_memories(&owner, &life.id, None).await?;
    assert_eq!(
        after_review["items"]
            .as_array()
            .ok_or("memory array")?
            .len(),
        2
    );
    for item in after_review["items"].as_array().ok_or("memory array")? {
        assert_eq!(item["strength"], 0.5);
    }
    assert!(store.claim().await?.is_none());
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(720 * 3600));
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    let later = store.inspect_memories(&owner, &life.id, None).await?;
    assert_eq!(later["items"].as_array().ok_or("memory array")?.len(), 1);
    assert_eq!(later["items"][0]["stage"], "long_term");
    assert_eq!(later["items"][0]["strength"], 0.25);
    let events = store.events(&owner, &life.id, 0).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "scope": "Disposable store, injected time, scripted ratings; no live model",
            "review_rule": "sleep-review-v1", "ratings": [0.8, 0.45, 0.1],
            "review_outcomes": events.iter().filter(|e| e.kind == "memory_reviewed").map(|e| json!({"importance": e.payload["importance"], "stage": e.payload["stage"], "strength": e.payload["strength"], "reinforced": e.payload["reinforced"]})).collect::<Vec<_>>(),
            "ordinary_memories_after_review": 2, "ordinary_memories_after_720_active_hours": 1,
            "retained_strength_after_720_hours": later["items"][0]["strength"], "restarts": 1,
            "review_events": events.iter().filter(|e| e.kind == "memory_reviewed").count()
        }))?
    );
    store.close().await;
    Ok(())
}
