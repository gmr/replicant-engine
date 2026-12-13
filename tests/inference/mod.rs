use replicant_engine::inference::*;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn request(life: &str) -> Request {
    Request {
        life_id: life.into(),
        epoch: 42,
        prompt: "choose".into(),
        profile: Profile {
            model: "scripted".into(),
            revision: "v1".into(),
            template_version: "v1".into(),
            temperature: 0.0,
            seed: 0,
            context_tokens: 1024,
            max_output_tokens: 256,
            timeout_ms: 1000,
        },
    }
}
fn script(life: &str, output: &str, delay: Duration) -> Script {
    Script {
        life_id: life.into(),
        prompt: "choose".into(),
        output: output.into(),
        delay,
    }
}
const VALID: &str = r#"{"action":{"kind":"wait"},"note":"wait","next_wake_seconds":null}"#;

#[tokio::test]
async fn alternating_lives_have_explicit_request_scope_and_usage() {
    let provider = ScriptedProvider::new([
        script("a", VALID, Duration::ZERO),
        script("b", VALID, Duration::ZERO),
    ]);
    assert!(!provider.capabilities().images);
    assert!(!provider.capabilities().separate_reasoning);
    for life in ["a", "b"] {
        let result = provider
            .generate(request(life), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.life_id, life);
        assert_eq!(result.epoch, 42);
        assert_eq!(
            result.usage,
            Usage {
                input_tokens: 6,
                output_tokens: VALID.len()
            }
        );
    }
}

#[tokio::test]
async fn wrong_scope_does_not_consume_script() {
    let provider = ScriptedProvider::new([script("a", VALID, Duration::ZERO)]);
    assert!(matches!(
        provider
            .generate(request("b"), CancellationToken::new())
            .await,
        Err(InferenceError::ScriptMismatch)
    ));
    assert!(
        provider
            .generate(request("a"), CancellationToken::new())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn cancellation_and_deadlines_withhold_late_results() {
    let provider = ScriptedProvider::new([script("a", VALID, Duration::from_secs(10))]);
    let token = CancellationToken::new();
    let cancel = token.clone();
    let generation = provider.generate(request("a"), token);
    let (result, _) = tokio::join!(generation, async move {
        tokio::task::yield_now().await;
        cancel.cancel();
    });
    assert!(matches!(result, Err(InferenceError::Cancelled)));
    let provider = ScriptedProvider::new([script("a", VALID, Duration::from_secs(10))]);
    let mut req = request("a");
    req.profile.timeout_ms = 1;
    assert!(matches!(
        provider.generate(req, CancellationToken::new()).await,
        Err(InferenceError::Timeout)
    ));
}

#[tokio::test]
async fn malformed_output_and_budget_excess_are_not_returned() {
    let provider = ScriptedProvider::new([script("a", "private canary malformed", Duration::ZERO)]);
    let error = provider
        .generate(request("a"), CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert_eq!(error, InferenceError::InvalidDecision);
    assert!(!error.to_string().contains("canary"));
    let provider = ScriptedProvider::new([script("a", VALID, Duration::ZERO)]);
    let mut req = request("a");
    req.prompt = "x".repeat(1024);
    assert!(matches!(
        provider.generate(req, CancellationToken::new()).await,
        Err(InferenceError::Budget)
    ));
    let mut req = request("a");
    req.profile.max_output_tokens = 1;
    assert!(matches!(
        provider.generate(req, CancellationToken::new()).await,
        Err(InferenceError::Budget)
    ));
}

#[tokio::test]
async fn reasoning_framing_and_truncated_decisions_are_withheld() {
    // The M0 boundary accepts plain decisions only. It must not guess where
    // private reasoning ends or recover a decision from an ambiguous stream.
    let outputs = [
        format!("<think>synthetic private canary</think>{VALID}"),
        format!("<think>synthetic private canary{VALID}"),
        format!("</think>{VALID}"),
        format!("{VALID}<think>synthetic private canary"),
        VALID[..VALID.len() - 1].to_string(),
        format!("```json\n{VALID}\n```"),
    ];
    for output in outputs {
        let provider = ScriptedProvider::new([script("a", &output, Duration::ZERO)]);
        let error = provider
            .generate(request("a"), CancellationToken::new())
            .await
            .err()
            .expect("ambiguous output must not produce a decision");
        assert_eq!(error, InferenceError::InvalidDecision);
        assert!(!error.to_string().contains("canary"));
    }
}
