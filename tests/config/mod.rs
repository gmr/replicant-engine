use replicant_engine::config::EngineConfig;

#[test]
fn defaults_and_example_match_and_invalid_configuration_fails_closed() {
    assert_eq!(EngineConfig::parse("").unwrap(), EngineConfig::default());
    assert_eq!(
        EngineConfig::parse(include_str!("../../examples/engine.toml")).unwrap(),
        EngineConfig::default()
    );
    for source in [
        "unknown = 1",
        "max_inference_attempts = 0",
        "max_inference_attempts = 11",
        "retry_backoff_ms = 0",
        "retry_backoff_ms = 60001",
        "context_tokens = -1",
        "context_tokens = 0",
        "context_tokens = 1048577",
        "max_output_tokens = 0",
        "max_output_tokens = 32768",
        "timeout_ms = 0",
        "timeout_ms = 300001",
        "max_pending_inputs = 0",
        "max_pending_inputs = 1025",
        "life_tokens_per_active_hour = 32767",
        "host_tokens_per_wall_hour = 1000000001",
        "context_tokens = 'secret invalid value'",
        "[policy]\nallow_all = true",
    ] {
        let error = EngineConfig::parse(source).unwrap_err().to_string();
        assert!(!error.contains("secret invalid value"));
    }
    assert!(EngineConfig::parse(&" ".repeat(65537)).is_err());
    assert_eq!(
        EngineConfig::parse("timeout_ms = 1234").unwrap().timeout_ms,
        1234
    );
}

#[test]
fn local_worker_configuration_is_explicit_bounded_and_never_a_policy_override() {
    for source in [
        "[local_worker]\nexecutable='relative'\narguments=[]\nmodel='m'\nrevision='r'",
        "[local_worker]\nexecutable='/bin/test'\narguments=[]\nmodel=''\nrevision='r'",
        "[local_worker]\nexecutable='/bin/test'\narguments=[]\nmodel='m'\nrevision='r'\nallow_all=true",
    ] {
        assert!(EngineConfig::parse(source).is_err());
    }
    let config = EngineConfig::parse(
        "[local_worker]\nexecutable='/bin/test'\narguments=['--local']\nmodel='m'\nrevision='r'",
    )
    .unwrap();
    assert_eq!(config.local_worker.unwrap().revision, "r");
}

#[test]
fn optional_embedding_config_validates_dimension_timeout_and_identity() {
    let source = "[embedding]\nexecutable='/bin/test'\narguments=[]\nencoder_id='e'\nrevision='r'\ndimension=3\ntimeout_ms=1000";
    assert_eq!(
        EngineConfig::parse(source)
            .unwrap()
            .embedding
            .unwrap()
            .dimension,
        3
    );
    for invalid in [
        source.replace("dimension=3", "dimension=0"),
        source.replace("timeout_ms=1000", "timeout_ms=0"),
        source.replace("encoder_id='e'", "encoder_id=''"),
        source.replace("'/bin/test'", "'relative'"),
    ] {
        assert!(EngineConfig::parse(&invalid).is_err());
    }
}

#[test]
fn web_tool_api_keys_are_readable_but_omitted_from_exports_and_debug() {
    let source = r#"
[brave_search]
allow_persisted_answers = true
api_key = "brave-fixture-secret"

[openai_fetch]
allow_persisted_answers = true
model = "test-model"
api_key = "openai-fixture-secret"
"#;
    let config = EngineConfig::parse(source).unwrap();
    assert!(config.brave_search.as_ref().unwrap().api_key.is_some());
    assert!(config.openai_fetch.as_ref().unwrap().api_key.is_some());
    let exported = toml::to_string(&config).unwrap();
    assert!(exported.contains("test-model"));
    for text in [
        &exported,
        &serde_json::to_string(&config).unwrap(),
        &format!("{config:?}"),
    ] {
        assert!(!text.contains("fixture-secret"));
    }
    let restored = EngineConfig::parse(&exported).unwrap();
    assert!(restored.brave_search.unwrap().api_key.is_none());
    assert!(restored.openai_fetch.unwrap().api_key.is_none());
    assert!(
        EngineConfig::parse(&source.replace("brave-fixture-secret", "invalid whitespace")).is_err()
    );
}
