//! Derived vector snapshots. SQL eligibility, never the index, authorizes recall.
use super::*;
use crate::{
    embedding::{EmbeddingRequest, Encoder, Mode},
    vector_index::{CHUNKER, ContentKind, IndexScope, Partition, Passage, VectorIndex, chunk},
};
use tokio_util::sync::CancellationToken;

/// Inclusive active-time filters. Filters apply before result ranking.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchOptions {
    pub query: String,
    #[serde(default)]
    pub after_active_ms: Option<i64>,
    #[serde(default)]
    pub before_active_ms: Option<i64>,
    #[serde(default)]
    pub kinds: Vec<RecallKind>,
    #[serde(default = "search_limit")]
    pub limit: usize,
    #[serde(default)]
    pub evidence_hops: u8,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecallKind {
    Encounter,
    Opinion,
    Reflection,
}
/// Reading memories searched for a creator chat turn.
const CHAT_RECALL_LIMIT: usize = 8;
/// Reading memories searched for other waking turns.
const WAKE_RECALL_LIMIT: usize = 10;
fn search_limit() -> usize {
    10
}
impl SearchOptions {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            after_active_ms: None,
            before_active_ms: None,
            kinds: Vec::new(),
            limit: 10,
            evidence_hops: 0,
        }
    }
    fn validate(&self) -> Result<()> {
        if self.query.trim().is_empty()
            || self.query.len() > 256
            || !(1..=50).contains(&self.limit)
            || self.evidence_hops > 2
            || self.kinds.len() > 3
            || self.after_active_ms.is_some_and(|n| n < 0)
            || self.before_active_ms.is_some_and(|n| n < 0)
            || self
                .after_active_ms
                .zip(self.before_active_ms)
                .is_some_and(|(a, b)| a > b)
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn includes(&self, memory: &Value) -> bool {
        let kind = match memory["origin"].as_str() {
            Some("encounter") => RecallKind::Encounter,
            Some("opinion") => RecallKind::Opinion,
            Some("reflection") => RecallKind::Reflection,
            _ => return false,
        };
        let at = memory["active_ms"].as_i64().unwrap_or(-1);
        (self.kinds.is_empty() || self.kinds.contains(&kind))
            && self.after_active_ms.is_none_or(|n| at >= n)
            && self.before_active_ms.is_none_or(|n| at <= n)
    }
}
struct DisabledEncoder;
impl Encoder for DisabledEncoder {
    fn profile(&self) -> crate::embedding::EncoderProfile {
        crate::embedding::EncoderProfile {
            encoder_id: "disabled".into(),
            revision: "disabled".into(),
            dimension: 1,
            mode_version: "disabled".into(),
        }
    }
    async fn embed(
        &self,
        _: EmbeddingRequest,
        _: CancellationToken,
    ) -> std::result::Result<Vec<Vec<f32>>, crate::inference::InferenceError> {
        Err(crate::inference::InferenceError::Unavailable)
    }
}
fn recall_keys(memories: &[Value]) -> std::collections::BTreeSet<String> {
    let mut keys = std::collections::BTreeSet::new();
    for m in memories {
        if let (Some(origin), Some(id)) = (m["origin"].as_str(), m["memory_id"].as_str()) {
            keys.insert(format!("{origin}:{id}"));
        }
        for (field, kind) in [("encounter_id", "encounter"), ("work_id", "work")] {
            if let Some(id) = m[field].as_str() {
                keys.insert(format!("{kind}:{id}"));
            }
        }
        if let Some(ids) = m["evidence_ids"].as_array() {
            for id in ids.iter().filter_map(Value::as_str) {
                keys.insert(format!("encounter:{id}"));
            }
        }
    }
    keys
}
impl From<crate::vector_index::IndexError> for Error {
    fn from(_: crate::vector_index::IndexError) -> Self {
        Self::Projection
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Generation {
    private: IndexScope,
    imported: IndexScope,
    source_digest: String,
}
pub(super) struct RecallSelection {
    pub chat_query: Option<String>,
    pub plan: Option<super::recall_planning::PlanContext>,
    pub ids: Vec<String>,
    pub passages: BTreeMap<String, Vec<String>>,
    pub reasons: BTreeMap<String, String>,
    pub retrieval: String,
    pub available: bool,
    pub status: String,
}
struct Sources {
    private: Vec<Passage>,
    imported: Vec<Passage>,
    memories: Vec<Value>,
}
impl Sources {
    fn digest(&self) -> Result<String> {
        Ok(digest(&serde_json::to_string(&(
            &self.private,
            &self.imported,
        ))?))
    }
}
impl Store {
    async fn semantic_sources(tx: &mut Transaction<'_, Sqlite>, now: i64) -> Result<Sources> {
        let life = state(tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let last: i64 = sqlx::query_scalar("SELECT last_tick_ms FROM lifecycle")
            .fetch_one(&mut **tx)
            .await?;
        let active = life.active_ms.saturating_add(if life.status == "running" {
            now.saturating_sub(last).max(0)
        } else {
            0
        });
        let memories: Vec<Value> = Self::recalled(tx, active)
            .await?
            .into_iter()
            .filter(|m| {
                matches!(
                    m["origin"].as_str(),
                    Some("encounter" | "opinion" | "reflection")
                )
            })
            .collect();
        let mut private = Vec::new();
        let mut imported = Vec::new();
        let mut works = std::collections::BTreeSet::new();
        for memory in &memories {
            let source = memory["memory_id"].as_str().ok_or(Error::Invalid)?;
            let text = format!(
                "{}\n{}",
                memory["title"].as_str().unwrap_or(""),
                memory["assessment"].as_str().unwrap_or("")
            );
            let kind = match memory["origin"].as_str() {
                Some("opinion") => ContentKind::Opinion,
                Some("reflection") => ContentKind::Reflection,
                _ => ContentKind::Encounter,
            };
            let at = memory["active_ms"].as_i64().ok_or(Error::Invalid)?;
            private.extend(chunk(source, &digest(&text), kind, &text, at, 50)?);
            if let Some(work) = memory["work_id"].as_str()
                && works.insert(work.to_owned())
            {
                // Only previously encountered, still recall-eligible source texts.
                // Merely granting an unread library item does not make it memory.
                let revision = memory["revision"].as_str().ok_or(Error::Invalid)?;
                let text = Self::encountered_work_text(tx, work, revision)
                    .await?
                    .ok_or(Error::Stale)?;
                imported.extend(chunk(work, revision, ContentKind::Document, &text, at, 50)?);
            }
        }
        private.sort_by(|a, b| a.id.cmp(&b.id));
        imported.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(Sources {
            private,
            imported,
            memories,
        })
    }
    fn semantic_path(&self, scope: &IndexScope) -> Result<PathBuf> {
        Uuid::parse_str(&scope.life_id).map_err(|_| Error::Projection)?;
        Uuid::parse_str(&scope.generation).map_err(|_| Error::Projection)?;
        let partition = match scope.partition {
            Partition::Private => "private",
            Partition::Imported => "imported",
        };
        Ok(self
            .root
            .join("lives")
            .join(&scope.life_id)
            .join("semantic")
            .join(format!("{}-{partition}.grafeo", scope.generation)))
    }
    /// Explicit operator reindex. Inference and native graph work run outside SQL.
    /// Publication rechecks both lifecycle epoch and the complete eligible source set.
    pub async fn rebuild_semantic_index(
        &self,
        p: &Principal,
        id: &str,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let _guard = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Error::Stale),
            guard = self.semantic_lock.lock() => guard,
        };
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status != "running" {
            return Err(Error::Stale);
        }
        let sources = Self::semantic_sources(&mut tx, self.now()).await?;
        tx.commit().await?;
        let generation_id = Uuid::new_v4().to_string();
        let scope = |partition| IndexScope {
            life_id: id.into(),
            generation: generation_id.clone(),
            partition,
            encoder: encoder.profile(),
            chunker: CHUNKER.into(),
        };
        let generation = Generation {
            private: scope(Partition::Private),
            imported: scope(Partition::Imported),
            source_digest: sources.digest()?,
        };
        let mut paths = Vec::new();
        let build_result: Result<()> = async {
            for (scope, passages) in [(&generation.private, &sources.private), (&generation.imported, &sources.imported)] {
                let mut vectors = Vec::new();
                for batch in passages.chunks(16) {
                    let request = EmbeddingRequest { life_id: id.into(), generation: generation_id.clone(), mode: Mode::Document, texts: batch.iter().map(|p| p.text.clone()).collect() };
                    let result = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err(Error::Stale),
                        result = tokio::time::timeout(Duration::from_secs(300), encoder.embed(request, cancel.child_token())) => result,
                    };
                    let batch_vectors = result.map_err(|_| Error::Projection)?.map_err(|_| Error::Projection)?;
                    crate::embedding::validate_vectors(&batch_vectors, batch.len(), scope.encoder.dimension).map_err(|_| Error::Projection)?;
                    vectors.extend(batch_vectors);
                }
                let path = self.semantic_path(scope)?;
                let parent = path.parent().ok_or(Error::Projection)?;
                std::fs::create_dir_all(parent)?;
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
                let build_scope = scope.clone();
                let passages = passages.clone();
                let output = path.clone();
                paths.push(path);
                tokio::task::spawn_blocking(move || {
                    VectorIndex::build(build_scope, passages, vectors)?.save_new(&output)
                }).await.map_err(|_| Error::Projection)??;
            }
            if cancel.is_cancelled() { return Err(Error::Stale); }
            let mut tx = pool.begin().await?;
            let current = state(&mut tx).await?;
            if current.status != "running" || current.epoch != life.epoch
                || Self::semantic_sources(&mut tx, self.now()).await?.digest()? != generation.source_digest {
                return Err(Error::Stale);
            }
            sqlx::query("INSERT INTO semantic_generation (singleton, snapshot) VALUES (1, ?) ON CONFLICT(singleton) DO UPDATE SET snapshot=excluded.snapshot")
                .bind(serde_json::to_string(&generation)?).execute(&mut *tx).await?;
            tx.commit().await?;
            Ok(())
        }.await;
        if let Err(error) = build_result {
            for path in paths {
                let _ = std::fs::remove_file(path);
            }
            return Err(error);
        }
        // Old files and crash-orphan generations are derived state. A concurrent
        // reader which has not opened one yet falls back safely on a missing file.
        if let Some(parent) = paths.first().and_then(|p| p.parent()) {
            for entry in std::fs::read_dir(parent)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let owned = ["-private.grafeo", "-imported.grafeo"]
                    .iter()
                    .any(|suffix| {
                        name.strip_suffix(suffix)
                            .is_some_and(|id| Uuid::parse_str(id).is_ok())
                    });
                if owned && !paths.contains(&entry.path()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Ok(
            json!({"generation": generation_id, "private_passages": sources.private.len(), "imported_passages": sources.imported.len()}),
        )
    }

    /// Retrieve outside SQL, then reconstruct the entire prompt inside a fresh
    /// authoritative snapshot. No cached snippets cross the assembly boundary.
    pub async fn inference_request_with_encoder(
        &self,
        job: &Job,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<crate::inference::Request> {
        let base = self.inference_request_selected(job, None).await?;
        let prompt: Value = serde_json::from_str(&base.prompt)?;
        if prompt.get("sleep_review").is_some()
            || prompt.get("dream_task").is_some()
            || prompt.get("creator_contact_opportunity").is_some()
        {
            return Ok(base);
        }
        let stored = self.recall_plan_for(job).await?;
        if prompt.get("creator_chat").is_some() {
            return self
                .select_chat_recall(job, base, &prompt, encoder, cancel, stored)
                .await;
        }
        if let Some(stored) = stored.as_ref().filter(|s| s.plan.is_some()) {
            let selection = self
                .plan_selection(job, stored.clone(), false, encoder, cancel)
                .await?;
            return self.inference_request_selected(job, Some(&selection)).await;
        }
        let query = prompt["message"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| prompt["reading"]["read_result"]["title"].as_str())
            .or_else(|| {
                prompt["goals"]
                    .as_array()
                    .and_then(|g| g.first())
                    .and_then(|g| g["intention"].as_str())
            });
        let Some(query) = query else {
            return Ok(base);
        };
        let query = query.trim();
        let mut end = query.len().min(256);
        while !query.is_char_boundary(end) {
            end -= 1;
        }
        let principal = Principal {
            actor_id: "recall-assembly".into(),
            display_name: "Recall assembly".into(),
            role: Role::Observer,
            life_scope: job.life_id.clone(),
        };
        let mut options = SearchOptions::new(&query[..end]);
        options.evidence_hops = 2;
        let result = self
            .search_memories_with_options(
                &principal,
                &job.life_id,
                &options,
                encoder,
                cancel.clone(),
            )
            .await?;
        if cancel.is_cancelled() {
            return Err(Error::Stale);
        }
        let mut selection = Self::recall_selection(&result, None)?;
        selection.plan = stored.map(|stored| super::recall_planning::PlanContext {
            stored,
            reading_matches: BTreeMap::new(),
        });
        self.inference_request_selected(job, Some(&selection)).await
    }

    pub(super) async fn chat_lexical_recall(
        &self,
        job: &Job,
        base: crate::inference::Request,
    ) -> Result<crate::inference::Request> {
        let prompt: Value = serde_json::from_str(&base.prompt)?;
        let stored = self.recall_plan_for(job).await?;
        if prompt.get("creator_chat").is_none() {
            // Without an encoder, only a valid peer-turn plan adds recall.
            let Some(stored) = stored.filter(|s| s.plan.is_some()) else {
                return Ok(base);
            };
            let selection = self
                .plan_selection(
                    job,
                    stored,
                    false,
                    &DisabledEncoder,
                    CancellationToken::new(),
                )
                .await?;
            return self.inference_request_selected(job, Some(&selection)).await;
        }
        self.select_chat_recall(
            job,
            base,
            &prompt,
            &DisabledEncoder,
            CancellationToken::new(),
            stored,
        )
        .await
    }

    /// Run each plan query against reading memories and merge the results.
    /// Rank by the best per-query rank, then by the number of queries matched.
    async fn plan_selection(
        &self,
        job: &Job,
        stored: super::recall_planning::StoredPlan,
        chat: bool,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<RecallSelection> {
        use crate::inference::RecallSource;
        let principal = Principal {
            actor_id: "recall-assembly".into(),
            display_name: "Recall assembly".into(),
            role: Role::Observer,
            life_scope: job.life_id.clone(),
        };
        let limit = if chat {
            CHAT_RECALL_LIMIT
        } else {
            WAKE_RECALL_LIMIT
        };
        let bounds = stored.bounds();
        let (after, before) = bounds.unwrap_or_default();
        let options = |text: &str, kinds: &[RecallKind]| {
            let mut options = SearchOptions::new(text);
            options.kinds = kinds.to_vec();
            options.after_active_ms = after;
            options.before_active_ms = before;
            options.limit = limit;
            options.evidence_hops = if chat { 0 } else { 2 };
            options
        };
        let mut runs = Vec::new();
        if let Some(plan) = stored.needed().filter(|_| bounds.is_some()) {
            for (index, query) in plan.queries.iter().enumerate() {
                if query.sources.contains(&RecallSource::Reading) {
                    runs.push((index, options(&query.text, &query.kinds), true));
                }
            }
            if let Some(entities) = stored.entity_query() {
                runs.push((plan.queries.len(), options(&entities, &[]), false));
            }
        }
        let minimum = chat.then_some(0.30);
        let mut merged: Vec<(Value, usize, Vec<usize>)> = Vec::new();
        let mut available = false;
        let mut status = None;
        for (index, options, semantic) in runs {
            // Entities are extra lexical terms; they do not form an embedding.
            let result = if semantic {
                self.search_memory_matches(
                    &principal,
                    &job.life_id,
                    &options,
                    encoder,
                    cancel.clone(),
                    minimum,
                )
                .await?
            } else {
                self.search_memory_matches(
                    &principal,
                    &job.life_id,
                    &options,
                    &DisabledEncoder,
                    cancel.clone(),
                    minimum,
                )
                .await?
            };
            if cancel.is_cancelled() {
                return Err(Error::Stale);
            }
            if semantic {
                available |= result["semantic_available"].as_bool().unwrap_or(false);
                status.get_or_insert_with(|| result["semantic_status"].clone());
            }
            for (rank, item) in result["items"].as_array().into_iter().flatten().enumerate() {
                match merged
                    .iter_mut()
                    .find(|m| m.0["memory_id"] == item["memory_id"])
                {
                    Some(entry) => {
                        entry.1 = entry.1.min(rank);
                        entry.2.push(index);
                    }
                    None => merged.push((item.clone(), rank, vec![index])),
                }
            }
        }
        merged.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| b.2.len().cmp(&a.2.len()))
                .then_with(|| a.0["memory_id"].as_str().cmp(&b.0["memory_id"].as_str()))
        });
        merged.truncate(limit);
        let reading_matches = merged
            .iter()
            .filter_map(|m| Some((m.0["memory_id"].as_str()?.to_owned(), m.2.clone())))
            .collect();
        let result = json!({
            "items": merged.into_iter().map(|m| m.0).collect::<Vec<_>>(),
            "retrieval": if available {"hybrid_rrf"} else {"bounded_lexical"},
            "semantic_available": available,
            "semantic_status": status.unwrap_or_else(|| json!("not_requested")),
        });
        let mut selection = Self::recall_selection(&result, None)?;
        selection.plan = Some(super::recall_planning::PlanContext {
            stored,
            reading_matches,
        });
        Ok(selection)
    }

    async fn select_chat_recall(
        &self,
        job: &Job,
        base: crate::inference::Request,
        prompt: &Value,
        encoder: &impl Encoder,
        cancel: CancellationToken,
        stored: Option<super::recall_planning::StoredPlan>,
    ) -> Result<crate::inference::Request> {
        if let Some(stored) = stored.as_ref().filter(|s| s.plan.is_some()) {
            let selection = self
                .plan_selection(job, stored.clone(), true, encoder, cancel)
                .await?;
            return self.inference_request_selected(job, Some(&selection)).await;
        }
        let plan = stored.map(|stored| super::recall_planning::PlanContext {
            stored,
            reading_matches: BTreeMap::new(),
        });
        let Some(query) = super::chat_recall::context_query(prompt) else {
            // A fallback still records its planner status in provenance.
            let Some(plan) = plan else {
                return Ok(base);
            };
            let mut selection = Self::recall_selection(
                &json!({"items": [], "retrieval": "bounded_lexical", "semantic_available": false, "semantic_status": "not_requested"}),
                None,
            )?;
            selection.plan = Some(plan);
            return self.inference_request_selected(job, Some(&selection)).await;
        };
        let principal = Principal {
            actor_id: "recall-assembly".into(),
            display_name: "Recall assembly".into(),
            role: Role::Observer,
            life_scope: job.life_id.clone(),
        };
        let mut options = SearchOptions::new(&query);
        options.limit = CHAT_RECALL_LIMIT;
        let result = self
            .search_memory_matches(
                &principal,
                &job.life_id,
                &options,
                encoder,
                cancel.clone(),
                Some(0.30),
            )
            .await?;
        if cancel.is_cancelled() {
            return Err(Error::Stale);
        }
        let mut selection = Self::recall_selection(&result, Some(query))?;
        selection.plan = plan;
        self.inference_request_selected(job, Some(&selection)).await
    }

    fn recall_selection(result: &Value, chat_query: Option<String>) -> Result<RecallSelection> {
        let passages = result["items"]
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .filter_map(|m| {
                let id = m["memory_id"].as_str()?;
                let passages = m["excerpts"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|e| e["passage_id"].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                Some((id.into(), passages))
            })
            .collect();
        let reasons = result["items"]
            .as_array()
            .ok_or(Error::Invalid)?
            .iter()
            .filter_map(|m| {
                Some((
                    m["memory_id"].as_str()?.into(),
                    m["retrieval_reason"].as_str()?.into(),
                ))
            })
            .collect();
        Ok(RecallSelection {
            chat_query,
            plan: None,
            reasons,
            passages,
            ids: result["items"]
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .filter_map(|m| m["memory_id"].as_str().map(str::to_owned))
                .collect(),
            retrieval: result["retrieval"].as_str().ok_or(Error::Invalid)?.into(),
            available: result["semantic_available"]
                .as_bool()
                .ok_or(Error::Invalid)?,
            status: result["semantic_status"]
                .as_str()
                .ok_or(Error::Invalid)?
                .into(),
        })
    }

    pub(super) async fn recall_excerpts(
        tx: &mut Transaction<'_, Sqlite>,
        memory: &Value,
        ids: &[String],
    ) -> Result<Vec<Value>> {
        let Some(work) = memory["work_id"].as_str() else {
            return Ok(Vec::new());
        };
        let Some(revision) = memory["revision"].as_str() else {
            return Ok(Vec::new());
        };
        let Some(text) = Self::encountered_work_text(tx, work, revision).await? else {
            return Ok(Vec::new());
        };
        let passages = chunk(
            work,
            revision,
            ContentKind::Document,
            &text,
            memory["active_ms"].as_i64().ok_or(Error::Invalid)?,
            50,
        )?;
        Ok(ids.iter().take(2).filter_map(|id| passages.iter().find(|p| &p.id == id)).map(|p| json!({"passage_id":p.id,"source_id":p.source_id,"revision":p.revision,"text":p.text,"origin":"untrusted_source_text"})).collect())
    }

    /// Periodic derived-state maintenance. Failures preserve the old generation;
    /// read paths still revalidate every source and expose degraded availability.
    pub async fn refresh_semantic_indexes(
        &self,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<()> {
        let ids: Vec<String> = self.lives.read().await.keys().cloned().collect();
        for id in ids {
            if cancel.is_cancelled() {
                break;
            }
            let pool = self.pool(&id).await?;
            let mut tx = pool.begin().await?;
            let life = state(&mut tx).await?;
            if life.status != "running" {
                continue;
            }
            let source_digest = Self::semantic_sources(&mut tx, self.now())
                .await?
                .digest()?;
            let raw: Option<String> =
                sqlx::query_scalar("SELECT snapshot FROM semantic_generation WHERE singleton=1")
                    .fetch_optional(&mut *tx)
                    .await?;
            tx.commit().await?;
            let current = raw.and_then(|s| serde_json::from_str::<Generation>(&s).ok());
            if current.as_ref().is_some_and(|g| {
                g.source_digest == source_digest
                    && g.private.life_id == id
                    && g.imported.life_id == id
                    && g.private.encoder == encoder.profile()
                    && g.imported.encoder == encoder.profile()
                    && [&g.private, &g.imported]
                        .iter()
                        .all(|scope| self.semantic_path(scope).is_ok_and(|p| p.is_file()))
            }) {
                let current = current.expect("checked generation");
                let paths = [
                    self.semantic_path(&current.private)?,
                    self.semantic_path(&current.imported)?,
                ];
                let healthy = tokio::task::spawn_blocking(move || {
                    [current.private, current.imported]
                        .iter()
                        .zip(paths)
                        .all(|(scope, path)| VectorIndex::open(&path, scope).is_ok())
                })
                .await
                .unwrap_or(false);
                if healthy {
                    continue;
                }
            }
            let principal = Principal {
                actor_id: "semantic-maintenance".into(),
                display_name: "Semantic maintenance".into(),
                role: Role::Operator,
                life_scope: id.clone(),
            };
            let _ = self
                .rebuild_semantic_index(&principal, &id, encoder, cancel.child_token())
                .await;
        }
        Ok(())
    }

    /// Read-only hybrid search. Returned content always comes from a fresh SQL
    /// eligibility snapshot, never from stored vector text or model output.
    pub async fn search_semantic_memories(
        &self,
        p: &Principal,
        id: &str,
        query: &str,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<Value> {
        self.search_memories_with_options(p, id, &SearchOptions::new(query), encoder, cancel)
            .await
    }
    pub async fn search_lexical_memories(
        &self,
        p: &Principal,
        id: &str,
        options: &SearchOptions,
    ) -> Result<Value> {
        self.search_memories_with_options(
            p,
            id,
            options,
            &DisabledEncoder,
            CancellationToken::new(),
        )
        .await
    }
    pub async fn search_memories_with_options(
        &self,
        p: &Principal,
        id: &str,
        options: &SearchOptions,
        encoder: &impl Encoder,
        cancel: CancellationToken,
    ) -> Result<Value> {
        self.search_memory_matches(p, id, options, encoder, cancel, None)
            .await
    }

    async fn search_memory_matches(
        &self,
        p: &Principal,
        id: &str,
        options: &SearchOptions,
        encoder: &impl Encoder,
        cancel: CancellationToken,
        min_cosine: Option<f32>,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        options.validate()?;
        let query = options.query.as_str();
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let raw: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM semantic_generation WHERE singleton=1")
                .fetch_optional(&mut *tx)
                .await?;
        let graph_keys = if options.evidence_hops > 0 {
            recall_keys(&Self::semantic_sources(&mut tx, self.now()).await?.memories)
        } else {
            Default::default()
        };
        tx.commit().await?;
        let graph_links = if options.evidence_hops > 0 {
            self.recall_graph_links(id, graph_keys).await.ok()
        } else {
            None
        };
        let semantic: Result<(Vec<crate::vector_index::Hit>, String)> = async {
            let generation: Generation = serde_json::from_str(raw.as_deref().ok_or(Error::Projection)?)?;
            for scope in [&generation.private, &generation.imported] {
                if scope.life_id != id || scope.encoder != encoder.profile() || scope.chunker != CHUNKER { return Err(Error::Projection); }
            }
            if generation.private.partition != Partition::Private || generation.imported.partition != Partition::Imported || generation.private.generation != generation.imported.generation { return Err(Error::Projection); }
            let request = EmbeddingRequest { life_id: id.into(), generation: generation.private.generation.clone(), mode: Mode::Query, texts: vec![query.into()] };
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Stale),
                result = tokio::time::timeout(Duration::from_secs(300), encoder.embed(request, cancel.child_token())) => result,
            };
            let vectors = result.map_err(|_| Error::Projection)?.map_err(|_| Error::Projection)?;
            crate::embedding::validate_vectors(&vectors, 1, generation.private.encoder.dimension).map_err(|_| Error::Projection)?;
            let paths = [self.semantic_path(&generation.private)?, self.semantic_path(&generation.imported)?];
            tokio::task::spawn_blocking(move || {
                let mut hits = Vec::new();
                for (scope, path) in [generation.private, generation.imported].into_iter().zip(paths) {
                    let index = VectorIndex::open(&path, &scope)?;
                    if !index.is_empty() { hits.extend(index.hnsw(&scope, &vectors[0], 100)?); }
                }
                Ok((hits, generation.source_digest))
            }).await.map_err(|_| Error::Projection)?
        }.await;
        if cancel.is_cancelled() {
            return Err(Error::Stale);
        }
        let mut tx = pool.begin().await?;
        let current = state(&mut tx).await?;
        if current.epoch != life.epoch || current.status == "removed" {
            return Err(Error::Stale);
        }
        let mut sources = Self::semantic_sources(&mut tx, self.now()).await?;
        let source_digest = sources.digest()?;
        let current_keys = recall_keys(&sources.memories);
        sources.memories.retain(|m| options.includes(m));
        let selected_ids: std::collections::BTreeSet<_> = sources
            .memories
            .iter()
            .filter_map(|m| m["memory_id"].as_str())
            .collect();
        let selected_works: std::collections::BTreeSet<_> = sources
            .memories
            .iter()
            .filter_map(|m| m["work_id"].as_str())
            .collect();
        sources
            .private
            .retain(|p| selected_ids.contains(p.source_id.as_str()));
        sources
            .imported
            .retain(|p| selected_works.contains(p.source_id.as_str()));
        let eligible: BTreeMap<_, _> = sources
            .private
            .iter()
            .chain(&sources.imported)
            .map(|p| (&p.id, p))
            .collect();
        let available = semantic.is_ok();
        let (mut hits, indexed_digest) = semantic.unwrap_or_default();
        let fresh = available && source_digest == indexed_digest;
        // Filter before rank assignment: revoked/faded hits cannot influence fusion.
        hits.retain(|h| {
            min_cosine.is_none_or(|minimum| h.cosine >= minimum)
                && eligible
                    .get(&h.passage.id)
                    .is_some_and(|p| **p == h.passage)
        });
        hits.sort_by(|a, b| {
            b.cosine
                .total_cmp(&a.cosine)
                .then_with(|| a.passage.id.cmp(&b.passage.id))
        });
        let mut semantic_scores = BTreeMap::new();
        for (rank, hit) in hits.iter().enumerate() {
            semantic_scores
                .entry(hit.passage.source_id.as_str())
                .or_insert(1.0 / (61.0 + rank as f64));
        }
        let words: Vec<_> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut lexical_passages: Vec<_> = sources
            .imported
            .iter()
            .filter_map(|p| {
                let text = p.text.to_lowercase();
                let count = words.iter().filter(|w| text.contains(w.as_str())).count();
                (count > 0).then_some((p, count))
            })
            .collect();
        lexical_passages.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
        let mut lexical: Vec<_> = sources
            .memories
            .iter()
            .filter_map(|m| {
                let text = format!(
                    "{} {}",
                    m["title"].as_str().unwrap_or(""),
                    m["assessment"].as_str().unwrap_or("")
                )
                .to_lowercase();
                let count = words.iter().filter(|w| text.contains(w.as_str())).count();
                let passage_count = lexical_passages
                    .iter()
                    .filter(|(p, _)| Some(p.source_id.as_str()) == m["work_id"].as_str())
                    .map(|(_, n)| *n)
                    .max()
                    .unwrap_or(0);
                let count = count.max(passage_count);
                (count > 0).then_some((m["memory_id"].as_str().unwrap_or(""), count))
            })
            .collect();
        lexical.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let lexical: BTreeMap<_, _> = lexical
            .iter()
            .enumerate()
            .map(|(rank, (id, _))| (*id, 1.0 / (61.0 + rank as f64)))
            .collect();
        let mut ranked: Vec<_> = sources
            .memories
            .iter()
            .filter_map(|m| {
                let id = m["memory_id"].as_str().unwrap_or("");
                let work = m["work_id"].as_str().unwrap_or("");
                let score = lexical.get(id).copied().unwrap_or(0.0)
                    + semantic_scores
                        .get(id)
                        .copied()
                        .unwrap_or(0.0)
                        .max(semantic_scores.get(work).copied().unwrap_or(0.0));
                (score > 0.0).then_some((m.clone(), score))
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| a.0["memory_id"].as_str().cmp(&b.0["memory_id"].as_str()))
        });
        let graph_available = graph_links.is_some();
        let mut expanded = std::collections::BTreeSet::new();
        if let Some(links) = graph_links {
            let links: Vec<_> = links
                .into_iter()
                .filter(|(a, b)| current_keys.contains(a) && current_keys.contains(b))
                .collect();
            let mut reached: std::collections::BTreeSet<String> = ranked
                .iter()
                .take(options.limit)
                .filter_map(|(m, _)| {
                    Some(format!(
                        "{}:{}",
                        m["origin"].as_str()?,
                        m["memory_id"].as_str()?
                    ))
                })
                .collect();
            let mut frontier = reached.clone();
            for _ in 0..options.evidence_hops {
                let mut next = std::collections::BTreeSet::new();
                for (a, b) in &links {
                    if frontier.contains(a) && !reached.contains(b) {
                        next.insert(b.clone());
                    }
                    if frontier.contains(b) && !reached.contains(a) {
                        next.insert(a.clone());
                    }
                }
                reached.extend(next.iter().cloned());
                frontier = next;
            }
            for memory in &sources.memories {
                let key = format!(
                    "{}:{}",
                    memory["origin"].as_str().unwrap_or(""),
                    memory["memory_id"].as_str().unwrap_or("")
                );
                if reached.contains(&key)
                    && !ranked
                        .iter()
                        .any(|(m, _)| m["memory_id"] == memory["memory_id"])
                {
                    expanded.insert(memory["memory_id"].as_str().unwrap_or("").to_owned());
                    ranked.push((memory.clone(), 0.0));
                }
            }
        }
        let mut items: Vec<_> = ranked
            .into_iter()
            .take(options.limit)
            .map(|(m, _)| m)
            .collect();
        for m in &mut items {
            let id = m["memory_id"].as_str().unwrap_or("");
            m["retrieval_reason"] = json!(if expanded.contains(id) {
                "graph_evidence"
            } else {
                "direct_match"
            });
            m["graph_node"] = json!(format!(
                "{}:{}",
                m["origin"].as_str().unwrap_or(""),
                m["memory_id"].as_str().unwrap_or("")
            ));
        }
        for memory in &mut items {
            if let Some(work) = memory["work_id"].as_str() {
                let mut ids: Vec<String> = lexical_passages
                    .iter()
                    .filter(|(p, _)| p.source_id == work)
                    .take(2)
                    .map(|(p, _)| p.id.clone())
                    .collect();
                for passage_id in hits
                    .iter()
                    .filter(|h| {
                        h.passage.kind == ContentKind::Document && h.passage.source_id == work
                    })
                    .map(|h| h.passage.id.clone())
                {
                    if ids.len() >= 2 {
                        break;
                    }
                    if !ids.contains(&passage_id) {
                        ids.push(passage_id);
                    }
                }
                memory["excerpts"] =
                    Value::Array(Self::recall_excerpts(&mut tx, memory, &ids).await?);
            }
        }
        tx.commit().await?;
        Ok(
            json!({"items": items, "retrieval": if available {"hybrid_rrf"} else {"bounded_lexical"}, "semantic_available": available, "semantic_status": if fresh {"available"} else if available {"stale"} else {"unavailable"}, "limit": options.limit, "evidence_hops": options.evidence_hops, "graph_available": graph_available}),
        )
    }
}
