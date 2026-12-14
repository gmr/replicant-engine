//! Opt-in labeled retrieval benchmark; public corpus, no life stores.
use replicant_engine::{
    embedding::{EmbeddingConfig, EmbeddingRequest, Encoder, LocalEmbeddingProvider, Mode},
    vector_index::{CHUNKER, ContentKind, IndexScope, Partition, VectorIndex, chunk},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, time::Instant};
use tokio_util::sync::CancellationToken;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    id: String,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    id: String,
    text: String,
    relevant: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    selection: String,
    archive_sha256: String,
    documents: Vec<Document>,
    queries: Vec<Query>,
}
fn percentile(values: &[f64], fraction: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() as f64 * fraction).ceil() as usize).saturating_sub(1)]
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.len() != 2 {
        return Err("provide embedding configuration and prepared public fixture".into());
    }
    let config: EmbeddingConfig = toml::from_str(&std::fs::read_to_string(&args[0])?)?;
    let bytes = std::fs::read(&args[1])?;
    let fixture_hash = format!("{:x}", Sha256::digest(&bytes));
    let pin: serde_json::Value =
        serde_json::from_str(include_str!("../scripts/probes/scifact-fixture.json"))?;
    if pin["fixture_sha256"] != fixture_hash {
        return Err("fixture identity mismatch".into());
    }
    let fixture: Fixture = serde_json::from_slice(&bytes)?;
    assert_eq!(fixture.documents.len(), 1000);
    assert_eq!(fixture.queries.len(), 30);
    let encoder = LocalEmbeddingProvider::new(config)?;
    let scope = IndexScope {
        life_id: "public-benchmark".into(),
        generation: fixture.selection.clone(),
        partition: Partition::Imported,
        encoder: encoder.profile(),
        chunker: CHUNKER.into(),
    };
    let mut passages = Vec::new();
    for d in &fixture.documents {
        let revision = format!("{:x}", Sha256::digest(d.text.as_bytes()));
        passages.extend(chunk(
            &d.id,
            &revision,
            ContentKind::Document,
            &d.text,
            0,
            50,
        )?);
    }
    assert!(passages.len() >= 1000);
    let start = Instant::now();
    let mut vectors = Vec::new();
    for (index, batch) in passages.chunks(16).enumerate() {
        vectors.extend(
            encoder
                .embed(
                    EmbeddingRequest {
                        life_id: scope.life_id.clone(),
                        generation: scope.generation.clone(),
                        mode: Mode::Document,
                        texts: batch.iter().map(|p| p.text.clone()).collect(),
                    },
                    CancellationToken::new(),
                )
                .await?,
        );
        if index % 16 == 0 {
            eprintln!(
                "Encoded {} of {} public passages",
                vectors.len(),
                passages.len()
            );
        }
    }
    let encoding_seconds = start.elapsed().as_secs_f64();
    let passage_count = passages.len();
    let start = Instant::now();
    let index = VectorIndex::build(scope.clone(), passages, vectors)?;
    let build_seconds = start.elapsed().as_secs_f64();
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("benchmark.grafeo");
    index.save_new(&path)?;
    drop(index);
    let index_bytes = std::fs::metadata(&path)?.len();
    let start = Instant::now();
    let index = VectorIndex::open(&path, &scope)?;
    let reopen_seconds = start.elapsed().as_secs_f64();
    let mut common = 0;
    let mut relevant_exact = 0;
    let mut relevant_hnsw = 0;
    let mut trials = Vec::new();
    let mut hnsw_ms = Vec::new();
    let mut exact_ms = Vec::new();
    let mut encoder_ms = Vec::new();
    for q in &fixture.queries {
        let start = Instant::now();
        let vectors = encoder
            .embed(
                EmbeddingRequest {
                    life_id: scope.life_id.clone(),
                    generation: scope.generation.clone(),
                    mode: Mode::Query,
                    texts: vec![q.text.clone()],
                },
                CancellationToken::new(),
            )
            .await?;
        encoder_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        let start = Instant::now();
        let exact = index.exact(&scope, &vectors[0], 10)?;
        exact_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        let start = Instant::now();
        let approximate = index.hnsw(&scope, &vectors[0], 10)?;
        hnsw_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        let expected = exact
            .iter()
            .map(|h| h.passage.id.as_str())
            .collect::<BTreeSet<_>>();
        let overlap = approximate
            .iter()
            .filter(|h| expected.contains(h.passage.id.as_str()))
            .count();
        common += overlap;
        let exact_success = exact
            .iter()
            .take(5)
            .any(|h| q.relevant.contains(&h.passage.source_id));
        let hnsw_success = approximate
            .iter()
            .take(5)
            .any(|h| q.relevant.contains(&h.passage.source_id));
        relevant_exact += usize::from(exact_success);
        relevant_hnsw += usize::from(hnsw_success);
        trials.push(serde_json::json!({"query_id":q.id,"relevant_document_ids":q.relevant,"exact_relevant_at_5":exact_success,"hnsw_relevant_at_5":hnsw_success,"exact_top10_overlap":overlap,"hnsw_top5_document_ids":approximate.iter().take(5).map(|h|&h.passage.source_id).collect::<Vec<_>>()}));
    }
    encoder.shutdown().await;
    let recall = common as f64 / 300.0;
    let quality = relevant_hnsw as f64 / 30.0;
    let passed = recall >= 0.90 && quality >= 0.80;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Pinned public SciFact subset: document-level relevance inherited by its bounded passages. Live encoder and reopened immutable Grafeo index, no daemon store or end-to-end privacy claim. Scientific claim retrieval, not a hand-authored paraphrase benchmark or a general factual accuracy evaluation.","fixture_sha256":fixture_hash,"archive_sha256":fixture.archive_sha256,"selection":fixture.selection,"documents":fixture.documents.len(),"passages":passage_count,"queries":fixture.queries.len(),"encoder":encoder.profile(),"chunker":CHUNKER,"grafeo":"0.6.3","hnsw":{"m":16,"ef_construction":200,"ef_search":200,"recall_at_10":recall},"exact_relevant_at_5":relevant_exact,"hnsw_relevant_at_5":relevant_hnsw,"relevant_at_5_rate":quality,"encoding_seconds_including_load":encoding_seconds,"build_seconds":build_seconds,"reopen_seconds":reopen_seconds,"index_bytes":index_bytes,"warm_query_ms":{"encoder_median":percentile(&encoder_ms,0.5),"encoder_p95":percentile(&encoder_ms,0.95),"exact_median":percentile(&exact_ms,0.5),"exact_p95":percentile(&exact_ms,0.95),"hnsw_median":percentile(&hnsw_ms,0.5),"hnsw_p95":percentile(&hnsw_ms,0.95)},"architecture":std::env::consts::ARCH,"os":std::env::consts::OS,"trials":trials,"target_passed":passed})
        )?
    );
    if !passed {
        return Err("retrieval target not met; report retained".into());
    }
    Ok(())
}
