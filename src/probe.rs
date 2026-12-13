//! Disposable native Grafeo feasibility probe, not a production storage layer.

use grafeo::{GrafeoDB, NodeId, Value};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Graph(#[from] grafeo::Error),
    #[error("probe invariant failed: {0}")]
    Invariant(&'static str),
}

#[derive(Debug, Serialize)]
pub struct GraphReport {
    pub grafeo_version: &'static str,
    pub stores: usize,
    pub inserted_vectors: usize,
    pub reopened: bool,
    pub deletion_survived_reopen: bool,
    pub foreign_candidates: usize,
    pub exact_top1_agreements: usize,
}

fn require(condition: bool, message: &'static str) -> Result<(), ProbeError> {
    if condition {
        Ok(())
    } else {
        Err(ProbeError::Invariant(message))
    }
}

fn check(db: &GrafeoDB, owner: &str, best: NodeId, query: &[f32]) -> Result<(), ProbeError> {
    let candidates = db.execute("MATCH (m:Memory) RETURN m.name, m.embedding")?;
    let mut exact = Vec::new();
    for row in candidates.rows() {
        let name = row[0]
            .as_str()
            .ok_or(ProbeError::Invariant("missing name"))?;
        let vector = row[1]
            .as_vector()
            .ok_or(ProbeError::Invariant("missing vector"))?;
        let dot: f32 = vector.iter().zip(query).map(|(a, b)| a * b).sum();
        let norm = vector.iter().map(|x| x * x).sum::<f32>().sqrt()
            * query.iter().map(|x| x * x).sum::<f32>().sqrt();
        exact.push((name, 1.0 - dot / norm));
    }
    exact.sort_by(|a, b| a.1.total_cmp(&b.1));
    let hits = db.vector_search("Memory", "embedding", query, 10, Some(100), None)?;
    require(
        hits.len() == 2 && hits[0].0 == best,
        "HNSW disagrees with exact top result",
    )?;
    require(
        hits[0].1.abs() < 1e-5,
        "identical vectors must have zero cosine distance",
    )?;
    require(
        exact.len() == hits.len(),
        "exact/HNSW candidate count differs",
    )?;
    for ((id, distance), (expected_name, expected_distance)) in hits.into_iter().zip(exact) {
        let node = db
            .get_node(id)?
            .ok_or(ProbeError::Invariant("missing search node"))?;
        require(
            node.get_property("owner").and_then(Value::as_str) == Some(owner),
            "foreign candidate",
        )?;
        require(
            node.get_property("name").and_then(Value::as_str) == Some(expected_name)
                && (distance - expected_distance).abs() < 1e-5,
            "exact/HNSW ranking differs",
        )?;
    }
    // Exact name lookup is also local, without a life filter on a shared store.
    let foreign = if owner == "a" { "b-secret" } else { "a-secret" };
    let query = format!("MATCH (m:Memory) WHERE m.name = '{foreign}' RETURN m.name");
    require(db.execute(&query)?.rows().is_empty(), "foreign exact match")?;
    Ok(())
}

/// Creates a new directory and refuses to overwrite any existing probe data.
pub fn graph_probe(directory: &Path) -> Result<GraphReport, ProbeError> {
    std::fs::create_dir(directory)?;
    let mut agreements = 0;
    for owner in ["a", "b"] {
        let path = directory.join(format!("{owner}.grafeo"));
        let db = GrafeoDB::open(&path)?;
        let best = db.create_node_with_props(
            &["Memory"],
            [
                ("owner", Value::from(owner)),
                ("name", Value::from(format!("{owner}-secret"))),
                ("embedding", Value::from(vec![1.0_f32, 0.0, 0.0])),
            ],
        )?;
        db.create_node_with_props(
            &["Memory"],
            [
                ("owner", Value::from(owner)),
                ("name", Value::from(format!("{owner}-decoy"))),
                ("embedding", Value::from(vec![0.99_f32, 0.1, 0.0])),
            ],
        )?;
        db.create_vector_index(
            "Memory",
            "embedding",
            Some(3),
            Some("cosine"),
            None,
            None,
            None,
        )?;
        check(&db, owner, best, &[1.0, 0.0, 0.0])?;
        agreements += 1;
        db.close()?;
        drop(db);
        let db = GrafeoDB::open(&path)?;
        check(&db, owner, best, &[1.0, 0.0, 0.0])?;
        agreements += 1;
        require(db.delete_node(best)?, "delete failed")?;
        let hits = db.vector_search("Memory", "embedding", &[1.0, 0.0, 0.0], 10, None, None)?;
        require(
            hits.len() == 1 && hits[0].0 != best,
            "deleted node still searchable",
        )?;
        db.close()?;
        drop(db);
        let db = GrafeoDB::open(&path)?;
        let hits = db.vector_search("Memory", "embedding", &[1.0, 0.0, 0.0], 10, None, None)?;
        require(
            hits.len() == 1 && hits[0].0 != best && db.get_node(best)?.is_none(),
            "deletion lost on reopen",
        )?;
        db.close()?;
    }
    Ok(GraphReport {
        grafeo_version: "0.6.3",
        stores: 2,
        inserted_vectors: 4,
        reopened: true,
        deletion_survived_reopen: true,
        foreign_candidates: 0,
        exact_top1_agreements: agreements,
    })
}
