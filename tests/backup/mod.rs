use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Principal, Role, Store, create_backup_key, restore_backup},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
    reading_demo::story,
};
use std::{os::unix::fs::PermissionsExt, sync::Arc};
fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
#[tokio::test]
async fn encrypted_backup_restores_one_paused_life_without_credentials_dispatch_or_grants() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let store = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    store
        .grant_work(&owner(), &life.id, "grant", &story())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    store
        .capture_reasoning(&job, "fixture", "test", "REASONING_CANARY")
        .await
        .unwrap();
    let mut decision = fixture_decision("creator");
    decision.action = Action::Create {
        title: "Private".into(),
        body: "DRAFT_CANARY".into(),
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
        .await
        .unwrap();
    let other = store
        .create(
            &owner(),
            "other",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    store
        .deliver(&owner(), &other.id, "foreign", "FOREIGN_CANARY")
        .await
        .unwrap();
    store
        .deliver(&owner(), &life.id, "pending", "PENDING_CANARY")
        .await
        .unwrap();
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    let before = store.inspect_status(&owner(), &life.id).await.unwrap();
    let token = store.issue_credential(&owner()).await.unwrap();
    let key = root.path().join("backup.key");
    create_backup_key(&key).unwrap();
    let archive = root.path().join("life.rebackup");
    store
        .backup_life(&owner(), &life.id, &archive, &key)
        .await
        .unwrap();
    assert_eq!(
        store.inspect_status(&owner(), &life.id).await.unwrap(),
        before
    );
    let bytes = std::fs::read(&archive).unwrap();
    for canary in [
        "DRAFT_CANARY",
        "REASONING_CANARY",
        "PENDING_CANARY",
        "FOREIGN_CANARY",
        &token,
    ] {
        assert!(!bytes.windows(canary.len()).any(|w| w == canary.as_bytes()));
    }
    assert_eq!(
        std::fs::metadata(&archive).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let target = root.path().join("restored");
    // Removing the original after backup does not make restoring auto-resume it.
    store
        .transition(&owner(), &life.id, "remove", "removed")
        .await
        .unwrap();
    restore_backup(&archive, &key, &source.join("reasoning.key"), &target)
        .await
        .unwrap();
    let restored = Store::open(&target).await.unwrap();
    assert_eq!(restored.list(&owner()).await.unwrap().len(), 1);
    assert!(restored.authenticate(&token).await.is_err());
    let state = restored.inspect_status(&owner(), &life.id).await.unwrap();
    assert_eq!(state["lifecycle_status"], "paused");
    assert!(state["epoch"].as_i64().unwrap() > before["epoch"].as_i64().unwrap());
    assert_eq!(state["active_ms"], before["active_ms"]);
    assert_eq!(state["budget"]["reserved"], before["budget"]["reserved"]);
    assert_eq!(state["queue"]["pending"], 0);
    assert!(restored.claim().await.unwrap().is_none());
    assert!(
        restored.inspect_library(&owner(), &life.id).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        restored
            .inspect_drafts(&owner(), &life.id, None)
            .await
            .unwrap()["items"][0]["body"],
        "DRAFT_CANARY"
    );
    // Operators can read reasoning, including after a restore.
    assert!(
        restored
            .read_reasoning(&owner(), &life.id, &job.receipt_id)
            .await
            .is_ok()
    );
    let reasoning = Principal {
        role: Role::Reasoning,
        life_scope: life.id.clone(),
        ..owner()
    };
    assert_eq!(
        restored
            .read_reasoning(&reasoning, &life.id, &job.receipt_id)
            .await
            .unwrap()["text"],
        "REASONING_CANARY"
    );
    restored.rebuild_graph(&owner(), &life.id).await.unwrap();
    let graph = restored
        .inspect_graph(&owner(), &life.id, None, None)
        .await
        .unwrap();
    assert!(
        !graph["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "ACCESS_TO")
    );
    assert_eq!(graph["lag_events"], 0);
    let events = restored.events(&owner(), &life.id, 0).await.unwrap();
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("FOREIGN_CANARY")
    );
    assert!(events.iter().any(|e| e.kind == "operator_restored"
        && e.payload["policy_id"] == replicant_engine::policy::policy_id()));
    restored.close().await;
    store.close().await;
}
#[tokio::test]
async fn backup_requires_paused_operator_scope_and_never_overwrites_archive_or_key() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::with_clock(&root.path().join("source"), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    let key = root.path().join("key");
    create_backup_key(&key).unwrap();
    let original_key = std::fs::read(&key).unwrap();
    assert!(create_backup_key(&key).is_err());
    assert_eq!(std::fs::read(&key).unwrap(), original_key);
    let archive = root.path().join("archive");
    assert!(matches!(
        store.backup_life(&owner(), &life.id, &archive, &key).await,
        Err(Error::Conflict)
    ));
    let observer = Principal {
        role: Role::Observer,
        life_scope: life.id.clone(),
        ..owner()
    };
    assert!(matches!(
        store.backup_life(&observer, &life.id, &archive, &key).await,
        Err(Error::Denied)
    ));
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    store
        .backup_life(&owner(), &life.id, &archive, &key)
        .await
        .unwrap();
    let original = std::fs::read(&archive).unwrap();
    assert!(
        store
            .backup_life(&owner(), &life.id, &archive, &key)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&archive).unwrap(), original);
    store.close().await;
}
#[tokio::test]
async fn corrupt_or_wrong_key_restore_fails_before_publication_and_existing_paths_survive() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let store = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    let key = root.path().join("key");
    create_backup_key(&key).unwrap();
    let wrong = root.path().join("wrong");
    create_backup_key(&wrong).unwrap();
    let archive = root.path().join("archive");
    store
        .backup_life(&owner(), &life.id, &archive, &key)
        .await
        .unwrap();
    let target = root.path().join("target");
    assert!(
        restore_backup(&archive, &wrong, &source.join("reasoning.key"), &target)
            .await
            .is_err()
    );
    assert!(
        restore_backup(&archive, &key, &wrong, &target)
            .await
            .is_err()
    );
    assert!(!target.exists());
    std::fs::create_dir(&target).unwrap();
    assert!(
        restore_backup(&archive, &key, &source.join("reasoning.key"), &target)
            .await
            .is_err()
    );
    assert!(std::fs::read_dir(&target).unwrap().next().is_none());
    std::fs::remove_dir(&target).unwrap();
    let mut bytes = std::fs::read(&archive).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&archive, bytes).unwrap();
    assert!(
        restore_backup(&archive, &key, &source.join("reasoning.key"), &target)
            .await
            .is_err()
    );
    assert!(!target.exists());
    store.close().await;
}

