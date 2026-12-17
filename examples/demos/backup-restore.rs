//! Encrypted per-life recovery into a fresh paused store; no model or user data.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store, create_backup_key, restore_backup},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::sync::Arc;
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let source = root.path().join("source");
    let store = Store::with_clock(&source, Arc::new(TestClock::default())).await?;
    let operator = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let life = store
        .create(&operator, "create", include_str!("../mara.toml"), "UTC")
        .await?;
    let job = store.claim().await?.ok_or("missing decision")?;
    let mut decision = fixture_decision("creator");
    decision.action = Action::Create {
        title: "An unfinished story".into(),
        body: "A lantern waits in the window.".into(),
        inspirations: vec![],
    };
    store
        .finish_response(
            &job,
            Response {
                life_id: life.id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                },
            },
        )
        .await?;
    store
        .transition(&operator, &life.id, "pause", "paused")
        .await?;
    let before = store.inspect_status(&operator, &life.id).await?;
    let drafts = store.inspect_drafts(&operator, &life.id, None).await?;
    let token = store.issue_credential(&operator).await?;
    let key = root.path().join("backup.key");
    create_backup_key(&key)?;
    let archive = root.path().join("life.rebackup");
    store
        .backup_life(&operator, &life.id, &archive, &key)
        .await?;
    let target = root.path().join("restored");
    restore_backup(&archive, &key, &source.join("reasoning.key"), &target).await?;
    let restored = Store::open(&target).await?;
    let after = restored.inspect_status(&operator, &life.id).await?;
    assert_eq!(after["lifecycle_status"], "paused");
    assert_eq!(after["active_ms"], before["active_ms"]);
    assert_eq!(after["budget"]["reserved"], before["budget"]["reserved"]);
    assert_eq!(
        restored.inspect_drafts(&operator, &life.id, None).await?,
        drafts
    );
    assert!(restored.authenticate(&token).await.is_err());
    assert!(restored.claim().await?.is_none());
    restored.rebuild_graph(&operator, &life.id).await?;
    let graph = restored
        .inspect_graph(&operator, &life.id, None, None)
        .await?;
    assert_eq!(graph["lag_events"], 0);
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "scope": "Disposable encrypted backup/restore with scripted writing; no live model",
            "encrypted_archive_bytes": std::fs::metadata(&archive)?.len(), "restored_lives": 1,
            "restored_state": after["lifecycle_status"], "active_time_preserved": true,
            "per_life_reservations_preserved": true, "draft_identical": true,
            "old_credential_rejected": true, "inference_dispatched": false,
            "graph_lag_events": graph["lag_events"], "passed": true
        }))?
    );
    restored.close().await;
    store.close().await;
    Ok(())
}
