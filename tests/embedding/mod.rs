use replicant_engine::{
    embedding::{
        EmbeddingConfig, EmbeddingRequest, Encoder, LocalEmbeddingProvider, Mode, validate_vectors,
    },
    inference::InferenceError,
};
use tokio_util::sync::CancellationToken;
const SCRIPT: &str = r#"
import json,sys,time
mode=sys.argv[1]
for line in sys.stdin:
 r=json.loads(line)
 if mode=='wait':time.sleep(60)
 out={k:r[k] for k in ['protocol','request_id','life_id','generation','encoder_id','revision','mode','mode_version']}
 out.update(dimension=3,vectors=[[1.,0.,0.] for t in r['texts']],token_counts=[8 for t in r['texts']])
 if mode in ['life_id','generation','revision','mode','mode_version']:out[mode]='foreign'
 if mode=='dimension':out['dimension']=4
 if mode=='count':out['vectors']=[]
 if mode=='norm':out['vectors'][0]=[2.,0.,0.]
 if mode=='zero':out['vectors'][0]=[0.,0.,0.]
 if mode=='usage':out['token_counts'][0]=1025
 if mode=='extra':out['raw_text']='PRIVATE_CANARY'
 if mode=='oversize':print('x'*1048577,flush=True);continue
 print(json.dumps(out),flush=True)
"#;
fn setup(mode: &str) -> (tempfile::TempDir, LocalEmbeddingProvider) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("worker.py");
    std::fs::write(&script, SCRIPT).unwrap();
    let p = LocalEmbeddingProvider::new(EmbeddingConfig {
        executable: "/usr/bin/python3".into(),
        arguments: vec!["-u".into(), script.to_string_lossy().into(), mode.into()],
        encoder_id: "test-encoder".into(),
        revision: "test-v1".into(),
        dimension: 3,
        timeout_ms: 1000,
    })
    .unwrap();
    (dir, p)
}
fn request(life: &str, mode: Mode) -> EmbeddingRequest {
    EmbeddingRequest {
        life_id: life.into(),
        generation: "generation-1".into(),
        mode,
        texts: vec!["Synthetic text".into()],
    }
}
#[tokio::test]
async fn embedding_transport_binds_scope_generation_profile_modes_and_vectors() {
    let (_dir, p) = setup("ok");
    for life in ["a", "b", "a"] {
        for mode in [Mode::Document, Mode::Query] {
            let vectors = p
                .embed(request(life, mode), CancellationToken::new())
                .await
                .unwrap();
            assert_eq!(vectors, vec![vec![1., 0., 0.]]);
        }
    }
    p.shutdown().await;
    for mode in [
        "life_id",
        "generation",
        "revision",
        "mode",
        "mode_version",
        "dimension",
        "count",
        "norm",
        "zero",
        "usage",
        "extra",
        "oversize",
    ] {
        let (_dir, p) = setup(mode);
        let err = p
            .embed(request("a", Mode::Document), CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(err, InferenceError::InvalidDecision, "{mode}");
        assert!(!err.to_string().contains("PRIVATE"));
        p.shutdown().await;
    }
}
#[tokio::test]
async fn embedding_bounds_cancellation_and_deadline_are_enforced() {
    let (_dir, p) = setup("wait");
    let mut r = request("a", Mode::Query);
    r.texts = vec!["x".repeat(2049)];
    assert_eq!(
        p.embed(r, CancellationToken::new()).await.unwrap_err(),
        InferenceError::InvalidRequest
    );
    let mut r = request("a", Mode::Document);
    r.texts = vec!["x".into(); 17];
    assert_eq!(
        p.embed(r, CancellationToken::new()).await.unwrap_err(),
        InferenceError::InvalidRequest
    );
    let c = CancellationToken::new();
    c.cancel();
    assert_eq!(
        p.embed(request("a", Mode::Query), c).await.unwrap_err(),
        InferenceError::Cancelled
    );
    assert_eq!(
        p.embed(request("a", Mode::Document), CancellationToken::new())
            .await
            .unwrap_err(),
        InferenceError::Timeout
    );
    p.shutdown().await;
}
#[test]
fn vector_validation_rejects_nonfinite_wrong_shape_and_zero_norm() {
    for vectors in [
        vec![],
        vec![vec![1.]],
        vec![vec![0., 0.]],
        vec![vec![f32::NAN, 0.]],
        vec![vec![f32::INFINITY, 0.]],
    ] {
        assert!(validate_vectors(&vectors, 1, 2).is_err());
    }
    assert!(validate_vectors(&[vec![0.6, 0.8]], 1, 2).is_ok());
}
