use axum::{Json, Router, routing::post};
use replicant_engine::{
    basalt::{Basalt, BasaltConfig, TEMPLATE_VERSION},
    config::EngineConfig,
    inference::*,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
fn request(prompt: &str) -> Request {
    Request {
        life_id: "local-life".into(),
        epoch: 42,
        prompt: prompt.into(),
        profile: Profile {
            model: "test".into(),
            revision: "pinned".into(),
            template_version: TEMPLATE_VERSION.into(),
            temperature: 0.0,
            seed: 0,
            context_tokens: 8192,
            max_output_tokens: 256,
            timeout_ms: 2000,
        },
    }
}
#[test]
fn basalt_is_explicit_and_exclusive() {
    let config = include_str!("../../examples/basalt.toml");
    assert!(EngineConfig::parse(config).is_ok());
    assert!(EngineConfig::parse(&config.replace("127.0.0.1", "192.0.2.1")).is_err());
    assert!(EngineConfig::parse(&format!("{config}\n[local_worker]\nexecutable='/bin/false'\narguments=[]\nmodel='m'\nrevision='r'")).is_err());
}
#[tokio::test]
async fn completions_bind_local_scope_and_reject_invalid_results() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = Basalt::new(BasaltConfig {
        address: listener.local_addr().unwrap(),
        model: "test".into(),
        revision: "pinned".into(),
    })
    .unwrap();
    let app=Router::new().route("/v1/chat/completions",post(|Json(input):Json<Value>|async move{
        assert_eq!(input["model"],"test");
        assert_eq!(input["messages"].as_array().unwrap().len(),2);
        assert!(!input.to_string().contains("local-life"));
        let mut reply=json!({"model":"test","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":json!({"action":{"kind":"wait"},"note":"","next_wake_seconds":null}).to_string()}}],"usage":{"prompt_tokens":100,"completion_tokens":20}});
        match input["messages"][1]["content"].as_str().unwrap(){
            "wrong"=>reply["model"]=json!("other"),
            "truncated"=>reply["choices"][0]["finish_reason"]=json!("length"),
            "private"=>reply["choices"][0]["message"]["reasoning_content"]=json!("private"),
            "budget"=>reply["usage"]["completion_tokens"]=json!(257),
            "bad"=>reply["choices"][0]["message"]["content"]=json!("not JSON"),
            "big"=>reply["padding"]=json!("x".repeat(70000)),
            _=>{}
        }
        Json(reply)
    }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let result = provider
        .generate(request("hello"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        (
            result.life_id.as_str(),
            result.epoch,
            result.usage.input_tokens
        ),
        ("local-life", 42, 100)
    );
    for prompt in ["wrong", "truncated", "private", "budget", "bad", "big"] {
        assert!(matches!(
            provider
                .generate(request(prompt), CancellationToken::new())
                .await,
            Err(InferenceError::InvalidDecision | InferenceError::Budget)
        ));
    }
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        provider.generate(request("hello"), cancel).await,
        Err(InferenceError::Cancelled)
    ));
    server.abort();
}
