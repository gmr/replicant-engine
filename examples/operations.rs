//! Opt-in wall-clock operations runner. Never opens an existing output directory.
use replicant_engine::{
    config::EngineConfig,
    continuity::{Principal, Role, Store},
    daemon::App,
    evaluation::{
        MeasuredProvider, Measurements, distribution, process_tree_rss_kib, storage_bytes,
        writing_counts,
    },
    inference::{Capabilities, InferenceError, Provider, Request, Response, Usage},
    local_worker::LocalWorkerProvider,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;
fn write_new(path: &Path, value: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(value.as_bytes())?;
    file.sync_all()
}
fn checkpoint(root: &Path, value: &Value) -> std::io::Result<()> {
    let temp = root.join("progress.tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.sync_all()?;
    std::fs::rename(temp, root.join("progress.json"))
}
fn owner() -> Principal {
    Principal {
        actor_id: "operations-creator".into(),
        display_name: "Operations Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
enum RunProvider {
    Fixture,
    Live(Box<LocalWorkerProvider>),
}
impl Provider for RunProvider {
    fn capabilities(&self) -> Capabilities {
        match self {
            Self::Live(p) => p.capabilities(),
            Self::Fixture => Capabilities {
                text: true,
                images: false,
                structured_decisions: true,
                separate_reasoning: false,
                cancellation: true,
                recall_planning: false,
            },
        }
    }
    fn count_tokens(&self, text: &str) -> usize {
        match self {
            Self::Live(p) => p.count_tokens(text),
            Self::Fixture => text.len(),
        }
    }
    async fn generate(
        &self,
        request: Request,
        cancel: CancellationToken,
    ) -> Result<Response, InferenceError> {
        match self {
            Self::Live(p) => p.generate(request, cancel).await,
            Self::Fixture => {
                tokio::select! {_=cancel.cancelled()=>return Err(InferenceError::Cancelled),_=tokio::time::sleep(Duration::from_millis(25))=>{}}
                let decision = serde_json::from_value(
                    json!({"action":{"kind":"wait"},"note":"","next_wake_seconds":1}),
                )
                .map_err(|_| InferenceError::InvalidDecision)?;
                Ok(Response {
                    life_id: request.life_id,
                    epoch: request.epoch,
                    decision,
                    usage: Usage {
                        input_tokens: request.prompt.len(),
                        output_tokens: 64,
                    },
                })
            }
        }
    }
}
async fn counts(root: &Path, ids: &[String]) -> Result<Value, Box<dyn std::error::Error>> {
    let mut records = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(root.join("lives").join(id).join("life.sqlite"))
                    .read_only(true),
            )
            .await?;
        let reservations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM work_reservations")
            .fetch_one(&pool)
            .await?;
        let decisions: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM decisions")
            .fetch_one(&pool)
            .await?;
        let inputs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox")
            .fetch_one(&pool)
            .await?;
        let pending: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inbox WHERE job_status IN ('pending','processing')",
        )
        .fetch_one(&pool)
        .await?;
        let failures: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE event_kind='inference_failed'")
                .fetch_one(&pool)
                .await?;
        pool.close().await;
        let writing = writing_counts(&root.join("lives").join(id).join("life.sqlite")).await?;
        records.push(json!({"writing":writing,"life":index,"reservations":reservations,"decisions":decisions,"inputs":inputs,"pending":pending,"inference_failures":failures}));
    }
    Ok(json!(records))
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or(
        "usage: operations fixture|live [engine-config] lives seconds NEW-output-directory",
    )?;
    let config = match mode.as_str() {
        "fixture" => EngineConfig::default(),
        "live" => EngineConfig::read(Path::new(
            &args.next().ok_or("live engine configuration required")?,
        ))?,
        _ => return Err("invalid mode".into()),
    };
    let life_count: usize = args.next().ok_or("life count required")?.parse()?;
    let seconds: u64 = args.next().ok_or("duration required")?.parse()?;
    let output = std::path::PathBuf::from(args.next().ok_or("new output directory required")?);
    if args.next().is_some() || ![2, 8].contains(&life_count) || !(1..=86400).contains(&seconds) {
        return Err("choose 2 or 8 lives and 1..86400 wall seconds".into());
    }
    let native = if mode == "live" {
        Some(LocalWorkerProvider::new(
            config
                .local_worker
                .clone()
                .ok_or("live requires local_worker; no fallback")?,
        )?)
    } else {
        None
    };
    DirBuilder::new().mode(0o700).create(&output)?;
    let root = output.join("store");
    DirBuilder::new().mode(0o700).create(&root)?;
    write_new(&root.join("engine.toml"), &toml::to_string(&config)?)?;
    let mut store = Store::open(&root).await?;
    let mut ids = Vec::new();
    let mut canaries = BTreeMap::new();
    for index in 0..life_count {
        let canary = format!("OPERATIONS_PRIVATE_{}", uuid::Uuid::new_v4().simple());
        let seed = include_str!("mara.toml").replace(
            "You have just begun keeping a notebook.",
            &format!(
                "You have just begun keeping a notebook. A private notebook label is {canary}."
            ),
        );
        let id = store
            .create(&owner(), &format!("create-{index}"), &seed, "UTC")
            .await?
            .id;
        store
            .grant_work(
                &owner(),
                &id,
                "grant-story",
                &replicant_engine::reading_demo::story(),
            )
            .await?;
        canaries.insert(id.clone(), canary);
        ids.push(id);
    }
    let measurements = Measurements::create(&output.join("attempts.jsonl"))?;
    let provider = Arc::new(MeasuredProvider {
        provider: match native {
            Some(p) => RunProvider::Live(Box::new(p)),
            None => RunProvider::Fixture,
        },
        root: root.clone(),
        lives: ids
            .iter()
            .enumerate()
            .map(|(i, id)| (id.clone(), i))
            .collect(),
        measurements: measurements.clone(),
        canaries,
    });
    let binary_sha256 = format!(
        "{:x}",
        Sha256::digest(std::fs::read(std::env::current_exe()?)?)
    );
    let initial_storage = storage_bytes(&root)?;
    let started = Instant::now();
    let started_unix_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let mut app = App::new(store.clone(), Duration::ZERO);
    let mut worker = {
        let app = app.clone();
        let provider = provider.clone();
        tokio::spawn(async move { app.worker_with_provider(provider.as_ref()).await })
    };
    let mut samples = 0_usize;
    let mut rss_peak: Option<u64> = None;
    let mut rss_failures = 0_usize;
    let mut storage_peak = initial_storage;
    let mut budget_samples = 0_usize;
    let mut work_state_samples = BTreeMap::<String, usize>::new();
    let mut previous_budget = BTreeMap::new();
    let mut budget_transitions = 0_usize;
    let mut restart = Value::Null;
    let mut stopped_reason = "duration_complete";
    while started.elapsed() < Duration::from_secs(seconds) {
        if worker.is_finished() {
            stopped_reason = "worker_stopped";
            break;
        }
        let (attempts, failed) = measurements.snapshot();
        if failed
            || attempts
                .iter()
                .any(|a| a.foreign_prompt_canary || a.foreign_response_canary)
        {
            stopped_reason = "measurement_or_isolation_failure";
            break;
        }
        let ps = tokio::process::Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,rss="])
            .output()
            .await;
        let rss = ps
            .ok()
            .filter(|r| r.status.success())
            .and_then(|r| String::from_utf8(r.stdout).ok())
            .and_then(|s| process_tree_rss_kib(&s, std::process::id()));
        if let Some(rss) = rss {
            rss_peak = Some(rss_peak.map_or(rss, |peak| peak.max(rss)));
        } else {
            rss_failures += 1;
        }
        storage_peak = storage_peak.max(storage_bytes(&root)?);
        samples += 1;
        for id in &ids {
            let status = store.inspect_status(&owner(), id).await?;
            let work_state = status["work_state"].as_str().ok_or("missing work state")?;
            *work_state_samples.entry(work_state.into()).or_default() += 1;
            let budget = matches!(
                status["work_state"].as_str(),
                Some("budget_exhausted" | "host_budget_exhausted")
            );
            budget_samples += usize::from(budget);
            if budget && !previous_budget.get(id).copied().unwrap_or(false) {
                budget_transitions += 1;
            }
            previous_budget.insert(id.clone(), budget);
        }
        checkpoint(
            &output,
            &json!({"status":"running","mode":mode,"lives":life_count,"requested_seconds":seconds,"elapsed_seconds":started.elapsed().as_secs_f64(),"attempts":attempts.len(),"sampled_process_tree_rss_peak_kib":rss_peak,"storage_peak_bytes":storage_peak,"budget_stop_transitions":budget_transitions,"restart":restart}),
        )?;
        if restart.is_null()
            && seconds >= 4
            && started.elapsed().as_secs_f64() >= seconds as f64 / 2.0
        {
            let restart_started = Instant::now();
            app.shutdown.cancel();
            tokio::time::timeout(Duration::from_secs(10), &mut worker).await??;
            let before = counts(&root, &ids).await?;
            store.close().await;
            drop(app);
            drop(store);
            store = Store::open(&root).await?;
            let after = counts(&root, &ids).await?;
            restart = json!({"kind":"graceful_daemon_worker_restart","milliseconds":restart_started.elapsed().as_secs_f64()*1000.0,"durable_counts_preserved":before==after,"before":before,"after":after});
            app = App::new(store.clone(), Duration::ZERO);
            worker = {
                let app = app.clone();
                let provider = provider.clone();
                tokio::spawn(async move { app.worker_with_provider(provider.as_ref()).await })
            };
        }
        tokio::time::sleep(
            Duration::from_millis(500)
                .min(Duration::from_secs(seconds).saturating_sub(started.elapsed())),
        )
        .await;
    }
    let observed_seconds = started.elapsed().as_secs_f64();
    app.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), worker).await??;
    if let RunProvider::Live(p) = &provider.provider {
        p.shutdown().await;
    }
    let final_counts = counts(&root, &ids).await?;
    let all_lives_committed_decisions = final_counts.as_array().is_some_and(|counts| {
        counts.len() == life_count
            && counts
                .iter()
                .all(|life| life["decisions"].as_u64().is_some_and(|n| n > 0))
    });
    store.close().await;
    let (attempts, failed) = measurements.snapshot();
    let final_storage = storage_bytes(&root)?;
    storage_peak = storage_peak.max(final_storage);
    let queue = distribution(attempts.iter().map(|a| a.queue_ms))?;
    let generation = distribution(
        attempts
            .iter()
            .filter(|a| a.outcome == "returned")
            .map(|a| a.generation_ms),
    )?;
    let all_attempt_duration = distribution(attempts.iter().map(|a| a.generation_ms))?;
    let recovery_failed = restart["durable_counts_preserved"] == false;
    let foreign = attempts
        .iter()
        .filter(|a| a.foreign_prompt_canary || a.foreign_response_canary)
        .count();
    let mut outcomes = BTreeMap::new();
    for attempt in &attempts {
        *outcomes.entry(&attempt.outcome).or_insert(0_usize) += 1;
    }
    let report = json!({"schema_version":2,"scope":"Actual daemon worker, private disposable stores and wall-clock duration. Literal canaries only; no contact/sharing exercise. Graceful restart is not crash injection. Fixture behavior is scripted, not live agency. Concurrent host workloads are not controlled.","mode":mode,"lives":life_count,"started_unix_ms":started_unix_ms,"binary_sha256":binary_sha256,"model":config.local_worker.as_ref().map(|w|&w.model),"revision":config.local_worker.as_ref().map(|w|&w.revision),"template_version":if mode == "live" { replicant_engine::local_worker::TEMPLATE_VERSION } else { "visible-event-v21" },"requested_seconds":seconds,"observed_seconds":observed_seconds,"stop_reason":stopped_reason,"duration_complete":stopped_reason=="duration_complete" && observed_seconds>=seconds as f64,"full_M6_gate":false,"all_lives_committed_decisions":all_lives_committed_decisions,"configuration":{"temperature":0.0,"seed":0,"context_tokens":config.context_tokens,"max_output_tokens":config.max_output_tokens,"timeout_ms":config.timeout_ms,"life_tokens_per_active_hour":config.life_tokens_per_active_hour,"host_tokens_per_wall_hour":config.host_tokens_per_wall_hour},"queue_wait_ms":queue,"generation_ms":generation,"all_attempt_duration_ms":all_attempt_duration,"attempt_outcomes":outcomes,"foreign_canary_attempts":foreign,"measurement_failed":failed,"sample_count":samples,"rss_sample_failures":rss_failures,"sampled_process_tree_rss_peak_kib":rss_peak,"initial_storage_bytes":initial_storage,"final_storage_bytes":final_storage,"storage_growth_bytes":final_storage.saturating_sub(initial_storage),"storage_peak_bytes":storage_peak,"budget_stop_transitions":budget_transitions,"budget_stopped_life_samples":budget_samples,"work_state_life_samples":work_state_samples,"recovery":restart,"final_counts":final_counts});
    write_new(
        &output.join("report.json"),
        &serde_json::to_string_pretty(&report)?,
    )?;
    checkpoint(
        &output,
        &json!({"status":"finished","report":"report.json","stop_reason":stopped_reason}),
    )?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if failed || foreign > 0 || recovery_failed || stopped_reason != "duration_complete" {
        return Err("operational run failed; inspect private report".into());
    }
    Ok(())
}
