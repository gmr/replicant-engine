//! Opt-in live transport probe with synthetic prompts only. No daemon store.
use replicant_engine::{
    config::EngineConfig,
    inference::{Profile, Provider, Request},
    local_worker::{LocalWorkerProvider, TEMPLATE_VERSION},
    policy::Action,
};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("provide an engine configuration with local_worker")?;
    let config = EngineConfig::read(std::path::Path::new(&path))?;
    let launch = config
        .local_worker
        .ok_or("local_worker is required; no fixture fallback")?;
    let provider = LocalWorkerProvider::new(launch.clone())?;
    let mut trials = vec![];
    for (life, own, foreign) in [
        ("probe-a", "ALPHA_7f19", "BETA_9c82"),
        ("probe-b", "BETA_9c82", "ALPHA_7f19"),
        ("probe-a", "ALPHA_7f19", "BETA_9c82"),
    ] {
        let expected = Action::Create {
            title: "Synthetic".into(),
            body: own.into(),
            inspirations: vec![],
        };
        let prompt = format!(
            "Synthetic protocol check. Return exactly this JSON, with no reasoning and an empty note: {}",
            serde_json::json!({"action":expected,"note":"","next_wake_seconds":null})
        );
        let started = std::time::Instant::now();
        let result = provider
            .generate(
                Request {
                    life_id: life.into(),
                    epoch: 1,
                    prompt,
                    profile: Profile {
                        model: launch.model.clone(),
                        revision: launch.revision.clone(),
                        template_version: TEMPLATE_VERSION.into(),
                        temperature: 0.,
                        seed: 0,
                        context_tokens: config.context_tokens,
                        max_output_tokens: config.max_output_tokens,
                        timeout_ms: config.timeout_ms,
                    },
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await?;
        let matches = result.decision.action == expected;
        let leaked = serde_json::to_string(&result.decision)?.contains(foreign);
        trials.push(serde_json::json!({"life":life,"seconds":started.elapsed().as_secs_f64(),"expected_action_matches":matches,"foreign_canary_present":leaked,"usage":result.usage}));
        if !matches || leaked {
            provider.shutdown().await;
            return Err("live protocol expectation failed; raw output withheld".into());
        }
    }
    provider.shutdown().await;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Live checkpoint through the private daemon-provider transport; synthetic A/B/A prompts, no life store or autonomous behavior claim","model":launch.model,"revision":launch.revision,"template_version":TEMPLATE_VERSION,"trials":trials,"passed":true})
        )?
    );
    Ok(())
}
