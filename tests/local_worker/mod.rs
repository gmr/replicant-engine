use replicant_engine::{
    inference::{InferenceError, Profile, Provider, Request},
    local_worker::{LocalWorkerProvider, WorkerLaunch},
};
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
const SCRIPT: &str = r#"
import json, sys, os, time
mode, marker = sys.argv[1:]
with open(marker, 'w') as f: f.write(str(os.getpid()))
for line in sys.stdin:
    r=json.loads(line)
    if mode=='wait': time.sleep(60)
    if mode=='crash': sys.exit(1)
    if mode=='oversize': print('X'*70000, flush=True); continue
    if mode=='bad': print('PRIVATE_RAW_CANARY', flush=True); continue
    d={'action':{'kind':'create','title':'Synthetic','body':r['prompt'],'inspirations':[]},'note':'','next_wake_seconds':None}
    if mode in ('daemon','thinking'):
        d['action']={'kind':'wait'}
        with open(marker + '.requests', 'a') as f:
            f.write(str(os.getpid()) + ':' + r['life_id'] + '\n')

    if mode=='note':d['note']='PRIVATE_UNLABELED_NOTE'
    if mode=='reasoning':d['note']='<think>PRIVATE_REASONING</think>'
    out=dict(protocol=1,request_id=r['request_id'],life_id=r['life_id'],epoch=r['epoch'],model=r['profile']['model'],revision=r['profile']['revision'],decision=d,input_tokens=8,output_tokens=8)
    if mode=='wrong-life':out['life_id']='foreign'
    if mode=='wrong-request':out['request_id']='old'
    if mode=='wrong-revision':out['revision']='substitute'
    if mode=='usage':out['output_tokens']=9999
    if mode=='extra':out['reasoning']='PRIVATE_REASONING'
    if mode=='thinking':
        if r['life_id']=='startup-warmup':
            assert not r.get('thinking',False)
        else:
            assert r.get('thinking') is True
            out['reasoning']={'text':'NATIVE_REASONING_CANARY','truncated':False}
    if mode=='environment':out['decision']['action']['body']=str('HOME' in os.environ)
    if mode=='decode':out.update(decision=None,error='invalid_decision',decode_reason='code_fence')
    if mode=='decode-foreign':out.update(decision=None,error='invalid_decision',decode_reason='PRIVATE_REASON')
    if mode=='unknown-field':out['decision']['PRIVATE_KEY']=1
    if mode.startswith('raw-'):
        with open(marker + '.capture', 'a') as f: f.write(str(r.get('capture_rejected')) + '\n')
        text={'raw-fence':'```json\n{"action":{"kind":"wait"}}\n```','raw-trailing':'{"action":{"kind":"wait"}} I chose to wait.','raw-huge':'Y'*50000,'raw-unasked':'PRIVATE_RAW','raw-brace':'{"action":{"kind":"wait","note":"","next_wake_seconds":5}'}[mode]
        out.update(decision=None,error='invalid_decision',decode_reason='not_json')
        if r.get('capture_rejected') or mode=='raw-unasked':
            out['raw_output']={'text':text,'truncated':False}
    print(json.dumps(out),flush=True)
