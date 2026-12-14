//! Immutable, life- and partition-scoped Grafeo vector generations.
//! Callers must revalidate source visibility/recall eligibility before returning hits.
use crate::embedding::{EncoderProfile, validate_vectors};
use grafeo::{GrafeoDB, NodeId, Value as GValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::PermissionsExt,
    path::Path,
};
pub const CHUNKER: &str = "utf8-1024-v1";
const FORMAT: &str = "semantic-index-v1";
const MAX_PASSAGES: usize = 16384;
#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("vector index scope or generation mismatch")]
    Scope,
    #[error("invalid vector index input or snapshot")]
    Invalid,
    #[error("vector index storage unavailable")]
    Storage,
}
impl From<grafeo::Error> for IndexError {
    fn from(_: grafeo::Error) -> Self {
        Self::Storage
    }
}
impl From<std::io::Error> for IndexError {
    fn from(_: std::io::Error) -> Self {
        Self::Storage
    }
}
impl From<serde_json::Error> for IndexError {
    fn from(_: serde_json::Error) -> Self {
        Self::Invalid
    }
}
type Result<T> = std::result::Result<T, IndexError>;
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Partition {
    Private,
    Imported,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IndexScope {
    pub life_id: String,
    pub generation: String,
    pub partition: Partition,
    pub encoder: EncoderProfile,
    pub chunker: String,
}
impl IndexScope {
    fn validate(&self) -> Result<()> {
        if self.life_id.is_empty()
            || self.life_id.len() > 128
            || self.generation.is_empty()
            || self.generation.len() > 128
            || self.chunker != CHUNKER
            || self.encoder.encoder_id.is_empty()
            || self.encoder.encoder_id.len() > 256
            || self.encoder.revision.is_empty()
            || self.encoder.revision.len() > 256
            || self.encoder.mode_version.is_empty()
            || self.encoder.mode_version.len() > 128
            || !(1..=4096).contains(&self.encoder.dimension)
        {
            return Err(IndexError::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Encounter,
    Opinion,
    Reflection,
    Document,
    Draft,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Passage {
    pub id: String,
    pub source_id: String,
    pub revision: String,
    pub kind: ContentKind,
    pub ordinal: usize,
    pub text: String,
    pub content_hash: String,
    pub active_ms: i64,
    pub importance: u8,
}
fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
impl Passage {
    fn validate(&self) -> Result<()> {
        if self.source_id.is_empty()
            || self.source_id.len() > 256
            || self.revision.is_empty()
            || self.revision.len() > 256
            || self.text.trim().is_empty()
            || self.text.len() > 1024
            || self.content_hash != hash(&self.text)
            || self.active_ms < 0
            || self.importance > 100
        {
            return Err(IndexError::Invalid);
        }
        let id = hash(&serde_json::to_string(&(
            &self.source_id,
            &self.revision,
            self.kind,
            self.ordinal,
            &self.content_hash,
        ))?);
        if self.id != id {
            return Err(IndexError::Invalid);
        }
        Ok(())
    }
}
/// UTF-8-safe non-overlapping chunks. Trimming boundaries never changes internal text.
pub fn chunk(
    source_id: &str,
    revision: &str,
    kind: ContentKind,
    text: &str,
    active_ms: i64,
    importance: u8,
) -> Result<Vec<Passage>> {
    if text.len() > 1_048_576 {
        return Err(IndexError::Invalid);
    }
    let mut result = Vec::new();
    let mut offset = 0;
    while offset < text.len() {
        let mut end = (offset + 1024).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let body = text[offset..end].trim();
        if !body.is_empty() {
            let content_hash = hash(body);
            let ordinal = result.len();
            let id = hash(&serde_json::to_string(&(
                source_id,
                revision,
                kind,
                ordinal,
                &content_hash,
            ))?);
            let passage = Passage {
                id,
                source_id: source_id.into(),
                revision: revision.into(),
                kind,
                ordinal,
                text: body.into(),
                content_hash,
                active_ms,
                importance,
            };
            passage.validate()?;
            result.push(passage);
        }
        offset = end;
    }
    Ok(result)
}
#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub passage: Passage,
    pub cosine: f32,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    scope: IndexScope,
    passages: usize,
    content_digest: String,
    vector_digest: String,
}
fn vector_digest(vectors: &[Vec<f32>]) -> String {
    let mut digest = Sha256::new();
    for vector in vectors {
        digest.update((vector.len() as u64).to_le_bytes());
        for value in vector {
            digest.update(value.to_le_bytes());
        }
    }
    format!("{:x}", digest.finalize())
}
fn content_digest(passages: &[Passage]) -> Result<String> {
    Ok(hash(&serde_json::to_string(passages)?))
}
pub struct VectorIndex {
    db: GrafeoDB,
    scope: IndexScope,
    records: BTreeMap<NodeId, Passage>,
}
impl VectorIndex {
    pub fn build(
        scope: IndexScope,
        passages: Vec<Passage>,
        vectors: Vec<Vec<f32>>,
    ) -> Result<Self> {
        scope.validate()?;
        if passages.len() > MAX_PASSAGES {
            return Err(IndexError::Invalid);
        }
        validate_vectors(&vectors, passages.len(), scope.encoder.dimension)
            .map_err(|_| IndexError::Invalid)?;
        let mut ids = BTreeSet::new();
        for p in &passages {
            p.validate()?;
            if !ids.insert(&p.id) {
                return Err(IndexError::Invalid);
            }
        }
        let db = GrafeoDB::new_in_memory();
        let mut records = BTreeMap::new();
        db.create_node_with_props(
            &["VectorManifest"],
            [(
                "manifest",
                GValue::from(serde_json::to_string(&Manifest {
                    format: FORMAT.into(),
                    scope: scope.clone(),
                    passages: passages.len(),
                    content_digest: content_digest(&passages)?,
                    vector_digest: vector_digest(&vectors),
                })?),
            )],
        )?;
        for (p, v) in passages.into_iter().zip(vectors) {
            let id = db.create_node_with_props(
                &["Passage"],
                [
                    ("owner", GValue::from(scope.life_id.clone())),
                    ("record", GValue::from(serde_json::to_string(&p)?)),
                    ("embedding", GValue::from(v)),
                ],
            )?;
            records.insert(id, p);
        }
        db.create_vector_index(
            "Passage",
            "embedding",
            Some(scope.encoder.dimension),
            Some("cosine"),
            Some(16),
            Some(200),
            None,
        )?;
        Ok(Self { db, scope, records })
    }
    pub fn scope(&self) -> &IndexScope {
        &self.scope
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    /// Publish to a fresh generation path only. The caller owns the SQLite pointer
    /// switch and must validate lifecycle/source state before making it active.
    pub fn save_new(&self, path: &Path) -> Result<()> {
        let parent = path.parent().ok_or(IndexError::Invalid)?;
        let staging = tempfile::tempdir_in(parent)?;
        std::fs::set_permissions(staging.path(), std::fs::Permissions::from_mode(0o700))?;
        let temp = staging.path().join("index.grafeo");
        self.db.save(&temp)?;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::File::open(&temp)?.sync_all()?;
        // A hard link on the same filesystem publishes without replacing any
        // already visible generation. Staging cleanup retains the published inode.
        std::fs::hard_link(&temp, path)?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(())
    }
    pub fn open(path: &Path, expected: &IndexScope) -> Result<Self> {
        expected.validate()?;
        let file = std::fs::metadata(path)?;
        if !file.is_file() || file.len() > 536_870_912 {
            return Err(IndexError::Invalid);
        }
        let db = GrafeoDB::open_read_only(path)?;
        let rows = db.execute("MATCH (m:VectorManifest) RETURN m.manifest")?;
        if rows.rows().len() != 1 {
            return Err(IndexError::Invalid);
        }
        let manifest: Manifest =
            serde_json::from_str(rows.rows()[0][0].as_str().ok_or(IndexError::Invalid)?)?;
        if manifest.format != FORMAT || manifest.scope != *expected {
            return Err(IndexError::Scope);
        }
        if manifest.passages > MAX_PASSAGES {
            return Err(IndexError::Invalid);
        }
        let rows = db.execute(
            "MATCH (p:Passage) RETURN id(p),p.owner,p.record,p.embedding ORDER BY id(p)",
        )?;
        if rows.rows().len() != manifest.passages {
            return Err(IndexError::Invalid);
        }
        let mut records = BTreeMap::new();
        let mut vectors = Vec::new();
        let mut ids = BTreeSet::new();
        for row in rows.rows() {
            if row[1].as_str() != Some(expected.life_id.as_str()) {
                return Err(IndexError::Scope);
            }
            let p: Passage = serde_json::from_str(row[2].as_str().ok_or(IndexError::Invalid)?)?;
            p.validate()?;
            if !ids.insert(p.id.clone()) {
                return Err(IndexError::Invalid);
            }
            let v = row[3].as_vector().ok_or(IndexError::Invalid)?;
            validate_vectors(&[v.to_vec()], 1, expected.encoder.dimension)
                .map_err(|_| IndexError::Invalid)?;
            vectors.push(v.to_vec());
            records.insert(
                NodeId(row[0].as_int64().ok_or(IndexError::Invalid)? as u64),
                p,
            );
        }
        let passages = records.values().cloned().collect::<Vec<_>>();
        if content_digest(&passages)? != manifest.content_digest
            || vector_digest(&vectors) != manifest.vector_digest
        {
            return Err(IndexError::Invalid);
        }
        Ok(Self {
            db,
            scope: expected.clone(),
            records,
        })
    }
    fn check_query(&self, scope: &IndexScope, query: &[f32], limit: usize) -> Result<()> {
        if *scope != self.scope {
            return Err(IndexError::Scope);
        }
        if !(1..=100).contains(&limit) {
            return Err(IndexError::Invalid);
        }
        validate_vectors(&[query.to_vec()], 1, self.scope.encoder.dimension)
            .map_err(|_| IndexError::Invalid)
    }
    pub fn exact(&self, scope: &IndexScope, query: &[f32], limit: usize) -> Result<Vec<Hit>> {
        self.check_query(scope, query, limit)?;
        let mut hits = Vec::new();
        for (id, p) in &self.records {
            let node = self.db.get_node(*id)?.ok_or(IndexError::Invalid)?;
            let vector = node
                .get_property("embedding")
                .and_then(GValue::as_vector)
                .ok_or(IndexError::Invalid)?;
            let dot: f64 = vector
                .iter()
                .zip(query)
                .map(|(a, b)| f64::from(*a) * f64::from(*b))
                .sum();
            let norm = (vector.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>()
                * query.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>())
            .sqrt();
            hits.push(Hit {
                passage: p.clone(),
                cosine: (dot / norm).clamp(-1.0, 1.0) as f32,
            });
        }
        hits.sort_by(|a, b| {
            b.cosine
                .total_cmp(&a.cosine)
                .then_with(|| a.passage.id.cmp(&b.passage.id))
        });
        hits.truncate(limit);
        Ok(hits)
    }
    pub fn hnsw(&self, scope: &IndexScope, query: &[f32], limit: usize) -> Result<Vec<Hit>> {
        self.check_query(scope, query, limit)?;
        let result =
            self.db
                .vector_search("Passage", "embedding", query, limit, Some(200), None)?;
        let mut hits = Vec::new();
        for (id, distance) in result {
            if !distance.is_finite() {
                return Err(IndexError::Invalid);
            }
            let p = self.records.get(&id).ok_or(IndexError::Invalid)?;
            hits.push(Hit {
                passage: p.clone(),
                cosine: (1.0 - distance).clamp(-1.0, 1.0),
            });
        }
        Ok(hits)
    }
}
