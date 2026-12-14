use replicant_engine::{
    clock::TestClock,
    continuity::{Error, Principal, Role, Store},
    embedding::{EmbeddingRequest, Encoder, EncoderProfile},
    inference::{InferenceError, Provider},
    reading_demo::{ReadingProvider, story},
};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
struct Fixture {
    entered: Option<Arc<Notify>>,
    release: Option<Arc<Notify>>,
    fail: bool,
}
impl Fixture {
    fn good() -> Self {
        Self {
            entered: None,
            release: None,
            fail: false,
        }
    }
}
impl Encoder for Fixture {
    fn profile(&self) -> EncoderProfile {
        EncoderProfile {
            encoder_id: "fixture".into(),
            revision: "v1".into(),
            dimension: 3,
            mode_version: "test-v1".into(),
        }
    }
    async fn embed(
        &self,
        request: EmbeddingRequest,
        _: CancellationToken,
    ) -> Result<Vec<Vec<f32>>, InferenceError> {
        if let Some(n) = &self.entered {
            n.notify_one();
        }
        if let Some(n) = &self.release {
            n.notified().await;
        }
        if self.fail {
            return Err(InferenceError::InvalidDecision);
        }
        Ok(request.texts.iter().map(|_| vec![1., 0., 0.]).collect())
    }
}
fn owner() -> Principal {
    Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    }
}
async fn life(store: &Store, key: &str, read: bool) -> String {
    let id = store
        .create(
            &owner(),
            key,
            include_str!("../../examples/mara.toml"),
            "UTC",
        )
        .await
        .unwrap()
        .id;
    if read {
        store
            .grant_work(&owner(), &id, "grant", &story())
            .await
            .unwrap();
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(job.life_id, id);
        let result = ReadingProvider {
            delay: Duration::ZERO,
        }
        .generate(
            store.inference_request(&job).await.unwrap(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        store.finish_response(&job, result).await.unwrap();
    }
    id
}
#[tokio::test]
async fn semantic_generation_reopens_and_never_restores_revoked_or_foreign_memories() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    let encoder = Fixture::good();
    let before = store.events(&owner(), &id, 0).await.unwrap();
    let built = store
        .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
        .await
        .unwrap();
    assert!(built["private_passages"].as_u64().unwrap() > 0);
    assert!(built["imported_passages"].as_u64().unwrap() > 0);
    let result = store
        .search_semantic_memories(
            &owner(),
            &id,
            "unmatched paraphrase",
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result["semantic_available"], true);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(store.events(&owner(), &id, 0).await.unwrap()).unwrap()
    );
    let other = life(&store, "b", false).await;
    store
        .rebuild_semantic_index(&owner(), &other, &encoder, CancellationToken::new())
        .await
        .unwrap();
    let empty = store
        .search_semantic_memories(
            &owner(),
            &other,
            "unmatched paraphrase",
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(empty["items"].as_array().unwrap().is_empty());
    let mut wrong = owner();
    wrong.life_scope = other.clone();
    assert!(matches!(
        store
            .search_semantic_memories(&wrong, &id, "canary", &encoder, CancellationToken::new())
            .await,
        Err(Error::Denied)
    ));
    store.close().await;
    drop(store);
    let store = Store::with_clock(dir.path(), Arc::new(clock))
        .await
        .unwrap();
    assert_eq!(
        store
            .search_semantic_memories(
                &owner(),
                &id,
                "unmatched paraphrase",
                &encoder,
                CancellationToken::new()
            )
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    let revoked = store
        .search_semantic_memories(
            &owner(),
            &id,
            "unmatched paraphrase",
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(revoked["items"].as_array().unwrap().is_empty());
    store
        .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
        .await
        .unwrap();
    store.close().await;
}
#[tokio::test]
async fn pause_and_revocation_fence_an_inflight_reindex_without_waiting_for_encoder() {
    for action in ["pause", "revoke"] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
            .await
            .unwrap();
        let id = life(&store, "a", true).await;
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let encoder = Fixture {
            entered: Some(entered.clone()),
            release: Some(release.clone()),
            fail: false,
        };
        let task = {
            let store = store.clone();
            let id = id.clone();
            tokio::spawn(async move {
                store
                    .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
                    .await
            })
        };
        entered.notified().await;
        tokio::time::timeout(Duration::from_secs(2), async {
            if action == "pause" {
                store
                    .transition(&owner(), &id, "pause", "paused")
                    .await
                    .unwrap();
            } else {
                store
                    .revoke_work(&owner(), &id, "revoke", &story().work_id)
                    .await
                    .unwrap();
            }
        })
        .await
        .unwrap();
        // Two partitions; release each batch without relying on task timing.
        release.notify_one();
        entered.notified().await;
        release.notify_one();
        assert!(matches!(task.await.unwrap(), Err(Error::Stale)));
        let path = dir.path().join("lives").join(&id).join("semantic");
        assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
        store.close().await;
    }
}
#[tokio::test]
async fn unavailable_index_or_encoder_falls_back_and_cancelled_search_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    let encoder = Fixture::good();
    let result = store
        .search_semantic_memories(
            &owner(),
            &id,
            &story().title,
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result["semantic_available"], false);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    store
        .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
        .await
        .unwrap();
    let fail = Fixture {
        fail: true,
        ..Fixture::good()
    };
    assert_eq!(
        store
            .search_semantic_memories(
                &owner(),
                &id,
                &story().title,
                &fail,
                CancellationToken::new()
            )
            .await
            .unwrap()["semantic_available"],
        false
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        store
            .search_semantic_memories(&owner(), &id, "query", &encoder, cancel)
            .await,
        Err(Error::Stale)
    ));
    clock.advance(Duration::from_secs(365 * 86400));
    let faded = store
        .search_semantic_memories(
            &owner(),
            &id,
            "unmatched paraphrase",
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(faded["items"].as_array().unwrap().is_empty());
    store.close().await;
}

#[tokio::test]
async fn configured_daemon_indexes_and_serves_semantic_search_without_model_weights() {
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use replicant_engine::{
        config::EngineConfig,
        daemon::{App, router},
        embedding::EmbeddingConfig,
    };
    use tower::ServiceExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("embedding.py");
    std::fs::write(&script, r#"
import json,sys
for line in sys.stdin:
 r=json.loads(line)
 out={k:r[k] for k in ['protocol','request_id','life_id','generation','encoder_id','revision','mode','mode_version']}
 out.update(dimension=3,vectors=[[1.,0.,0.] for t in r['texts']],token_counts=[8 for t in r['texts']])
 print(json.dumps(out),flush=True)
"#).unwrap();
    let root = dir.path().join("store");
    std::fs::create_dir(&root).unwrap();
    let config = EngineConfig {
        embedding: Some(EmbeddingConfig {
            executable: "/usr/bin/python3".into(),
            arguments: vec!["-u".into(), script.to_string_lossy().into()],
            encoder_id: "fixture".into(),
            revision: "v1".into(),
            dimension: 3,
            timeout_ms: 5000,
        }),
        ..EngineConfig::default()
    };
    std::fs::write(root.join("engine.toml"), toml::to_string(&config).unwrap()).unwrap();
    let store = Store::with_clock(&root, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    let token = store.issue_credential(&owner()).await.unwrap();
    let app = App::new(store.clone(), Duration::ZERO);
    let worker = tokio::spawn(app.clone().worker());
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let path = root.join("lives").join(&id).join("semantic");
            if std::fs::read_dir(path).is_ok_and(|r| {
                r.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "grafeo"))
                    .count()
                    == 2
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // Wait for publication, not merely the presence of the staged pair.
    let db = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        root.join("lives").join(&id).join("life.sqlite").display()
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM semantic_generation")
                .fetch_one(&db)
                .await
                .unwrap()
                == 1
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    db.close().await;
    let response = router(app.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/v1/replicants/{id}/search"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"query":"unmatched paraphrase"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["retrieval"], "hybrid_rrf");
    assert_eq!(body["semantic_available"], true);
    assert!(!body["items"].as_array().unwrap().is_empty());
    app.shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap();
    store.close().await;
}

#[tokio::test]
async fn revocation_during_query_rejects_result_and_new_generations_collect_old_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    for _ in 0..3 {
        store
            .rebuild_semantic_index(&owner(), &id, &Fixture::good(), CancellationToken::new())
            .await
            .unwrap();
    }
    assert_eq!(
        std::fs::read_dir(dir.path().join("lives").join(&id).join("semantic"))
            .unwrap()
            .count(),
        2
    );
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let encoder = Fixture {
        entered: Some(entered.clone()),
        release: Some(release.clone()),
        fail: false,
    };
    let task = {
        let store = store.clone();
        let id = id.clone();
        tokio::spawn(async move {
            store
                .search_semantic_memories(
                    &owner(),
                    &id,
                    "query",
                    &encoder,
                    CancellationToken::new(),
                )
                .await
        })
    };
    entered.notified().await;
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    release.notify_one();
    assert!(matches!(task.await.unwrap(), Err(Error::Stale)));
    store.close().await;
}

#[tokio::test]
async fn prompt_recall_records_ids_without_strength_or_private_reasoning() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    store
        .rebuild_semantic_index(&owner(), &id, &Fixture::good(), CancellationToken::new())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let request = store
        .inference_request_with_encoder(&job, &Fixture::good(), CancellationToken::new())
        .await
        .unwrap();
    let prompt: serde_json::Value = serde_json::from_str(&request.prompt).unwrap();
    assert_eq!(prompt["reading"]["retrieval"], "hybrid_rrf");
    assert_eq!(prompt["reading"]["memories"].as_array().unwrap().len(), 1);
    assert!(prompt["reading"]["memories"][0].get("strength").is_none());
    assert!(!request.prompt.contains("PRIVATE_PROVIDER_NOTE"));
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&id)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    let raw: String =
        sqlx::query_scalar("SELECT provenance FROM recall_contexts WHERE reservation_id=?")
            .bind(&job.reservation_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let provenance: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        provenance["memory_ids"][0],
        prompt["reading"]["memories"][0]["memory_id"]
    );
    assert_eq!(provenance["reason"], "hybrid_rrf");
    assert_eq!(
        provenance["passage_ids"][0],
        prompt["reading"]["memories"][0]["excerpts"][0]["passage_id"]
    );
    assert!(
        prompt["reading"]["memories"][0]["excerpts"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&story().body)
    );
    assert!(!raw.contains(&story().body));
    // Retries of assembly replace the same reservation's provenance.
    store
        .inference_request_with_encoder(&job, &Fixture::good(), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM recall_contexts")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    pool.close().await;
    store.close().await;
}

#[tokio::test]
async fn source_fading_during_query_is_rechecked_before_prompt_assembly() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    store
        .rebuild_semantic_index(&owner(), &id, &Fixture::good(), CancellationToken::new())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let encoder = Fixture {
        entered: Some(entered.clone()),
        release: Some(release.clone()),
        fail: false,
    };
    let task = {
        let store = store.clone();
        tokio::spawn(async move {
            store
                .inference_request_with_encoder(&job, &encoder, CancellationToken::new())
                .await
        })
    };
    entered.notified().await;
    clock.advance(Duration::from_secs(365 * 86400));
    release.notify_one();
    let request = task.await.unwrap().unwrap();
    let prompt: serde_json::Value = serde_json::from_str(&request.prompt).unwrap();
    assert!(prompt["reading"]["memories"].as_array().unwrap().is_empty());
    assert!(prompt["reading"]["read_result"].is_null());
    assert!(!request.prompt.contains(&story().body));
    store.close().await;
}

#[tokio::test]
async fn prompt_assembly_rejects_pause_while_encoder_is_unresponsive() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    store
        .rebuild_semantic_index(&owner(), &id, &Fixture::good(), CancellationToken::new())
        .await
        .unwrap();
    let job = store.claim().await.unwrap().unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let encoder = Fixture {
        entered: Some(entered.clone()),
        release: Some(release.clone()),
        fail: false,
    };
    let task = {
        let store = store.clone();
        tokio::spawn(async move {
            store
                .inference_request_with_encoder(&job, &encoder, CancellationToken::new())
                .await
        })
    };
    entered.notified().await;
    tokio::time::timeout(
        Duration::from_secs(2),
        store.transition(&owner(), &id, "pause", "paused"),
    )
    .await
    .unwrap()
    .unwrap();
    release.notify_one();
    assert!(matches!(task.await.unwrap(), Err(Error::Stale)));
    store.close().await;
}