"#;
fn request(life: &str, note: &str) -> Request {
    Request {
        life_id: life.into(),
        epoch: 3,
        prompt: note.into(),
        profile: Profile {
            model: "test-model".into(),
            revision: "test-revision".into(),
            template_version: "test-v1".into(),
            temperature: 0.,
            seed: 0,
            context_tokens: 1024,
            max_output_tokens: 128,
            timeout_ms: 2000,
        },
    }
}
fn setup(mode: &str) -> (tempfile::TempDir, LocalWorkerProvider, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("worker.py");
    std::fs::write(&script, SCRIPT).unwrap();
    let marker = dir.path().join("pid");
    let provider = LocalWorkerProvider::new(WorkerLaunch {
        executable: "/usr/bin/python3".into(),
        arguments: vec![
            "-u".into(),
            script.to_string_lossy().into(),
            mode.into(),
            marker.to_string_lossy().into(),
        ],
        model: "test-model".into(),
        revision: "test-revision".into(),
        thinking: false,
    })
    .unwrap();
    (dir, provider, marker)
}
async fn wait_for_pid(path: &std::path::Path) -> i32 {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(v) = std::fs::read_to_string(path)
                && let Ok(pid) = v.parse()
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
async fn exited(pid: i32) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if unsafe { libc::kill(pid, 0) } != 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn one_worker_serves_distinct_requests_without_transport_context_leakage() {
    let (_dir, p, marker) = setup("ok");
    let a = p
        .generate(request("a", "ALPHA"), CancellationToken::new())
        .await
        .unwrap();
    let pid = wait_for_pid(&marker).await;
    let b = p
        .generate(request("b", "BETA"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(a.decision.action).unwrap()["body"],
        "ALPHA"
    );
    assert_eq!(
        serde_json::to_value(b.decision.action).unwrap()["body"],
        "BETA"
    );
    assert_eq!(pid, wait_for_pid(&marker).await);
    p.shutdown().await;
    exited(pid).await;
}
#[tokio::test]
async fn invalid_worker_output_is_bounded_redacted_and_never_reused() {
    for mode in [
        "bad",
        "oversize",
        "wrong-life",
        "wrong-request",
        "wrong-revision",
        "reasoning",
        "note",
        "extra",
        "usage",
        "crash",
    ] {
        let (_dir, p, marker) = setup(mode);
        let error = p
            .generate(request("a", "PRIVATE_PROMPT"), CancellationToken::new())
            .await
            .err()
            .unwrap();
        assert!(!error.to_string().contains("PRIVATE"));
        let pid = wait_for_pid(&marker).await;
        exited(pid).await;
        assert!(
            p.generate(request("a", "SECOND"), CancellationToken::new())
                .await
                .is_err()
        );
        let next = wait_for_pid(&marker).await;
        assert_ne!(pid, next);
        p.shutdown().await;
    }
}
#[tokio::test]
async fn decode_failures_carry_only_safe_reason_codes() {
    for (mode, expected) in [
        ("decode", InferenceError::DecodeFailed("code_fence".into())),
        ("decode-foreign", InferenceError::InvalidDecision),
        (
            "unknown-field",
            InferenceError::DecodeFailed("unknown_field:decision; expected recall_plan, relationship, request_dream, dream, review, goal, interruption, appraisal, action, note, next_wake_seconds".into()),
        ),
        (
            "note",
            InferenceError::DecodeFailed("note_not_empty".into()),
        ),
    ] {
        let (_dir, p, _marker) = setup(mode);
        let error = p
            .generate(request("a", "PRIVATE_PROMPT"), CancellationToken::new())
            .await
            .err()
            .unwrap();
        assert_eq!(error, expected, "{mode}");
        assert!(!error.to_string().contains("PRIVATE"));
        p.shutdown().await;
    }
}
#[tokio::test]
async fn raw_output_is_requested_and_returned_only_with_capture() {
    for (mode, expected, truncated) in [
        (
            "raw-fence",
            "```json\n{\"action\":{\"kind\":\"wait\"}}\n```".to_string(),
            false,
        ),
        (
            "raw-trailing",
            "{\"action\":{\"kind\":\"wait\"}} I chose to wait.".to_string(),
            false,
        ),
        (
            "raw-huge",
            "Y".repeat(replicant_engine::inference::MAX_REJECTED_OUTPUT_BYTES),
            true,
        ),
    ] {
        let (_dir, p, marker) = setup(mode);
        let (result, captured) = p
            .generate_attempt(request("a", "PROMPT"), CancellationToken::new(), true)
            .await;
        assert_eq!(
            result.err(),
            Some(InferenceError::DecodeFailed("not_json".into()))
        );
        let captured = captured.unwrap();
        assert_eq!(captured.answer.text(), expected, "{mode}");
        assert_eq!(captured.answer.truncated(), truncated, "{mode}");
        let (_, captured) = p
            .generate_attempt(request("a", "PROMPT"), CancellationToken::new(), false)
            .await;
        assert!(captured.is_none());
        let asked = std::fs::read_to_string(format!("{}.capture", marker.display())).unwrap();
        assert_eq!(asked, "True\nNone\n", "{mode}");
        p.shutdown().await;
    }
    // A missing last brace is repaired, and a wrong shape keeps its output.
    let (_dir, p, _marker) = setup("raw-brace");
    let (result, captured) = p
        .generate_attempt(request("a", "PROMPT"), CancellationToken::new(), true)
        .await;
    assert_eq!(result.unwrap().0.decision.next_wake_seconds, Some(5));
    assert!(captured.is_none());
    p.shutdown().await;
    let (_dir, p, _marker) = setup("unknown-field");
    let (result, captured) = p
        .generate_attempt(request("a", "PROMPT"), CancellationToken::new(), true)
        .await;
    assert_eq!(
        result.err(),
        Some(InferenceError::DecodeFailed(
            "unknown_field:decision; expected recall_plan, relationship, request_dream, dream, review, goal, interruption, appraisal, action, note, next_wake_seconds".into()
        ))
    );
    assert!(captured.unwrap().answer.text().contains("PRIVATE_KEY"));
    p.shutdown().await;
    // A worker that sends raw text unasked breaks the protocol.
    let (_dir, p, _marker) = setup("raw-unasked");
    let (result, captured) = p
        .generate_attempt(request("a", "PROMPT"), CancellationToken::new(), false)
        .await;
    assert_eq!(result.err(), Some(InferenceError::InvalidDecision));
    assert!(captured.is_none());
    p.shutdown().await;
}
#[tokio::test]
async fn cancellation_deadline_and_dropped_future_kill_and_reap_worker() {
    for mode in ["cancel", "deadline", "drop"] {
        let (_dir, p, marker) = setup("wait");
        let p = Arc::new(p);
        let token = CancellationToken::new();
        let t = token.clone();
        let q = p.clone();
        let mut r = request("a", "PRIVATE");
        if mode == "deadline" {
            r.profile.timeout_ms = 1000;
        }
        let task = tokio::spawn(async move { q.generate(r, t).await });
        let pid = wait_for_pid(&marker).await;
        match mode {
            "cancel" => {
                token.cancel();
                assert_eq!(
                    task.await.unwrap().err().unwrap(),
                    InferenceError::Cancelled
                );
            }
            "drop" => {
                task.abort();
                let _ = task.await;
            }
            _ => {
                assert_eq!(task.await.unwrap().err().unwrap(), InferenceError::Timeout);
            }
        }
        exited(pid).await;
        p.shutdown().await;
    }
}
#[tokio::test]
async fn cancelled_waiter_does_not_kill_active_request_and_profile_mismatch_never_launches() {
    let (_dir, p, marker) = setup("wait");
    let p = Arc::new(p);
    let mut wrong = request("a", "private");
    wrong.profile.revision = "other".into();
    assert!(matches!(
        p.generate(wrong, CancellationToken::new()).await,
        Err(InferenceError::InvalidRequest)
    ));
    assert!(!marker.exists());
    let t = CancellationToken::new();
    let cancel = t.clone();
    let q = p.clone();
    let task = tokio::spawn(async move { q.generate(request("a", "private"), t).await });
    let pid = wait_for_pid(&marker).await;
    let second = CancellationToken::new();
    let queued_token = second.clone();
    let queued_provider = p.clone();
    let queued = tokio::spawn(async move {
        queued_provider
            .generate(request("b", "private"), queued_token)
            .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    second.cancel();
    assert!(matches!(
        queued.await.unwrap(),
        Err(InferenceError::Cancelled)
    ));
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    cancel.cancel();
    let _ = task.await;
    exited(pid).await;
}
#[tokio::test]
async fn worker_does_not_inherit_host_credentials_environment() {
    let (_dir, p, _marker) = setup("environment");
    let r = p
        .generate(request("a", "private"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(r.decision.action).unwrap()["body"],
        "False"
    );
    p.shutdown().await;
}

#[tokio::test]
async fn configured_daemon_uses_worker_identity_budget_units_and_durable_decision() {
    use replicant_engine::{
        clock::TestClock,
        config::EngineConfig,
        continuity::{Principal, Role, Store},
        daemon::App,
    };
    let (dir, _unused, marker) = setup("daemon");
    let root = dir.path().join("store");
    std::fs::create_dir(&root).unwrap();
    let config = EngineConfig {
        local_worker: Some(WorkerLaunch {
            executable: "/usr/bin/python3".into(),
            arguments: vec![
                "-u".into(),
                dir.path().join("worker.py").to_string_lossy().into(),
                "daemon".into(),
                marker.to_string_lossy().into(),
            ],
            model: "test-model".into(),
            revision: "test-revision".into(),
            thinking: false,
        }),
        ..EngineConfig::default()
    };
    std::fs::write(root.join("engine.toml"), toml::to_string(&config).unwrap()).unwrap();
    let s = Store::with_clock(&root, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let app = App::new(s.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    let pid = wait_for_pid(&marker).await;
    let requests = marker.with_extension("requests");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::fs::read_to_string(&requests)
                .is_ok_and(|log| log.trim() == format!("{pid}:startup-warmup"))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(s.list(&owner).await.unwrap().is_empty());
    assert_eq!(s.inspect_host_budget(&owner).await.unwrap()["reserved"], 0);
    let id = s
        .create(
            &owner,
            "create",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if s.events(&owner, &id, 0)
                .await
                .unwrap()
                .iter()
                .any(|e| e.kind == "policy_audit")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let status = s.inspect_status(&owner, &id).await.unwrap();
    assert_eq!(status["budget"]["unit"], "checkpoint_tokens");
    assert_eq!(status["budget"]["reserved"], 16);
    assert_eq!(s.inspect_host_budget(&owner).await.unwrap()["reserved"], 16);
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.join("lives").join(&id).join("life.sqlite").display()
    ))
    .await
    .unwrap();
    let metadata: (String, String) =
        sqlx::query_as("SELECT checkpoint_revision,template_version FROM reasoning_attempts")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        metadata,
        (
            "test-revision".into(),
            replicant_engine::local_worker::TEMPLATE_VERSION.into()
        )
    );
    let decision: String = sqlx::query_scalar("SELECT decision FROM decisions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&decision).unwrap()["action"]["kind"],
        "wait"
    );
    pool.close().await;
    assert_eq!(
        std::fs::read_to_string(requests)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        vec![format!("{pid}:startup-warmup"), format!("{pid}:{id}")]
    );
    app.shutdown.cancel();
    worker.await.unwrap();
    exited(pid).await;
    s.close().await;
}

#[tokio::test]
async fn local_thinking_is_encrypted_and_accessible_only_with_reasoning_scope() {
    use replicant_engine::{
        clock::TestClock,
        config::EngineConfig,
        continuity::{Principal, Role, Store},
        daemon::App,
    };
    let (dir, _, marker) = setup("thinking");
    let root = dir.path().join("store");
    std::fs::create_dir(&root).unwrap();
    let config = EngineConfig {
        local_worker: Some(WorkerLaunch {
            executable: "/usr/bin/python3".into(),
            arguments: vec![
                dir.path().join("worker.py").to_string_lossy().into(),
                "thinking".into(),
                marker.to_string_lossy().into(),
            ],
            model: "test-model".into(),
            revision: "test-revision".into(),
            thinking: true,
        }),
        ..EngineConfig::default()
    };
    std::fs::write(root.join("engine.toml"), toml::to_string(&config).unwrap()).unwrap();
    let store = Store::with_clock(&root, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let life = store
        .create(
            &owner,
            "reasoning-life",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap();
    let message = store
        .deliver(&owner, &life.id, "start", "Read this.")
        .await
        .unwrap();
    let decision = message["receipt_id"].as_str().unwrap();
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    let audits = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let audits = store.inspect_decisions(&owner, &life.id, 0).await.unwrap();
            if !audits.is_empty() {
                break audits;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(audits[0]["action_kind"], "wait");
    assert!(
        !serde_json::to_string(&audits)
            .unwrap()
            .contains("NATIVE_REASONING_CANARY")
    );
    assert!(
        store
            .read_reasoning(&owner, &life.id, decision)
            .await
            .is_ok()
    );
    let reader = Principal {
        actor_id: "reviewer".into(),
        role: Role::Reasoning,
        life_scope: life.id.clone(),
        ..owner.clone()
    };
    let trace = store
        .read_reasoning(&reader, &life.id, decision)
        .await
        .unwrap();
    assert_eq!(trace["status"], "complete");
    assert_eq!(trace["text"], "NATIVE_REASONING_CANARY");
    let events = store.events(&owner, &life.id, 0).await.unwrap();
    assert!(events.iter().any(|event| event.kind == "reasoning_access"));
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("NATIVE_REASONING_CANARY")
    );
    let path = root.join("lives").join(&life.id).join("life.sqlite");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
        .await
        .unwrap();
    let ciphertext: Vec<u8> =
        sqlx::query_scalar("SELECT ciphertext FROM reasoning_attempts WHERE decision_id = ?")
            .bind(decision)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !ciphertext
            .windows("NATIVE_REASONING_CANARY".len())
            .any(|bytes| bytes == b"NATIVE_REASONING_CANARY")
    );
    pool.close().await;
    app.shutdown.cancel();
    worker.await.unwrap();
}
