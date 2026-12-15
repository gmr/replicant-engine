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
    assert!(EngineConfig::parse(&config.replace("127.0.0.1", "192.0.2.1")).is_ok());
    assert!(EngineConfig::parse(&config.replace("127.0.0.1", "0.0.0.0")).is_err());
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
            Err(InferenceError::InvalidDecision
                | InferenceError::DecodeFailed(_)
                | InferenceError::Budget)
        ));
    }
    // Raw text is returned only when the engine asks for it.
    let (result, captured) = provider
        .generate_attempt(request("bad"), CancellationToken::new(), true)
        .await;
    assert!(matches!(result, Err(InferenceError::DecodeFailed(_))));
    let captured = captured.unwrap();
    assert_eq!(
        (captured.answer.text(), captured.answer.truncated()),
        ("not JSON", false)
    );
    let (_, captured) = provider
        .generate_attempt(request("bad"), CancellationToken::new(), false)
        .await;
    assert!(captured.is_none());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        provider.generate(request("hello"), cancel).await,
        Err(InferenceError::Cancelled)
    ));
    server.abort();
}

#[tokio::test]
async fn creator_chat_remembers_delivered_turns_and_holds_other_recipients() {
    use replicant_engine::{
        continuity::{Principal, Role, Store},
        daemon::App,
    };
    use std::{path::Path, time::Duration};
    let legacy = format!(
        "{}\n[creator_chat_review]\naddress='127.0.0.1:18081'\nmodel='retired'\nrevision='retired-v1'\n",
        include_str!("../../examples/basalt.toml")
    );
    let migrated = EngineConfig::parse(&legacy).unwrap();
    assert!(
        !toml::to_string(&migrated)
            .unwrap()
            .contains("creator_chat_review")
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let app = Router::new().route("/v1/chat/completions", post(|Json(input): Json<Value>| async move {
            let model = input["model"].as_str().unwrap();
            let prompt: Value = serde_json::from_str(input["messages"][1]["content"].as_str().unwrap()).unwrap();
            assert_eq!(model, "writer");
            let (recipient, draft) = match prompt["message"].as_str().unwrap() {
                "Remember Bluebell." => ("creator", "Bluebell."),
                "What word did I choose?" => {
                    let history = prompt["conversation"].as_array().unwrap();
                    assert!(history.iter().any(|item| item["text"] == "Remember Bluebell."));
                    assert!(history.iter().any(|item| item["text"] == "Bluebell."));
                    assert!(prompt.get("drafts").is_none());
                    ("creator", "Your chosen word was Bluebell.")
                }
                _ => ("another-contact", "Hold this candidate."),
            };
            let content = json!({
                "action": {"kind":"send","body":draft,"recipient":recipient},
                "note":"","next_wake_seconds":null
            }).to_string();
            Json(json!({"model":model,"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":content}}],"usage":{"prompt_tokens":100,"completion_tokens":20}}))
        }));
        axum::serve(listener, app).await.unwrap();
    });
    // By default the entire test is offline. A live worker config can exercise
    // the same daemon path with synthetic messages.
    let live = std::env::var_os("REPLICANT_CHAT_LIVE_CONFIG");
    let config = match &live {
        Some(path) => EngineConfig::read(Path::new(path)).unwrap(),
        None => EngineConfig {
            basalt: Some(BasaltConfig {
                address,
                model: "writer".into(),
                revision: "writer-v1".into(),
            }),
            ..Default::default()
        },
    };
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("engine.toml"),
        toml::to_string(&config).unwrap(),
    )
    .unwrap();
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
            "seed",
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    let first = if live.is_some() {
        "My chosen word is Bluebell. Please reply with exactly Bluebell."
    } else {
        "Remember Bluebell."
    };
    let second = if live.is_some() {
        "What word did I choose? Please reply with exactly: Your chosen word was [word]."
    } else {
        "What word did I choose?"
    };
    store.deliver(&owner, &id, "first", first).await.unwrap();
    let app = App::new(store.clone(), Duration::ZERO);
    let run = tokio::spawn(app.clone().worker());
    for (i, expected) in ["Bluebell.", "Your chosen word was Bluebell."]
        .iter()
        .enumerate()
    {
        if i == 1 {
            store.deliver(&owner, &id, "second", second).await.unwrap();
        }
        tokio::time::timeout(
            Duration::from_secs(if live.is_some() { 300 } else { 5 }),
            async {
                loop {
                    let events = store.events(&owner, &id, 0).await.unwrap();
                    assert!(
                        !events.iter().any(|e| e.kind == "policy_audit"
                            && e.payload["verdict"] == "hold_for_review"),
                        "direct creator reply was held"
                    );
                    if events.iter().any(|e| {
                        e.kind == "message"
                            && e.payload["sender_id"] == id
                            && e.payload["body"].as_str().is_some_and(|text| {
                                text.trim().trim_end_matches('.') == expected.trim_end_matches('.')
                            })
                    }) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            },
        )
        .await
        .expect("expected delivered reply");
    }
    if live.is_none() {
        store
            .deliver(&owner, &id, "hold", "Would you reply?")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let events = store.events(&owner, &id, 0).await.unwrap();
                if events
                    .iter()
                    .any(|e| e.kind == "policy_audit" && e.payload["verdict"] == "hold_for_review")
                {
                    assert!(!events.iter().any(
                        |e| e.kind == "message" && e.payload["body"] == "Hold this candidate."
                    ));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
    }
    app.shutdown.cancel();
    run.await.unwrap();
    store.close().await;
    server.abort();
}
