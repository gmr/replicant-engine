use axum::{
    Json, Router,
    routing::{get, post},
};
use replicant_engine::{
    config::EngineConfig,
    inference::*,
    ollama::{Ollama, OllamaConfig, TEMPLATE_VERSION},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const DIGEST: &str = "a2af6cc3eb7fa8be8504abaf9b04e88f17a119ec3f04a3addf55f92841195f5a";

fn request(prompt: &str) -> Request {
    Request {
        life_id: "local-life".into(),
        epoch: 42,
        prompt: prompt.into(),
        profile: Profile {
            model: "test:8b".into(),
            revision: "a2af6cc3eb7f".into(),
            template_version: TEMPLATE_VERSION.into(),
            temperature: 0.0,
            seed: 0,
            context_tokens: 16384,
            max_output_tokens: 256,
            timeout_ms: 2000,
        },
    }
}

/// A mock server. The user message selects how the reply goes wrong.
async fn serve(thinking: bool) -> (Ollama, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = Ollama::new(OllamaConfig {
        address: listener.local_addr().unwrap(),
        model: "test:8b".into(),
        revision: "a2af6cc3eb7f".into(),
        thinking,
        allow_network: false,
    })
    .unwrap();
    let app = Router::new()
        .route("/api/tags", get(|| async {
            Json(json!({"models":[{"name":"test:8b","model":"test:8b","digest":DIGEST}]}))
        }))
        .route("/api/chat", post(|Json(input): Json<Value>| async move {
            assert_eq!(input["stream"], false);
            assert_eq!(input["format"], "json");
            assert_eq!(input["options"]["num_ctx"], 16384);
            assert_eq!(input["options"]["num_predict"], 256);
            assert!(!input.to_string().contains("local-life"));
            let wait = json!({"action":{"kind":"wait"},"note":"","next_wake_seconds":null}).to_string();
            let mut reply = json!({"model":"test:8b","done":true,"done_reason":"stop",
                "message":{"role":"assistant","content":wait},"prompt_eval_count":100,"eval_count":20});
            if input["think"] == true {
                reply["message"]["thinking"] = json!("PRIVATE_THOUGHT");
            }
            match input["messages"][1]["content"].as_str().unwrap() {
                "wrong" => reply["model"] = json!("other:1b"),
                "length" => {
                    reply["done_reason"] = json!("length");
                    reply["message"]["content"] = json!("{\"action\":");
                }
                "unasked-thinking" => reply["message"]["thinking"] = json!("x"),
                "budget" => reply["eval_count"] = json!(257),
                "bad" => reply["message"]["content"] = json!("not JSON"),
                "cached" => reply.as_object_mut().unwrap().remove("prompt_eval_count").map(|_| ()).unwrap(),
                _ => {}
            }
            Json(reply)
        }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (provider, server)
}

#[test]
fn ollama_is_explicit_loopback_and_exclusive() {
    let config = include_str!("../../examples/ollama.toml");
    assert!(EngineConfig::parse(config).is_ok());
    for bad in [
        config.replace("127.0.0.1", "192.0.2.1"),
        config.replace("0123456789ab", "short"),
        config.replace("0123456789ab", "not-hex-digest"),
        format!("{config}\n[basalt]\naddress='127.0.0.1:1'\nmodel='m'\nrevision='r'"),
        format!(
            "{config}\n[local_worker]\nexecutable='/bin/false'\narguments=[]\nmodel='m'\nrevision='r'"
        ),
    ] {
        assert!(EngineConfig::parse(&bad).is_err(), "{bad}");
    }
    let lan = config
        .replace("127.0.0.1", "192.168.1.20")
        .replace("# allow_network = true", "allow_network = true");
    assert!(EngineConfig::parse(&lan).is_ok());
    let unspecified = lan.replace("192.168.1.20", "0.0.0.0");
    assert!(EngineConfig::parse(&unspecified).is_err());
}

#[tokio::test]
async fn chat_binds_scope_validates_replies_and_captures_on_request() {
    let (provider, server) = serve(false).await;
    provider.verify().await.unwrap();
    let response = provider
        .generate(request("hello"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        (
            response.life_id.as_str(),
            response.epoch,
            response.usage.input_tokens
        ),
        ("local-life", 42, 100)
    );
    // A fully cached prompt reports no prompt tokens; the reply still counts.
    let cached = provider
        .generate(request("cached"), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(cached.usage.input_tokens, 0);
    for (prompt, expected) in [
        ("wrong", InferenceError::InvalidDecision),
        ("unasked-thinking", InferenceError::InvalidDecision),
        ("budget", InferenceError::Budget),
        ("bad", InferenceError::DecodeFailed("not_json".into())),
        (
            "length",
            InferenceError::DecodeFailed("output_limit".into()),
        ),
    ] {
        let error = provider
            .generate(request(prompt), CancellationToken::new())
            .await
            .err();
        assert_eq!(error, Some(expected), "{prompt}");
    }
    // A prompt that cannot fit in the context window is never sent.
    let oversized = request(&"x".repeat(16384));
    assert_eq!(
        provider
            .generate(oversized, CancellationToken::new())
            .await
            .err(),
        Some(InferenceError::Budget)
    );
    // Raw text comes back only when the engine asks for it.
    let (result, captured) = provider
        .generate_attempt(request("length"), CancellationToken::new(), true)
        .await;
    assert!(result.is_err());
    let captured = captured.unwrap();
    assert_eq!(
        (captured.answer.text(), captured.answer.truncated()),
        ("{\"action\":", true)
    );
    let (_, captured) = provider
        .generate_attempt(request("bad"), CancellationToken::new(), false)
        .await;
    assert!(captured.is_none());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        provider.generate(request("hello"), cancel).await.err(),
        Some(InferenceError::Cancelled)
    );
    server.abort();
}

#[tokio::test]
async fn thinking_is_kept_apart_and_digest_is_verified() {
    let (provider, server) = serve(true).await;
    assert!(provider.capabilities().separate_reasoning);
    let (result, _) = provider
        .generate_attempt(request("hello"), CancellationToken::new(), false)
        .await;
    let (response, reasoning) = result.unwrap();
    assert_eq!(reasoning.unwrap().text(), "PRIVATE_THOUGHT");
    assert!(
        !serde_json::to_string(&response.decision)
            .unwrap()
            .contains("PRIVATE")
    );
    server.abort();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = Ollama::new(OllamaConfig {
        address: listener.local_addr().unwrap(),
        model: "test:8b".into(),
        revision: "ffffffffffff".into(),
        thinking: false,
        allow_network: false,
    })
    .unwrap();
    let app = Router::new().route(
        "/api/tags",
        get(|| async { Json(json!({"models":[{"name":"test:8b","digest":DIGEST}]})) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert_eq!(other.verify().await, Err(InferenceError::InvalidRequest));
    server.abort();
}
