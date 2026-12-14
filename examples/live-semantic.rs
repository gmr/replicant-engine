//! Opt-in real encoder with disposable authoritative life stores and scripted reading.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    embedding::{EmbeddingConfig, Encoder, LocalEmbeddingProvider},
    inference::Provider,
    reading_demo::{ReadingProvider, story},
};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("provide embedding worker configuration")?;
    let config: EmbeddingConfig = toml::from_str(&std::fs::read_to_string(path)?)?;
    let encoder = LocalEmbeddingProvider::new(config)?;
    let root = tempfile::tempdir()?;
    let clock = TestClock::default();
    let store = Store::with_clock(root.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let a = store
        .create(&owner, "a", include_str!("mara.toml"), "UTC")
        .await?
        .id;
    store.grant_work(&owner, &a, "grant", &story()).await?;
    let job = store.claim().await?.ok_or("missing read job")?;
    let response = ReadingProvider {
        delay: Duration::ZERO,
    }
    .generate(
        store.inference_request(&job).await?,
        CancellationToken::new(),
    )
    .await?;
    store.finish_response(&job, response).await?;
    let b = store
        .create(&owner, "b", include_str!("mara.toml"), "UTC")
        .await?
        .id;
    let started = Instant::now();
    let index = store
        .rebuild_semantic_index(&owner, &a, &encoder, CancellationToken::new())
        .await?;
    store
        .rebuild_semantic_index(&owner, &b, &encoder, CancellationToken::new())
        .await?;
    let index_seconds = started.elapsed().as_secs_f64();
    let query = "A light kept burning for an absent traveler";
    let started = Instant::now();
    let hit = store
        .search_semantic_memories(&owner, &a, query, &encoder, CancellationToken::new())
        .await?;
    let query_seconds = started.elapsed().as_secs_f64();
    assert_eq!(hit["semantic_available"], true);
    assert!(!hit["items"].as_array().ok_or("missing items")?.is_empty());
    let other = store
        .search_semantic_memories(&owner, &b, query, &encoder, CancellationToken::new())
        .await?;
    assert!(other["items"].as_array().ok_or("missing items")?.is_empty());
    store.close().await;
    drop(store);
    let store = Store::with_clock(root.path(), Arc::new(clock)).await?;
    let reopened = store
        .search_semantic_memories(&owner, &a, query, &encoder, CancellationToken::new())
        .await?;
    assert_eq!(hit["items"], reopened["items"]);
    store
        .revoke_work(&owner, &a, "revoke", &story().work_id)
        .await?;
    let revoked = store
        .search_semantic_memories(&owner, &a, query, &encoder, CancellationToken::new())
        .await?;
    assert!(
        revoked["items"]
            .as_array()
            .ok_or("missing items")?
            .is_empty()
    );
    assert_eq!(revoked["semantic_status"], "stale");
    store
        .refresh_semantic_indexes(&encoder, CancellationToken::new())
        .await?;
    let refreshed = store
        .search_semantic_memories(&owner, &a, query, &encoder, CancellationToken::new())
        .await?;
    assert_eq!(refreshed["semantic_status"], "available");
    assert!(
        refreshed["items"]
            .as_array()
            .ok_or("missing items")?
            .is_empty()
    );
    encoder.shutdown().await;
    store.close().await;
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "scope":"Live local encoder and authoritative life-store search with scripted reading, two disposable lives and one fictional work. Not a retrieval-quality or live chat behavior evaluation.",
            "encoder":encoder.profile(),"index_seconds_including_load":index_seconds,"query_seconds":query_seconds,
            "private_passages":index["private_passages"],"imported_passages":index["imported_passages"],
            "hybrid_search":true,"unrelated_life_empty":true,"restart_same_results":true,
            "revocation_filters_old_index":true,"maintenance_rebuilds_revoked_sources":true
        }))?
    );
    Ok(())
}