#[tokio::test]
async fn concurrent_restores_publish_one_complete_store_without_replacement() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let store = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    let key = root.path().join("key");
    create_backup_key(&key).unwrap();
    let archive = root.path().join("archive");
    store
        .backup_life(&owner(), &life.id, &archive, &key)
        .await
        .unwrap();
    let target = root.path().join("target");
    let reasoning = source.join("reasoning.key");
    let (a, b) = tokio::join!(
        restore_backup(&archive, &key, &reasoning, &target),
        restore_backup(&archive, &key, &reasoning, &target)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    let restored = Store::open(&target).await.unwrap();
    assert_eq!(restored.list(&owner()).await.unwrap().len(), 1);
    assert_eq!(
        restored.get(&owner(), &life.id).await.unwrap().status,
        "paused"
    );
    assert_eq!(
        restored
            .events(&owner(), &life.id, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "operator_restored")
            .count(),
        1
    );
    restored.close().await;
    store.close().await;
}

#[tokio::test]
async fn operator_cli_obeys_store_lock_and_round_trips_a_paused_life() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let store = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let life = store
        .create(
            &owner(),
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    store
        .transition(&owner(), &life.id, "pause", "paused")
        .await
        .unwrap();
    let key = root.path().join("key");
    let binary = env!("CARGO_BIN_EXE_replicant-engine");
    assert!(
        std::process::Command::new(binary)
            .arg("backup-key")
            .arg(&key)
            .output()
            .unwrap()
            .status
            .success()
    );
    let archive = root.path().join("archive");
    let mut command = std::process::Command::new(binary);
    command
        .arg("backup")
        .arg(&source)
        .arg(&life.id)
        .arg(&archive)
        .arg(&key);
    assert!(!command.output().unwrap().status.success());
    assert!(!archive.exists());
    store.close().await;
    drop(store);
    let backup = command.output().unwrap();
    assert!(
        backup.status.success(),
        "{}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let target = root.path().join("restored");
    let restore = std::process::Command::new(binary)
        .arg("restore")
        .arg(&archive)
        .arg(&key)
        .arg(source.join("reasoning.key"))
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        restore.status.success(),
        "{}",
        String::from_utf8_lossy(&restore.stderr)
    );
    let restored = Store::open(&target).await.unwrap();
    assert_eq!(
        restored.get(&owner(), &life.id).await.unwrap().status,
        "paused"
    );
    assert!(restored.claim().await.unwrap().is_none());
    restored.close().await;
}
#[tokio::test]
async fn purge_erases_one_life_and_its_host_rows() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::with_clock(root.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let seed = include_str!("../../examples/mara.toml");
    let life = store.create(&owner(), "a", seed, "UTC").await.unwrap();
    let other = store.create(&owner(), "b", seed, "UTC").await.unwrap();
    let scoped = Principal {
        actor_id: "watcher".into(),
        display_name: "Watcher".into(),
        role: Role::Observer,
        life_scope: life.id.clone(),
    };
    let token = store.issue_credential(&scoped).await.unwrap();
    // Two lives share the name, so a name is ambiguous.
    assert!(matches!(
        store.purge_life(&owner(), "mara").await,
        Err(Error::Invalid)
    ));
    assert!(matches!(
        store.purge_life(&scoped, &life.id).await,
        Err(Error::Denied)
    ));
    assert_eq!(store.purge_life(&owner(), &life.id).await.unwrap(), life.id);
    assert!(!root.path().join("lives").join(&life.id).exists());
    assert!(store.authenticate(&token).await.is_err());
    assert!(matches!(
        store.get(&owner(), &life.id).await,
        Err(Error::NotFound)
    ));
    store.get(&owner(), &other.id).await.unwrap();
    store.close().await;
    drop(store);
    let store = Store::open(root.path()).await.unwrap();
    store.get(&owner(), &other.id).await.unwrap();
    assert!(matches!(
        store.purge_life(&owner(), &life.id).await,
        Err(Error::NotFound)
    ));
}
