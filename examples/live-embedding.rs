//! Opt-in local encoder smoke probe; synthetic text, no life stores.
use replicant_engine::embedding::{
    EmbeddingConfig, EmbeddingRequest, Encoder, LocalEmbeddingProvider, Mode,
};
use tokio_util::sync::CancellationToken;
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("provide embedding worker configuration")?;
    let config: EmbeddingConfig = toml::from_str(&std::fs::read_to_string(path)?)?;
    let encoder = LocalEmbeddingProvider::new(config)?;
    let documents = [
        "An octopus has no bones, allowing its soft body to squeeze through tiny gaps.",
        "Writing a document to persistent storage regularly protects work when electricity stops unexpectedly.",
        "Night-flying birds can orient using the positions of stars.",
        "Fresh basil and ripe tomatoes give this pasta sauce a bright flavor.",
    ];
    let start = std::time::Instant::now();
    let vectors = encoder
        .embed(
            EmbeddingRequest {
                life_id: "synthetic-a".into(),
                generation: "smoke-v1".into(),
                mode: Mode::Document,
                texts: documents.iter().map(|s| (*s).into()).collect(),
            },
            CancellationToken::new(),
        )
        .await?;
    let documents_seconds = start.elapsed().as_secs_f64();
    let queries = [
        "Do cephalopods possess rigid skeletons?",
        "How can I avoid losing unsaved edits during a power failure?",
        "How do migrating birds navigate after dusk?",
    ];
    let start = std::time::Instant::now();
    let query_vectors = encoder
        .embed(
            EmbeddingRequest {
                life_id: "synthetic-a".into(),
                generation: "smoke-v1".into(),
                mode: Mode::Query,
                texts: queries.iter().map(|s| (*s).into()).collect(),
            },
            CancellationToken::new(),
        )
        .await?;
    let queries_seconds = start.elapsed().as_secs_f64();
    let mut trials = Vec::new();
    for (expected, q) in query_vectors.iter().enumerate() {
        let mut scores = vectors
            .iter()
            .enumerate()
            .map(|(i, v)| (i, dot(q, v)))
            .collect::<Vec<_>>();
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        trials.push(serde_json::json!({"expected_document":expected,"top_document":scores[0].0,"cosine":scores[0].1}));
        assert_eq!(scores[0].0, expected, "paraphrase smoke expectation failed");
    }
    let foreign = encoder
        .embed(
            EmbeddingRequest {
                life_id: "synthetic-b".into(),
                generation: "other-v1".into(),
                mode: Mode::Document,
                texts: vec!["BETA_PRIVATE_CANARY_7fd2".into()],
            },
            CancellationToken::new(),
        )
        .await?;
    assert_eq!(foreign.len(), 1);
    let repeat = encoder
        .embed(
            EmbeddingRequest {
                life_id: "synthetic-a".into(),
                generation: "smoke-v1".into(),
                mode: Mode::Document,
                texts: vec![documents[0].into()],
            },
            CancellationToken::new(),
        )
        .await?;
    let max_difference = repeat[0]
        .iter()
        .zip(&vectors[0])
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_difference < 1e-5,
        "embedding changed after another life request"
    );
    encoder.shutdown().await;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Live local encoder smoke test over synthetic documents and paraphrases; not the A12 retrieval benchmark or store isolation suite","encoder":encoder.profile(),"documents":documents.len(),"queries":queries.len(),"documents_seconds_including_load":documents_seconds,"queries_seconds":queries_seconds,"a_b_a_max_difference":max_difference,"trials":trials,"passed":true})
        )?
    );
    Ok(())
}
