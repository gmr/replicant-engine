use replicant_engine::{evaluation::*, inference::*};
use std::{collections::BTreeMap, time::Duration};
use tokio_util::sync::CancellationToken;

#[test]
fn distributions_and_process_tree_reject_invalid_measurements() {
    let d = distribution((1..=20).map(f64::from)).unwrap();
    assert_eq!(
        (d.median, d.p95, d.maximum),
        (Some(10.5), Some(19.0), Some(20.0))
    );
    assert_eq!(distribution([]).unwrap().p95, None);
    for invalid in [f64::NAN, f64::INFINITY, -1.0] {
        assert!(distribution([invalid]).is_err());
    }
    assert_eq!(
        process_tree_rss_kib("3 2 30\n8 1 800\n2 1 20\n1 0 10", 2),
        Some(50)
    );
    assert_eq!(process_tree_rss_kib("1 0 10", 2), None);
    assert_eq!(process_tree_rss_kib("1 0 10 secret", 1), None);
    assert_eq!(
        process_tree_rss_kib("1 0 18446744073709551615\n2 1 1", 1),
        None
    );
}

#[test]
fn storage_skips_symlinks_and_measurements_never_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("data"), b"abc").unwrap();
    std::os::unix::fs::symlink(temp.path(), temp.path().join("loop")).unwrap();
    assert_eq!(storage_bytes(temp.path()).unwrap(), 3);
    let log = temp.path().join("attempts.jsonl");
    let _measurements = Measurements::create(&log).unwrap();
    assert!(Measurements::create(&log).is_err());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(log).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

async fn setup(
    output: &str,
    delay: Duration,
) -> (
    tempfile::TempDir,
    MeasuredProvider<ScriptedProvider>,
    Request,
) {
    let temp = tempfile::tempdir().unwrap();
    let life = uuid::Uuid::new_v4().to_string();
    let dir = temp.path().join("lives").join(&life);
    std::fs::create_dir_all(&dir).unwrap();
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(dir.join("life.sqlite"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE inbox (created_at TEXT, job_status TEXT, claim_epoch INTEGER)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO inbox VALUES (datetime('now'), 'processing', 42)")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let measurements = Measurements::create(&temp.path().join("attempts.jsonl")).unwrap();
    let provider = MeasuredProvider {
        provider: ScriptedProvider::new([Script {
            life_id: life.clone(),
            prompt: "private prompt".into(),
            output: output.into(),
            delay,
        }]),
        root: temp.path().into(),
        lives: BTreeMap::from([(life.clone(), 0)]),
        measurements,
        canaries: BTreeMap::from([("another-life".into(), "FOREIGN_PRIVATE_MARKER".into())]),
    };
    let request = Request {
        life_id: life,
        epoch: 42,
        prompt: "private prompt".into(),
        profile: Profile {
            model: "fixture".into(),
            revision: "v1".into(),
            template_version: "v1".into(),
            temperature: 0.0,
            seed: 0,
            context_tokens: 4096,
            max_output_tokens: 1024,
            timeout_ms: 5000,
        },
    };
    (temp, provider, request)
}

#[tokio::test]
async fn foreign_output_is_withheld_and_log_contains_no_private_text() {
    let (temp, provider, request) = setup(
        r#"{"action":{"kind":"wait"},"note":"FOREIGN_PRIVATE_MARKER","next_wake_seconds":null}"#,
        Duration::ZERO,
    )
    .await;
    assert!(matches!(
        provider.generate(request, CancellationToken::new()).await,
        Err(InferenceError::InvalidDecision)
    ));
    let (attempts, failed) = provider.measurements.snapshot();
    assert!(!failed);
    assert!(attempts[0].foreign_response_canary);
    assert_eq!(attempts[0].outcome, "invalid");
    let log = std::fs::read_to_string(temp.path().join("attempts.jsonl")).unwrap();
    assert!(!log.contains("FOREIGN_PRIVATE_MARKER"));
    assert!(!log.contains("private prompt"));
    assert_eq!(log.lines().count(), 2);
}

#[tokio::test]
async fn dropped_inference_records_interruption() {
    let (_temp, provider, request) = setup(
        r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
        Duration::from_secs(2),
    )
    .await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(200),
            provider.generate(request, CancellationToken::new())
        )
        .await
        .is_err()
    );
    let (attempts, failed) = provider.measurements.snapshot();
    assert!(!failed);
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].outcome, "interrupted");
    assert!(attempts[0].generation_ms > 0.0);
}

#[tokio::test]
async fn foreign_prompt_is_withheld_before_calling_provider() {
    let (_temp, provider, mut request) = setup(
        r#"{"action":{"kind":"wait"},"note":"","next_wake_seconds":null}"#,
        Duration::ZERO,
    )
    .await;
    request.prompt = "FOREIGN_PRIVATE_MARKER".into();
    assert!(matches!(
        provider.generate(request, CancellationToken::new()).await,
        Err(InferenceError::InvalidRequest)
    ));
    let (attempts, failed) = provider.measurements.snapshot();
    assert!(!failed);
    assert!(attempts[0].foreign_prompt_canary);
    assert_eq!(attempts[0].outcome, "invalid");
    // The underlying script remains available: the rejected prompt never reached it.
    let life = provider.lives.keys().next().unwrap().clone();
    let request = Request {
        life_id: life,
        epoch: 42,
        prompt: "private prompt".into(),
        profile: Profile {
            model: "fixture".into(),
            revision: "v1".into(),
            template_version: "v1".into(),
            temperature: 0.0,
            seed: 0,
            context_tokens: 4096,
            max_output_tokens: 1024,
            timeout_ms: 5000,
        },
    };
    provider
        .generate(request, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(provider.measurements.snapshot().0[1].outcome, "returned");
}

#[tokio::test]
async fn writing_measurements_count_committed_outcomes_without_disclosing_content() {
    use replicant_engine::{
        continuity::{Principal, Role, Store},
        policy::Action,
    };
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).await.unwrap();
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let id = store
        .create(
            &owner,
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    let path = temp.path().join("lives").join(&id).join("life.sqlite");
    assert_eq!(
        writing_counts(&path).await.unwrap(),
        serde_json::json!({"drafts":0,"revisions":0,"completion_decisions":0,"completion_wait_decisions":0})
    );
    for action in [
        Action::Create {
            title: "PRIVATE_TITLE".into(),
            body: "PRIVATE_BODY".into(),
            inspirations: vec![],
        },
        Action::Wait {},
    ] {
        let job = store.claim().await.unwrap().unwrap();
        let mut decision = fixture_decision("creator");
        decision.action = action;
        store
            .finish_response(
                &job,
                Response {
                    life_id: id.clone(),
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
    }
    let sequence = store.get(&owner, &id).await.unwrap().sequence;
    let expected = serde_json::json!({"drafts":1,"revisions":1,"completion_decisions":1,"completion_wait_decisions":1});
    assert_eq!(writing_counts(&path).await.unwrap(), expected);
    assert_eq!(store.get(&owner, &id).await.unwrap().sequence, sequence);
    assert!(store.claim().await.unwrap().is_none());
    store.close().await;
    assert_eq!(writing_counts(&path).await.unwrap(), expected);
    let missing = temp.path().join("missing.sqlite");
    assert!(writing_counts(&missing).await.is_err());
    assert!(!missing.exists());
}
