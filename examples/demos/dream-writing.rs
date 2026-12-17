//! A remembered dream inspires a private draft and revision after restart. Scripted.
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
    let read = decide(&store, json!({"action": {"kind": "read", "work_id": story().work_id, "revision": story().revision()}, "note": "", "next_wake_seconds": null})).await?;
    decide(&store, json!({"action": {"kind": "sleep", "duration_seconds": 28800}, "request_dream": true, "note": "", "next_wake_seconds": null})).await?;
    let status = store.inspect_status(&owner, &life.id).await?;
    decide(&store, json!({"action": {"kind": "wait"}, "review": {"cycle_id": status["sleep"]["cycle_id"], "ratings": [{"encounter_id": read.receipt_id, "importance": 0.8, "reason": "An ending I want to revisit."}]}, "note": "", "next_wake_seconds": null})).await?;
    let dreaming = decide(&store, json!({"action": {"kind": "wait"}, "dream": {"cycle_id": status["sleep"]["cycle_id"], "evidence_ids": [read.receipt_id], "scene": "The borrowed book rewrote its ending whenever I closed it.", "remembered": "An imagined book with changing endings."}, "note": "", "next_wake_seconds": null})).await?;
    let asleep = store.inspect_memories(&owner, &life.id, None).await?;
    assert!(
        !asleep["items"]
            .as_array()
            .ok_or("items")?
            .iter()
            .any(|m| m["origin"] == "dream")
    );
    assert!(store.claim().await?.is_none());
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(8 * 3600));
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    let authored = decide(&store, json!({"action": {"kind": "create", "title": "The changing ending", "body": "She closed the book so its ending could change.", "inspirations": [{"kind": "dream", "id": dreaming.receipt_id}]}, "note": "", "next_wake_seconds": 1})).await?;
    let recall = store.inspect_memories(&owner, &life.id, None).await?;
    let dream = recall["items"]
        .as_array()
        .ok_or("items")?
        .iter()
        .find(|m| m["origin"] == "dream")
        .ok_or("missing remembered dream")?;
    assert_eq!(dream["independent_evidence"], false);
    assert_eq!(
        dream["assessment"],
        "An imagined book with changing endings."
    );
    assert!(!recall.to_string().contains("whenever I closed it"));
    let first = store.inspect_drafts(&owner, &life.id, None).await?;
    let parent = first["items"][0]["revision"]
        .as_str()
        .ok_or("revision")?
        .to_owned();
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(1));
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    decide(&store, json!({"action": {"kind": "revise", "draft_id": authored.receipt_id, "base_revision": parent,
        "title": "The open ending", "body": "She left the book open. This time the ending was hers to write.", "inspirations": []}, "note": "", "next_wake_seconds": null})).await?;
    let versions = store
        .inspect_drafts(&owner, &life.id, Some(&authored.receipt_id))
        .await?;
    assert_eq!(versions["items"].as_array().ok_or("items")?.len(), 2);
    assert_eq!(versions["items"][0]["parent_revision"], parent);
    assert_eq!(versions["items"][0]["inspirations"][0]["kind"], "dream");
    assert_eq!(
        versions["items"][1]["body"],
        "She closed the book so its ending could change."
    );
    // Observe the committed revision, then explicitly choose silence.
    decide(
        &store,
        json!({"action": {"kind": "wait"}, "note": "", "next_wake_seconds": null}),
    )
    .await?;
    assert!(store.claim().await?.is_none());
    let events = store.events(&owner, &life.id, 0).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "scope": "Disposable store, injected clock, scripted dream, private draft and revision; no live model",
            "origin": dream["origin"], "independent_evidence": dream["independent_evidence"],
            "remembered": dream["assessment"], "ordinary_recall_while_asleep": false,
            "full_scene_in_ordinary_recall": false, "restarts": 2, "private_draft_revisions": 2, "inspiration_kind": "dream", "parent_preserved": true,
            "dream_events": events.iter().filter(|e| e.kind == "dream_recorded").count(),
            "writing_completion_wakes": events.iter().filter(|e| e.kind == "wake" && e.payload["kind"] == "draft_completed").count(),
            "message_events": events.iter().filter(|e| e.kind == "message").count(),
            "decisions": store.inspect_decisions(&owner, &life.id, 0).await?.len()
        }))?
    );
    store.close().await;
    Ok(())
}
