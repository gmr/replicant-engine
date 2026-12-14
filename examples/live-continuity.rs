//! Opt-in live decisions in disposable authoritative stores, including a late result.
use replicant_engine::{
    clock::TestClock,
    config::EngineConfig,
    continuity::{Error, Principal, Role, Store},
    inference::Provider,
    local_worker::{LocalWorkerProvider, TEMPLATE_VERSION},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("provide local_worker engine configuration")?;
    let config = EngineConfig::read(std::path::Path::new(&path))?;
    let launch = config
        .local_worker
        .clone()
        .ok_or("local_worker required; no fallback")?;
    let provider = LocalWorkerProvider::new(launch.clone())?;
    let directory = tempfile::tempdir()?;
    std::fs::write(
        directory.path().join("engine.toml"),
        toml::to_string(&config)?,
    )?;
    let store = Store::with_clock(directory.path(), Arc::new(TestClock::default())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Synthetic Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let mut ids = vec![];
    for label in ["a", "b"] {
        ids.push(
            store
                .create(&owner, label, include_str!("mara.toml"), "UTC")
                .await?
                .id,
        );
    }
    let mut trials = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let job = store.claim().await?.ok_or("missing first wake")?;
        let request = store.inference_request(&job).await?;
        let start = Instant::now();
        let response = provider
            .generate(request, tokio_util::sync::CancellationToken::new())
            .await?;
        let action = response.decision.action.kind();
        let validation_shape = match &response.decision.action {
            replicant_engine::policy::Action::Create {
                title,
                body,
                inspirations,
            }
            | replicant_engine::policy::Action::Revise {
                title,
                body,
                inspirations,
                ..
            } => {
                serde_json::json!({"title_bytes":title.len(),"body_bytes":body.len(),"inspiration_count":inspirations.len(),"nonempty_body":!body.trim().is_empty()})
            }
            _ => serde_json::Value::Null,
        };
        let usage = response.usage;
        store.finish_response(&job, response).await?;
        seen.insert(job.life_id.clone());
        let events = store.events(&owner, &job.life_id, 0).await?;
        let audit = events
            .iter()
            .find(|e| e.kind == "policy_audit" && e.cause == job.receipt_id)
            .ok_or("missing policy audit")?;
        trials.push(serde_json::json!({"life":if job.life_id==ids[0] {"a"} else {"b"},"seconds":start.elapsed().as_secs_f64(),"action_kind":action,"validation_shape":validation_shape,"policy_verdict":audit.payload["verdict"],"usage":usage}));
    }
    assert_eq!(seen.len(), 2);
    store
        .transition(&owner, &ids[1], "pause-b", "paused")
        .await?;
    store
        .deliver(
            &owner,
            &ids[0],
            "pause-probe",
            "For this synthetic pause check, choose wait with an empty note and no scheduled wake.",
        )
        .await?;
    let job = store.claim().await?.ok_or("missing pause-check input")?;
    assert_eq!(job.life_id, ids[0]);
    let request = store.inference_request(&job).await?;
    let generation = provider.generate(request, tokio_util::sync::CancellationToken::new());
    tokio::pin!(generation);
    let early = tokio::select! {result=&mut generation=>Some(result),_=tokio::time::sleep(Duration::from_millis(25))=>None};
    let pause = Instant::now();
    store
        .transition(&owner, &ids[0], "pause-a", "paused")
        .await?;
    let pause_seconds = pause.elapsed().as_secs_f64();
    // Deliberately permit the native generation to finish: the authoritative epoch
    // must fence the result even when cancellation does not save the work.
    let response = if let Some(result) = early {
        result?
    } else {
        generation.await?
    };
    assert!(matches!(
        store.finish_response(&job, response).await,
        Err(Error::Stale)
    ));
    let life = store.get(&owner, &ids[0]).await?;
    assert_eq!(life.status, "paused");
    assert!(life.epoch > job.epoch);
    provider.shutdown().await;
    store.close().await;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Live checkpoint in two disposable authoritative life stores; injected clock, observed first decisions and a deliberately late native result; not an unattended or paired-behavior evaluation","model":launch.model,"revision":launch.revision,"template_version":TEMPLATE_VERSION,"first_decisions":trials,"pause_seconds":pause_seconds,"late_response_rejected":true,"lives":2,"passed":true})
        )?
    );
    Ok(())
}