#[tokio::test]
async fn two_life_near_decoys_never_cross_search_or_prompt_boundaries() {
    use replicant_engine::{
        inference::{Response, Usage},
        policy::Action,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
        .await
        .unwrap();
    let mut lives = Vec::new();
    for (key, canary) in [
        ("a", "ALPHA_PRIVATE_LANTERN"),
        ("b", "BETA_PRIVATE_LANTERN"),
    ] {
        let id = life(&store, key, false).await;
        let mut work = story();
        work.body =
            format!("The traveler remembered the lamp. Its private inscription was {canary}.");
        store
            .grant_work(&owner(), &id, "grant", &work)
            .await
            .unwrap();
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(job.life_id, id);
        let decision=serde_json::from_value(serde_json::json!({"action":Action::Read {work_id:work.work_id.clone(),revision:work.revision()},"note":"PRIVATE_REASONING_CANARY","next_wake_seconds":null})).unwrap();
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
        store
            .rebuild_semantic_index(&owner(), &id, &Fixture::good(), CancellationToken::new())
            .await
            .unwrap();
        store
            .transition(&owner(), &id, "pause", "paused")
            .await
            .unwrap();
        lives.push((id, canary));
    }
    for (id, _) in &lives {
        store.rebuild_graph(&owner(), id).await.unwrap();
    }
    for index in 0..2 {
        let (id, own) = &lives[index];
        let foreign = lives[1 - index].1;
        store
            .transition(&owner(), id, "resume", "running")
            .await
            .unwrap();
        for query in ["Which lettering was carved on the light?", *own, foreign] {
            let mut options = replicant_engine::continuity::SearchOptions::new(query);
            options.evidence_hops = 2;
            let result = store
                .search_memories_with_options(
                    &owner(),
                    id,
                    &options,
                    &Fixture::good(),
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(result["graph_available"], true);
            let text = result.to_string();
            assert!(text.contains(own));
            assert!(!text.contains(foreign));
        }
        for (query, expected) in [(*own, true), (foreign, false)] {
            let options = replicant_engine::continuity::SearchOptions::new(query);
            let result = store
                .search_lexical_memories(&owner(), id, &options)
                .await
                .unwrap();
            assert_eq!(!result["items"].as_array().unwrap().is_empty(), expected);
            assert!(!result.to_string().contains(foreign));
        }
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(&job.life_id, id);
        let request = store
            .inference_request_with_encoder(&job, &Fixture::good(), CancellationToken::new())
            .await
            .unwrap();
        let prompt: serde_json::Value = serde_json::from_str(&request.prompt).unwrap();
        let recalled = prompt["reading"]["memories"].to_string();
        assert!(recalled.contains(own));
        assert!(!recalled.contains(foreign));
        assert!(!request.prompt.contains("PRIVATE_REASONING_CANARY"));
        assert!(!request.prompt.contains(foreign));
        store
            .transition(&owner(), id, "pause-again", "paused")
            .await
            .unwrap();
    }
    let graph_path = |id: &str| {
        dir.path()
            .join("lives")
            .join(id)
            .join("graph/projection.grafeo")
    };
    std::fs::copy(graph_path(&lives[1].0), graph_path(&lives[0].0)).unwrap();
    let mut options = replicant_engine::continuity::SearchOptions::new(
        "Which lettering was carved on the light?",
    );
    options.evidence_hops = 2;
    let result = store
        .search_memories_with_options(
            &owner(),
            &lives[0].0,
            &options,
            &Fixture::good(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result["graph_available"], false);
    assert!(!result.to_string().contains(lives[1].1));
    store.close().await;
}

#[tokio::test]
async fn search_filters_and_two_hop_evidence_work_without_an_encoder_and_recheck_revocation() {
    use replicant_engine::{
        continuity::{RecallKind, SearchOptions},
        inference::{Response, Usage},
        policy::Action,
    };
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let store = Store::with_clock(dir.path(), Arc::new(clock.clone()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    let memory = store.inspect_memories(&owner(), &id, None).await.unwrap();
    let encounter = memory["items"][0]["encounter_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for action in [
        Action::Opinion {
            work_id: story().work_id,
            revision: story().revision(),
            encounter_id: encounter.clone(),
            assessment: "The ending feels luminous.".into(),
        },
        Action::Reflect {
            evidence_ids: vec![encounter],
            body: "A conflicting interpretation emphasizes abandonment.".into(),
        },
    ] {
        clock.advance(Duration::from_secs(1));
        let job = store.claim().await.unwrap().unwrap();
        let decision = serde_json::from_value(
            serde_json::json!({"action":action,"note":"","next_wake_seconds":1}),
        )
        .unwrap();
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
    store.project_graphs().await.unwrap();
    let mut options = SearchOptions::new("luminous");
    let direct = store
        .search_lexical_memories(&owner(), &id, &options)
        .await
        .unwrap();
    assert_eq!(direct["items"].as_array().unwrap().len(), 1);
    options.evidence_hops = 1;
    assert_eq!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    options.evidence_hops = 2;
    let expanded = store
        .search_lexical_memories(&owner(), &id, &options)
        .await
        .unwrap();
    assert_eq!(expanded["graph_available"], true);
    assert_eq!(expanded["items"].as_array().unwrap().len(), 2);
    assert_eq!(expanded["items"][1]["origin"], "reflection");
    assert_eq!(expanded["items"][1]["retrieval_reason"], "graph_evidence");
    assert!(
        expanded["items"][1]["graph_node"]
            .as_str()
            .unwrap()
            .starts_with("reflection:")
    );
    options.limit = 1;
    assert_eq!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    options.limit = 10;
    options.kinds = vec![RecallKind::Opinion];
    assert_eq!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    options.kinds.clear();
    options.after_active_ms = Some(1001);
    assert!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    options.after_active_ms = Some(1000);
    options.before_active_ms = Some(1000);
    assert_eq!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    options.after_active_ms = None;
    options.before_active_ms = None;
    store
        .revoke_work(&owner(), &id, "revoke", &story().work_id)
        .await
        .unwrap();
    // The old graph still contains all links; current SQL eligibility wins.
    assert!(
        store
            .search_lexical_memories(&owner(), &id, &options)
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    store.close().await;
}

#[tokio::test]
async fn search_rejects_unbounded_controls_and_forged_filters() {
    use replicant_engine::continuity::SearchOptions;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    let id = life(&store, "a", false).await;
    for input in [
        r#"{"query":"x","limit":0}"#,
        r#"{"query":"x","limit":51}"#,
        r#"{"query":"x","evidence_hops":3}"#,
        r#"{"query":"x","after_active_ms":-1}"#,
        r#"{"query":"x","after_active_ms":2,"before_active_ms":1}"#,
    ] {
        let options: SearchOptions = serde_json::from_str(input).unwrap();
        assert!(matches!(
            store.search_lexical_memories(&owner(), &id, &options).await,
            Err(Error::Invalid)
        ));
    }
    for input in [
        r#"{"query":"x","kinds":["dream"]}"#,
        r#"{"query":"x","life_scope":"foreign"}"#,
        r#"{"query":"x","cursor":"stale"}"#,
    ] {
        assert!(serde_json::from_str::<SearchOptions>(input).is_err());
    }
    store.close().await;
}

#[tokio::test]
async fn backup_restore_requires_regrant_and_fresh_index_even_with_old_snapshots_present() {
    use replicant_engine::continuity::{create_backup_key, restore_backup};
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let restored_root = temp.path().join("restored");
    let store = Store::with_clock(&source, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let id = life(&store, "a", true).await;
    let encoder = Fixture::good();
    store
        .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
        .await
        .unwrap();
    store
        .transition(&owner(), &id, "pause", "paused")
        .await
        .unwrap();
    let archive = temp.path().join("backup.rebackup");
    let key = temp.path().join("backup.key");
    create_backup_key(&key).unwrap();
    store
        .backup_life(&owner(), &id, &archive, &key)
        .await
        .unwrap();
    store.close().await;
    drop(store);
    restore_backup(
        &archive,
        &key,
        &source.join("reasoning.key"),
        &restored_root,
    )
    .await
    .unwrap();
    // Even mistakenly retained index files cannot restore revoked authority.
    let old_indexes = source.join("lives").join(&id).join("semantic");
    let restored_indexes = restored_root.join("lives").join(&id).join("semantic");
    std::fs::create_dir_all(&restored_indexes).unwrap();
    for entry in std::fs::read_dir(old_indexes).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), restored_indexes.join(entry.file_name())).unwrap();
    }
    let restored = Store::with_clock(&restored_root, Arc::new(TestClock::default()))
        .await
        .unwrap();
    let before = restored.get(&owner(), &id).await.unwrap().sequence;
    let hidden = restored
        .search_semantic_memories(&owner(), &id, "lantern", &encoder, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(hidden["semantic_available"], false);
    assert!(hidden["items"].as_array().unwrap().is_empty());
    assert_eq!(restored.get(&owner(), &id).await.unwrap().sequence, before);
    assert!(restored.claim().await.unwrap().is_none());
    restored
        .grant_work(&owner(), &id, "regrant", &story())
        .await
        .unwrap();
    let lexical = restored
        .search_semantic_memories(&owner(), &id, "lantern", &encoder, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(lexical["semantic_available"], false);
    assert!(!lexical["items"].as_array().unwrap().is_empty());
    restored
        .transition(&owner(), &id, "resume", "running")
        .await
        .unwrap();
    restored
        .rebuild_semantic_index(&owner(), &id, &encoder, CancellationToken::new())
        .await
        .unwrap();
    let result = restored
        .search_semantic_memories(
            &owner(),
            &id,
            "unmatched paraphrase",
            &encoder,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result["semantic_available"], true);
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read_dir(&restored_indexes).unwrap().count(), 2);
    restored.close().await;
}
