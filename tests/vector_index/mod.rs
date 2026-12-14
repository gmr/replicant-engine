use replicant_engine::{
    embedding::EncoderProfile,
    vector_index::{CHUNKER, ContentKind, IndexError, IndexScope, Partition, VectorIndex, chunk},
};
use std::{collections::BTreeSet, os::unix::fs::PermissionsExt};
fn scope(owner: &str) -> IndexScope {
    IndexScope {
        life_id: owner.into(),
        generation: "generation-one".into(),
        partition: Partition::Private,
        encoder: EncoderProfile {
            encoder_id: "test-encoder".into(),
            revision: "pinned-revision".into(),
            dimension: 3,
            mode_version: "test-query-doc-v1".into(),
        },
        chunker: CHUNKER.into(),
    }
}
fn passage(id: &str, text: &str) -> replicant_engine::vector_index::Passage {
    chunk(id, "revision", ContentKind::Opinion, text, 0, 50)
        .unwrap()
        .remove(0)
}
#[test]
fn utf8_passages_are_bounded_stable_and_sensitive_to_revision_and_content() {
    let text = "海辺の静かな図書館。".repeat(500);
    let a = chunk("source", "r1", ContentKind::Document, &text, 42, 60).unwrap();
    assert!(a.len() > 1);
    assert!(a.iter().all(|p| p.text.len() <= 1024 && !p.text.is_empty()));
    assert_eq!(
        a,
        chunk("source", "r1", ContentKind::Document, &text, 42, 60).unwrap()
    );
    assert_eq!(a.iter().map(|p| p.text.as_str()).collect::<String>(), text);
    assert_ne!(
        a[0].id,
        chunk("source", "r2", ContentKind::Document, &text, 42, 60).unwrap()[0].id
    );
    assert!(serde_json::from_str::<ContentKind>("\"dream\"").is_err());
    assert!(serde_json::from_str::<ContentKind>("\"private_reasoning\"").is_err());
}
#[test]
fn index_scope_is_checked_before_returning_any_candidates_and_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.grafeo");
    let owner = scope("a");
    let index = VectorIndex::build(
        owner.clone(),
        vec![
            passage("a-secret", "A_PRIVATE_CANARY"),
            passage("a-decoy", "A decoy"),
        ],
        vec![vec![1., 0., 0.], vec![0., 1., 0.]],
    )
    .unwrap();
    let expected = index.exact(&owner, &[1., 0., 0.], 2).unwrap();
    assert_eq!(expected[0].passage.source_id, "a-secret");
    index.save_new(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(index.save_new(&path).is_err());
    let reopened = VectorIndex::open(&path, &owner).unwrap();
    assert_eq!(reopened.len(), 2);
    assert_eq!(
        reopened.hnsw(&owner, &[1., 0., 0.], 2).unwrap()[0].passage,
        expected[0].passage
    );
    for mutation in [
        "owner",
        "generation",
        "encoder",
        "revision",
        "dimension",
        "mode",
        "partition",
    ] {
        let mut wrong = owner.clone();
        match mutation {
            "owner" => wrong.life_id = "b".into(),
            "generation" => wrong.generation = "old".into(),
            "encoder" => wrong.encoder.encoder_id = "substitute".into(),
            "revision" => wrong.encoder.revision = "new".into(),
            "dimension" => wrong.encoder.dimension = 4,
            "mode" => wrong.encoder.mode_version = "changed".into(),
            _ => wrong.partition = Partition::Imported,
        }
        assert!(
            matches!(VectorIndex::open(&path, &wrong), Err(IndexError::Scope)),
            "{mutation}"
        );
        assert!(matches!(
            index.hnsw(&wrong, &[1., 0., 0.], 2),
            Err(IndexError::Scope)
        ));
        assert!(matches!(
            index.exact(&wrong, &[1., 0., 0.], 2),
            Err(IndexError::Scope)
        ));
    }
    let b = VectorIndex::build(
        scope("b"),
        vec![passage("b-secret", "B_PRIVATE_CANARY")],
        vec![vec![1., 0., 0.]],
    )
    .unwrap();
    assert_eq!(b.hnsw(&scope("b"), &[1., 0., 0.], 2).unwrap().len(), 1);
    assert!(
        !serde_json::to_string(&b.exact(&scope("b"), &[1., 0., 0.], 2).unwrap())
            .unwrap()
            .contains("A_PRIVATE_CANARY")
    );
}
#[test]
fn fresh_generation_omits_deleted_sources_and_invalid_vectors_never_publish() {
    let dir = tempfile::tempdir().unwrap();
    let original = scope("a");
    let p = passage("removed", "Private deleted text");
    let index =
        VectorIndex::build(original.clone(), vec![p.clone()], vec![vec![1., 0., 0.]]).unwrap();
    index.save_new(&dir.path().join("old")).unwrap();
    let mut fresh = original.clone();
    fresh.generation = "generation-two".into();
    let empty = VectorIndex::build(fresh.clone(), vec![], vec![]).unwrap();
    empty.save_new(&dir.path().join("new")).unwrap();
    let new = VectorIndex::open(&dir.path().join("new"), &fresh).unwrap();
    assert!(new.hnsw(&fresh, &[1., 0., 0.], 10).unwrap().is_empty());
    assert!(matches!(
        VectorIndex::open(&dir.path().join("old"), &fresh),
        Err(IndexError::Scope)
    ));
    for vectors in [
        vec![],
        vec![vec![0., 0., 0.]],
        vec![vec![f32::NAN, 0., 0.]],
        vec![vec![1., 0.]],
    ] {
        assert!(VectorIndex::build(original.clone(), vec![p.clone()], vectors).is_err());
    }
    let mut changed = p;
    changed.text = "Changed without content hash".into();
    assert!(VectorIndex::build(original, vec![changed], vec![vec![1., 0., 0.]]).is_err());
}
fn vector(seed: u64) -> Vec<f32> {
    let mut state = seed;
    let mut values = Vec::new();
    for _ in 0..32 {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        values.push(((state >> 32) as u32 as f64 / u32::MAX as f64 * 2.0 - 1.0) as f32);
    }
    let norm = values.iter().map(|x| x * x).sum::<f32>().sqrt();
    for v in &mut values {
        *v /= norm;
    }
    values
}
#[test]
fn hnsw_matches_exact_cosine_on_one_thousand_vectors_and_thirty_queries() {
    let mut owner = scope("a");
    owner.encoder.dimension = 32;
    let passages = (0..1000)
        .map(|i| passage(&format!("p-{i}"), &format!("Synthetic passage {i}")))
        .collect();
    let vectors = (1..=1000).map(vector).collect();
    let index = VectorIndex::build(owner.clone(), passages, vectors).unwrap();
    let mut common = 0;
    for i in 0..30 {
        let q = vector(2000 + i);
        let exact = index.exact(&owner, &q, 10).unwrap();
        let ids = exact
            .iter()
            .map(|h| h.passage.id.as_str())
            .collect::<BTreeSet<_>>();
        common += index
            .hnsw(&owner, &q, 10)
            .unwrap()
            .iter()
            .filter(|h| ids.contains(h.passage.id.as_str()))
            .count();
    }
    assert!(common >= 270, "HNSW recall@10 below 0.90: {common}/300");
}

#[test]
fn snapshot_rejects_foreign_owners_changed_vectors_and_partial_content() {
    for mode in ["owner", "vector", "missing"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.grafeo");
        let expected = scope("a");
        let index = VectorIndex::build(
            expected.clone(),
            vec![passage("source", "Private source")],
            vec![vec![1., 0., 0.]],
        )
        .unwrap();
        index.save_new(&path).unwrap();
        drop(index);
        let db = grafeo::GrafeoDB::open(&path).unwrap();
        let rows = db.execute("MATCH (p:Passage) RETURN id(p)").unwrap();
        let id = grafeo::NodeId(rows.rows()[0][0].as_int64().unwrap() as u64);
        match mode {
            "owner" => db
                .set_node_property(id, "owner", grafeo::Value::from("foreign"))
                .unwrap(),
            "vector" => db
                .set_node_property(
                    id,
                    "embedding",
                    grafeo::Value::from(vec![0.0_f32, 1.0, 0.0]),
                )
                .unwrap(),
            _ => {
                db.delete_node(id).unwrap();
            }
        }
        db.close().unwrap();
        drop(db);
        assert!(VectorIndex::open(&path, &expected).is_err(), "{mode}");
    }
}
