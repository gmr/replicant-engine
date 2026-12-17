//! Offline M2 reading acceptance scenario; only temporary data and injected time.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    inference::Provider,
    reading_demo::{ReadingProvider, story},
};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

async fn step(store: &Store) -> Result<(), Box<dyn std::error::Error>> {
    let job = store.claim().await?.ok_or("missing expected decision")?;
    let request = store.inference_request(&job).await?;
    let response = ReadingProvider {
        delay: Duration::ZERO,
    }
    .generate(request, CancellationToken::new())
    .await?;
    store.finish_response(&job, response).await?;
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
    store
        .grant_work(&owner, &life.id, "grant", &story())
        .await?;
    step(&store).await?;
    step(&store).await?;
    store.close().await;
    drop(store);
    clock.advance(Duration::from_secs(10));
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    step(&store).await?;
    step(&store).await?;
    clock.advance(Duration::from_secs(5));
    step(&store).await?;
    clock.advance(Duration::from_secs(5));
    step(&store).await?;
    let events = store.events(&owner, &life.id, 0).await?;
    let reads = events.iter().filter(|e| e.kind == "work_read").count();
    let opinions = store.inspect_memories(&owner, &life.id, None).await?;
    let decisions = store.inspect_decisions(&owner, &life.id, 0).await?;
    let status = store.inspect_status(&owner, &life.id).await?;
    let goals = store.inspect_goals(&owner, &life.id).await?;
    assert_eq!(goals["items"].as_array().expect("goals").len(), 1);
    assert_eq!(goals["items"][0]["status"], "completed");
    let appraisals = events
        .iter()
        .filter(|e| e.kind == "appraisal_applied")
        .count();
    assert_eq!(appraisals, 2);
    assert!(
        (status["affect"]["curiosity"]["unmet_need"]
            .as_f64()
            .expect("need")
            - 0.45)
            .abs()
            < 1e-9
    );
    assert_eq!(reads, 2);
    assert_eq!(opinions["items"].as_array().expect("items").len(), 3);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "reflection_recorded")
            .count(),
        1
    );
    assert_eq!(decisions.len(), 6);
    assert_eq!(decisions.last().expect("last")["action_kind"], "wait");
    assert_eq!(status["work_state"], "idle");
    assert!(store.claim().await?.is_none());
    store.rebuild_graph(&owner, &life.id).await?;
    let graph = store.inspect_graph(&owner, &life.id, None, None).await?;
    assert_eq!(graph["lag_events"], 0);
    assert_eq!(
        graph["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .filter(|n| n["kind"] == "opinion")
            .count(),
        2
    );
    let first_opinion = events
        .iter()
        .find(|e| e.kind == "opinion_recorded")
        .ok_or("missing opinion")?;
    let historical = store
        .inspect_graph(&owner, &life.id, None, Some(first_opinion.sequence))
        .await?;
    assert_eq!(
        historical["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .filter(|n| n["kind"] == "opinion")
            .count(),
        1
    );
    store.rebuild_graph(&owner, &life.id).await?;
    assert_eq!(
        store.inspect_graph(&owner, &life.id, None, None).await?,
        graph
    );
    assert_eq!(
        store.get(&owner, &life.id).await?.sequence,
        graph["source_sequence"]
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope": "Scripted reading acceptance; disposable data and injected time, no live model",
            "reads": reads, "memories": opinions["items"], "decision_kinds": decisions.iter().map(|d| d["action_kind"].clone()).collect::<Vec<_>>(),
            "restarts": 1, "messages": events.iter().filter(|e| e.kind == "message").count(),
            "final_work_state": status["work_state"], "reserved_tokens": status["budget"]["reserved"],
            "appraisals": appraisals, "final_affect": status["affect"], "final_drives": status["drives"],
            "goals": goals["items"],
            "graph": {"nodes": graph["nodes"].as_array().expect("nodes").len(), "edges": graph["edges"].as_array().expect("edges").len(), "lag_events": graph["lag_events"], "historical_opinions": 1, "current_and_previous_opinions": 2, "rebuild_identical": true, "observation_added_events": 0},
            "semantic_recall": false, "passed": true
        }))?
    );
    store.close().await;
    Ok(())
}
