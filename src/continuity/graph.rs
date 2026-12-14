//! Per-life Grafeo projection. Immutable snapshots are replaceable derived state.
use super::*;
use grafeo::{EdgeId, GrafeoDB, NodeId, Value as GValue};
use std::collections::HashMap;

const RULE: &str = "graph-v2";
impl From<grafeo::Error> for Error {
    fn from(_: grafeo::Error) -> Self {
        Self::Projection
    }
}
struct Projection {
    db: GrafeoDB,
    owner: String,
    sequence: i64,
    event_id: String,
    meta: NodeId,
    nodes: BTreeMap<String, NodeId>,
}
impl Projection {
    fn new(owner: &str) -> Result<Self> {
        let db = GrafeoDB::new_in_memory();
        let meta = db.create_node_with_props(
            &["Projection"],
            [
                ("owner", GValue::from(owner)),
                ("rule", GValue::from(RULE)),
                ("sequence", GValue::from(0_i64)),
                ("event_id", GValue::from("")),
            ],
        )?;
        Ok(Self {
            db,
            owner: owner.into(),
            sequence: 0,
            event_id: String::new(),
            meta,
            nodes: BTreeMap::new(),
        })
    }
    fn load(path: &Path, owner: &str, writable: bool) -> Result<Self> {
        let disk = GrafeoDB::open_read_only(path)?;
        let rows = disk.execute(
            "MATCH (p:Projection) RETURN id(p), p.owner, p.rule, p.sequence, p.event_id",
        )?;
        if rows.rows().len() != 1 {
            return Err(Error::Projection);
        }
        let row = &rows.rows()[0];
        if row[1].as_str() != Some(owner) || row[2].as_str() != Some(RULE) {
            return Err(Error::Projection);
        }
        let meta = NodeId(row[0].as_int64().ok_or(Error::Projection)? as u64);
        let sequence = row[3].as_int64().ok_or(Error::Projection)?;
        let event_id = row[4].as_str().ok_or(Error::Projection)?.to_owned();
        let db = if writable { disk.to_memory()? } else { disk };
        let mut nodes = BTreeMap::new();
        if writable {
            for row in db.execute("MATCH (n:Entity) RETURN n.key, id(n)")?.rows() {
                nodes.insert(
                    row[0].as_str().ok_or(Error::Projection)?.to_owned(),
                    NodeId(row[1].as_int64().ok_or(Error::Projection)? as u64),
                );
            }
        }
        Ok(Self {
            db,
            owner: owner.into(),
            sequence,
            event_id,
            meta,
            nodes,
        })
    }
    fn node(&mut self, key: String, kind: &str, data: Value, event: &Event) -> Result<NodeId> {
        if let Some(id) = self.nodes.get(&key) {
            return Ok(*id);
        }
        let data = json!({"id": key, "kind": kind, "owner": self.owner, "source_event_id": event.id,
            "valid_from": event.sequence, "active_ms": event.active_ms, "data": data});
        let id = self.db.create_node_with_props(
            &["Entity"],
            [
                ("key", GValue::from(key.clone())),
                ("kind", GValue::from(kind)),
                ("valid_from", GValue::from(event.sequence)),
                ("data", GValue::from(data.to_string())),
            ],
        )?;
        self.nodes.insert(key, id);
        Ok(id)
    }
    fn link(&self, from: NodeId, to: NodeId, kind: &str, group: &str, event: &Event) -> Result<()> {
        self.link_data(from, to, kind, group, event, Value::Null)
    }
    fn link_data(
        &self,
        from: NodeId,
        to: NodeId,
        kind: &str,
        group: &str,
        event: &Event,
        details: Value,
    ) -> Result<()> {
        let source = self.db.get_node(from)?.ok_or(Error::Projection)?;
        let target = self.db.get_node(to)?.ok_or(Error::Projection)?;
        let mut data = json!({"id": format!("{}:{}:{}:{}", event.id, kind, from.0, to.0), "kind": kind,
            "from": source.get_property("key").and_then(GValue::as_str).ok_or(Error::Projection)?,
            "to": target.get_property("key").and_then(GValue::as_str).ok_or(Error::Projection)?,
            "owner": self.owner, "source_event_id": event.id, "valid_from": event.sequence, "valid_to": Value::Null});
        if !details.is_null() {
            data["judgment"] = details;
        }
        self.db.create_edge_with_props(
            from,
            to,
            kind,
            [
                ("edge_scope", GValue::from(group)),
                ("valid_from", GValue::from(event.sequence)),
                ("valid_to", GValue::from(-1_i64)),
                ("data", GValue::from(data.to_string())),
            ],
        )?;
        Ok(())
    }
    fn close_group(&self, group: &str, at: i64) -> Result<()> {
        let rows = self.db.execute_with_params(
            "MATCH ()-[r]->() WHERE r.edge_scope = $scope AND r.valid_to < 0 RETURN id(r)",
            HashMap::from([("scope".into(), GValue::from(group))]),
        )?;
        for row in rows.rows() {
            self.db.set_edge_property(
                EdgeId(row[0].as_int64().ok_or(Error::Projection)? as u64),
                "valid_to",
                GValue::from(at),
            )?;
        }
        Ok(())
    }
    fn referenced(&self, key: &str) -> Result<NodeId> {
        self.nodes.get(key).copied().ok_or(Error::Projection)
    }
    fn apply(&mut self, event: &Event) -> Result<()> {
        if event.life_id != self.owner || event.sequence != self.sequence + 1 {
            return Err(Error::Projection);
        }
        let life = self.node(format!("life:{}", self.owner), "life", json!({}), event)?;
        let p = &event.payload;
        let text = |key: &str| -> Result<&str> { p[key].as_str().ok_or(Error::Projection) };
        match event.kind.as_str() {
            "created" => {
                let person = self.node(
                    format!("person:{}", text("creator_id")?),
                    "person",
                    json!({"participant_id": text("creator_id")?}),
                    event,
                )?;
                self.link(life, person, "CREATED_BY", "", event)?;
            }
            "relationship_initialized" | "relationship_appraised" => {
                let participant = text("participant_id")?;
                let person = self.node(
                    format!("person:{participant}"),
                    "person",
                    json!({"participant_id":participant}),
                    event,
                )?;
                for (field, kind) in [
                    ("trust", "TRUSTS"),
                    ("affection", "AFFECTION"),
                    ("attachment", "ATTACHMENT"),
                ] {
                    let value = p[field].as_f64().ok_or(Error::Projection)?;
                    let group = format!("relationship:{field}:{participant}");
                    self.close_group(&group, event.sequence)?;
                    self.link_data(life, person, kind, &group, event, json!({"value":value,"evidence":p["evidence"],"origin":p["origin"],"rule_version":p["rule_version"],"independent_evidence":false}))?;
                }
            }
            "contact_boundary_changed" | "contact_mute_changed" => {
                let owner = text("owner_id")?;
                let peer = text("peer_id")?;
                let is_mute = event.kind == "contact_mute_changed";
                let relation = if is_mute { "MUTES" } else { "BLOCKS" };
                let group = format!("{}:{owner}:{peer}", if is_mute { "mute" } else { "block" });
                self.close_group(&group, event.sequence)?;
                if p[if is_mute { "muted" } else { "blocked" }]
                    .as_bool()
                    .ok_or(Error::Projection)?
                {
                    let key = |id: &str| {
                        if id == self.owner {
                            format!("life:{id}")
                        } else {
                            format!("person:{id}")
                        }
                    };
                    self.link(
                        self.referenced(&key(owner))?,
                        self.referenced(&key(peer))?,
                        relation,
                        &group,
                        event,
                    )?;
                }
            }
            "introduction_received" => {
                self.node(
                    format!("person:{}", text("peer_id")?),
                    "person",
                    json!({"display_name":p["peer_name"],"contact_kind":"replicant"}),
                    event,
                )?;
                let invitation = self.node(
                    format!("invitation:{}", text("invitation_id")?),
                    "invitation",
                    json!({"introduction":p,"independent_evidence":false}),
                    event,
                )?;
                self.link(
                    life,
                    invitation,
                    "INVITED",
                    &format!("invitation:{}", text("invitation_id")?),
                    event,
                )?;
            }
            "introduction_response" if p["status"] == "declined" => {
                self.close_group(
                    &format!("invitation:{}", text("invitation_id")?),
                    event.sequence,
                )?;
            }
            "introduction_closed" => {
                self.close_group(
                    &format!("invitation:{}", text("invitation_id")?),
                    event.sequence,
                )?;
            }
            "acquaintance_established" => {
                self.close_group(&format!("invitation:{}", text("route_id")?), event.sequence)?;
                let peer = self.node(
                    format!("person:{}", text("peer_id")?),
                    "person",
                    json!({"display_name":p["display_name"],"contact_kind":"replicant"}),
                    event,
                )?;
                let group = format!("known:{}", text("peer_id")?);
                self.close_group(&group, event.sequence)?;
                self.link(life, peer, "KNOWS", &group, event)?;
            }
            "acquaintance_revoked" => {
                self.close_group(&format!("known:{}", text("peer_id")?), event.sequence)?;
            }
            "work_granted" => {
                let work = self.node(
                    format!("work:{}", text("work_id")?),
                    "work",
                    json!({"work_id": p["work_id"], "revision": p["revision"]}),
                    event,
                )?;
                let group = format!("access:{}", text("work_id")?);
                self.close_group(&group, event.sequence)?;
                self.link(life, work, "ACCESS_TO", &group, event)?;
            }
            "work_revoked" => {
                self.close_group(&format!("access:{}", text("work_id")?), event.sequence)?;
            }
            "work_read" => {
                let episode = self.node(
                    format!("encounter:{}", text("encounter_id")?),
                    "encounter",
                    p.clone(),
                    event,
                )?;
                self.link(life, episode, "EXPERIENCED", "", event)?;
                self.link(
                    episode,
                    self.referenced(&format!("work:{}", text("work_id")?))?,
                    "ABOUT",
                    "",
                    event,
                )?;
            }
            "opinion_recorded" => {
                let opinion = self.node(
                    format!("opinion:{}", text("opinion_id")?),
                    "opinion",
                    p.clone(),
                    event,
                )?;
                let group = format!("opinion:{}", text("work_id")?);
                self.close_group(&group, event.sequence)?;
                self.link(life, opinion, "EXPRESSES", &group, event)?;
                self.link(
                    opinion,
                    self.referenced(&format!("work:{}", text("work_id")?))?,
                    "ABOUT",
                    "",
                    event,
                )?;
                self.link(
                    opinion,
                    self.referenced(&format!("encounter:{}", text("encounter_id")?))?,
                    "SUPPORTED_BY",
                    "",
                    event,
                )?;
            }
            "reflection_recorded" | "dream_recorded" => {
                let (key, kind, data) = if event.kind == "reflection_recorded" {
                    (
                        format!("reflection:{}", text("reflection_id")?),
                        "reflection",
                        p.clone(),
                    )
                } else {
                    (
                        format!("dream:{}", event.cause),
                        "dream",
                        json!({"remembered": p["remembered"], "origin": "dream", "independent_evidence": false}),
                    )
                };
                let node = self.node(key, kind, data, event)?;
                self.link(life, node, "AUTHORED", "", event)?;
                for id in p["evidence_ids"].as_array().ok_or(Error::Projection)? {
                    self.link(
                        node,
                        self.referenced(&format!(
                            "encounter:{}",
                            id.as_str().ok_or(Error::Projection)?
                        ))?,
                        "DERIVED_FROM",
                        "",
                        event,
                    )?;
                }
            }
            "goal_created" => {
                let goal = self.node(
                    format!("goal:{}", text("goal_id")?),
                    "goal",
                    p.clone(),
                    event,
                )?;
                self.link(
                    life,
                    goal,
                    "PURSUES",
                    &format!("goal:{}", text("goal_id")?),
                    event,
                )?;
                self.link(
                    goal,
                    self.referenced(&format!("encounter:{}", text("source_encounter_id")?))?,
                    "SUPPORTED_BY",
                    "",
                    event,
                )?;
            }
            "goal_closed" => {
                self.close_group(&format!("goal:{}", text("goal_id")?), event.sequence)?;
                let outcome = self.node(
                    format!("outcome:{}", event.id),
                    "goal_outcome",
                    p.clone(),
                    event,
                )?;
                self.link(
                    outcome,
                    self.referenced(&format!("goal:{}", text("goal_id")?))?,
                    "RESOLVES",
                    "",
                    event,
                )?;
            }
            "draft_revision_created" => {
                let draft = self.node(
                    format!("draft:{}", text("revision")?),
                    "draft_revision",
                    p.clone(),
                    event,
                )?;
                self.link(life, draft, "AUTHORED", "", event)?;
                if let Some(parent) = p["parent_revision"].as_str() {
                    self.link(
                        draft,
                        self.referenced(&format!("draft:{parent}"))?,
                        "REVISES",
                        "",
                        event,
                    )?;
                }
                for source in p["inspirations"].as_array().ok_or(Error::Projection)? {
                    let key = format!(
                        "{}:{}",
                        source["kind"].as_str().ok_or(Error::Projection)?,
                        source["id"].as_str().ok_or(Error::Projection)?
                    );
                    self.link(draft, self.referenced(&key)?, "INSPIRED_BY", "", event)?;
                }
            }
            "development_consolidated" => {
                let change = self.node(
                    format!("development:{}", event.id),
                    "development",
                    p.clone(),
                    event,
                )?;
                self.link(life, change, "CONSOLIDATED", "", event)?;
                for (field, kind) in [
                    ("supporting", "SUPPORTED_BY"),
                    ("conflicting", "DISPUTED_BY"),
                ] {
                    for id in p[field].as_array().ok_or(Error::Projection)? {
                        self.link(
                            change,
                            self.referenced(&format!(
                                "encounter:{}",
                                id.as_str().ok_or(Error::Projection)?
                            ))?,
                            kind,
                            "",
                            event,
                        )?;
                    }
                }
            }
            "memory_reviewed" => {
                let review = self.node(
                    format!("review:{}", event.id),
                    "memory_review",
                    p.clone(),
                    event,
                )?;
                self.link(
                    review,
                    self.referenced(&format!("encounter:{}", text("encounter_id")?))?,
                    "REVIEWS",
                    "",
                    event,
                )?;
            }
            _ => {}
        }
        self.sequence = event.sequence;
        self.event_id = event.id.clone();
        self.db
            .set_node_property(self.meta, "sequence", GValue::from(self.sequence))?;
        self.db
            .set_node_property(self.meta, "event_id", GValue::from(self.event_id.clone()))?;
        Ok(())
    }
    fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().ok_or(Error::Projection)?;
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let temp = dir.join(format!(".snapshot-{}.grafeo", Uuid::new_v4()));
        self.db.save(&temp)?;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::File::open(&temp)?.sync_all()?;
        std::fs::rename(&temp, path)?;
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    }
    fn view(&self, node: Option<&str>, at: i64) -> Result<Value> {
        if at < 0 || at > self.sequence {
            return Err(Error::Conflict);
        }
        let params = HashMap::from([
            ("at".into(), GValue::from(at)),
            ("key".into(), GValue::from(node.unwrap_or(""))),
        ]);
        let rows = self.db.execute_with_params("MATCH (a:Entity)-[r]->(b:Entity) WHERE r.valid_from <= $at AND (r.valid_to < 0 OR $at < r.valid_to) AND ($key = '' OR a.key = $key OR b.key = $key) RETURN r.data, r.valid_to ORDER BY r.valid_from LIMIT 201", params)?;
        let truncated_edges = rows.rows().len() > 200;
        let mut edges = Vec::new();
        let mut keys = std::collections::BTreeSet::new();
        if let Some(node) = node {
            keys.insert(node.to_owned());
        }
        for row in rows.rows().iter().take(200) {
            let mut edge: Value = serde_json::from_str(row[0].as_str().ok_or(Error::Projection)?)?;
            let end = row[1].as_int64().ok_or(Error::Projection)?;
            edge["valid_to"] = if end < 0 { Value::Null } else { json!(end) };
            keys.insert(edge["from"].as_str().ok_or(Error::Projection)?.to_owned());
            keys.insert(edge["to"].as_str().ok_or(Error::Projection)?.to_owned());
            edges.push(edge);
        }
        let mut nodes = Vec::new();
        // Native read-only query; no client-provided query text is executed.
        let rows = self.db.execute_with_params(
            "MATCH (n:Entity) WHERE n.valid_from <= $at AND ($all = true OR n.key IN $keys) RETURN n.key, n.data ORDER BY n.key LIMIT 101",
            HashMap::from([("at".into(), GValue::from(at)), ("all".into(), GValue::from(node.is_none())),
                ("keys".into(), GValue::from(keys.into_iter().collect::<Vec<_>>()))]))?;
        for row in rows.rows() {
            nodes.push(serde_json::from_str::<Value>(
                row[1].as_str().ok_or(Error::Projection)?,
            )?);
            if nodes.len() > 100 {
                break;
            }
        }
        let truncated_nodes = nodes.len() > 100;
        nodes.truncate(100);
        Ok(
            json!({"nodes": nodes, "edges": edges, "as_of_sequence": at, "projected_sequence": self.sequence,
            "rule_version": RULE, "truncated": truncated_nodes || truncated_edges, "semantic_available": false}),
        )
    }
}

impl Store {
    pub(super) async fn recall_graph_links(
        &self,
        id: &str,
        keys: std::collections::BTreeSet<String>,
    ) -> Result<Vec<(String, String)>> {
        if keys.len() > 640 {
            return Err(Error::Invalid);
        }
        let path = self.graph_path(id);
        let owner = id.to_owned();
        let graph = tokio::task::spawn_blocking(move || Projection::load(&path, &owner, false))
            .await
            .map_err(|_| Error::Projection)??;
        Self::validate_graph_tail(&self.pool(id).await?, &graph).await?;
        tokio::task::spawn_blocking(move|| {
            let rows=graph.db.execute_with_params("MATCH (a:Entity)-[r]->(b:Entity) WHERE a.key IN $keys AND b.key IN $keys AND r.valid_to < 0 RETURN a.key, b.key, r.data ORDER BY a.key, b.key LIMIT 2049",HashMap::from([("keys".into(),GValue::from(keys.iter().cloned().collect::<Vec<_>>()))]))?;
            if rows.rows().len()>2048{return Err(Error::Overloaded);}
            let mut links=Vec::new();
            for row in rows.rows(){
                let a=row[0].as_str().ok_or(Error::Projection)?;let b=row[1].as_str().ok_or(Error::Projection)?;
                let data:Value=serde_json::from_str(row[2].as_str().ok_or(Error::Projection)?)?;
                if data["owner"].as_str()!=Some(graph.owner.as_str()) || data["from"].as_str()!=Some(a) || data["to"].as_str()!=Some(b) {return Err(Error::Projection);}
                if matches!(data["kind"].as_str(),Some("ABOUT"|"SUPPORTED_BY"|"DERIVED_FROM")) {links.push((a.into(),b.into()));}
            }
            Ok(links)
        }).await.map_err(|_|Error::Projection)?
    }
    fn graph_path(&self, id: &str) -> PathBuf {
        self.root
            .join("lives")
            .join(id)
            .join("graph")
            .join("projection.grafeo")
    }
    async fn validate_graph_tail(pool: &SqlitePool, graph: &Projection) -> Result<()> {
        if graph.sequence == 0 && graph.event_id.is_empty() {
            return Ok(());
        }
        let id: Option<String> =
            sqlx::query_scalar("SELECT event_id FROM events WHERE event_seq = ?")
                .bind(graph.sequence)
                .fetch_optional(pool)
                .await?;
        if id.as_deref() != Some(&graph.event_id) {
            return Err(Error::Projection);
        }
        Ok(())
    }
    async fn graph_batch(&self, id: &str, rebuild: bool, target: Option<i64>) -> Result<i64> {
        let pool = self.pool(id).await?;
        let path = self.graph_path(id);
        let owner = id.to_owned();
        let load_path = path.clone();
        let mut graph = tokio::task::spawn_blocking(move || {
            if rebuild || !load_path.exists() {
                Projection::new(&owner)
            } else {
                Projection::load(&load_path, &owner, true)
            }
        })
        .await
        .map_err(|_| Error::Projection)??;
        Self::validate_graph_tail(&pool, &graph).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let target = target.unwrap_or(life.sequence).min(life.sequence);
        let rows = sqlx::query("SELECT * FROM events WHERE event_seq > ? AND event_seq <= ? ORDER BY event_seq LIMIT 100")
            .bind(graph.sequence).bind(target).fetch_all(&mut *tx).await?;
        let mut events = Vec::new();
        for r in rows {
            events.push(Event {
                id: r.get("event_id"),
                life_id: id.into(),
                sequence: r.get("event_seq"),
                observed_at: r.get("observed_at"),
                active_ms: r.get("active_ms"),
                schema_version: r.get("schema_version"),
                cause: r.get("cause_id"),
                correlation_id: r.get("correlation_id"),
                audience: r.get("audience"),
                kind: r.get("event_kind"),
                payload: serde_json::from_str(r.get("payload"))?,
            });
        }
        tx.commit().await?;
        let (sequence, event_id) = tokio::task::spawn_blocking(move || -> Result<_> {
            let changed = rebuild || !events.is_empty();
            for event in events {
                graph.apply(&event)?;
            }
            if changed {
                graph.save(&path)?;
            }
            Ok((graph.sequence, graph.event_id))
        })
        .await
        .map_err(|_| Error::Projection)??;
        sqlx::query("INSERT INTO graph_checkpoint (life_id, event_seq, event_id, rule_version) SELECT life_id, ?, ?, ? FROM lifecycle WHERE epoch = ? AND lifecycle_status != 'removed' ON CONFLICT(life_id) DO UPDATE SET event_seq = excluded.event_seq, event_id = excluded.event_id, rule_version = excluded.rule_version, last_error = NULL")
            .bind(sequence).bind(event_id).bind(RULE).bind(life.epoch).execute(&pool).await?;
        Ok(sequence)
    }
    pub async fn project_graphs(&self) -> Result<()> {
        let _guard = self.graph_lock.lock().await;
        let pools = self.lives.read().await.clone();
        for (id, pool) in pools {
            let row = sqlx::query("SELECT lifecycle_status, epoch, event_seq, COALESCE((SELECT event_seq FROM graph_checkpoint), -1) AS projected, (SELECT last_error FROM graph_checkpoint) AS last_error FROM lifecycle").fetch_one(&pool).await?;
            if row.get::<String, _>("lifecycle_status") == "removed" {
                continue;
            }
            if row.get::<i64, _>("event_seq") == row.get::<i64, _>("projected")
                && row.get::<Option<String>, _>("last_error").is_none()
                && self.graph_path(&id).exists()
            {
                continue;
            }
            if self.graph_batch(&id, false, None).await.is_err() {
                sqlx::query("INSERT INTO graph_checkpoint (life_id, event_seq, event_id, rule_version, last_error) SELECT life_id, 0, '', ?, 'projection_unavailable' FROM lifecycle WHERE epoch = ? AND lifecycle_status != 'removed' ON CONFLICT(life_id) DO UPDATE SET last_error = 'projection_unavailable'")
                    .bind(RULE).bind(row.get::<i64,_>("epoch")).execute(&pool).await?;
            }
        }
        Ok(())
    }
    pub async fn rebuild_graph(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let pool = self.pool(id).await?;
        let life = Self::snapshot(&pool).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let _guard = self.graph_lock.lock().await;
        let mut sequence = self.graph_batch(id, true, Some(life.sequence)).await?;
        while sequence < life.sequence {
            sequence = self.graph_batch(id, false, Some(life.sequence)).await?;
        }
        Ok(json!({"projected_sequence": sequence, "rule_version": RULE}))
    }
    pub(super) async fn graph_progress(
        tx: &mut Transaction<'_, Sqlite>,
        source: i64,
    ) -> Result<Value> {
        let row = sqlx::query("SELECT event_seq, last_error FROM graph_checkpoint")
            .fetch_optional(&mut **tx)
            .await?;
        let sequence = row.as_ref().map_or(0, |r| r.get::<i64, _>("event_seq"));
        Ok(
            json!({"projected_sequence": sequence, "source_sequence": source, "lag_events": source.saturating_sub(sequence),
            "last_error": row.and_then(|r| r.get::<Option<String>,_>("last_error")), "rule_version": RULE, "recall_backend": "authoritative_sql"}),
        )
    }
    pub async fn inspect_graph(
        &self,
        p: &Principal,
        id: &str,
        node: Option<&str>,
        at: Option<i64>,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        if node.is_some_and(|n| n.len() > 256) {
            return Err(Error::Invalid);
        }
        let pool = self.pool(id).await?;
        let life = Self::snapshot(&pool).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let path = self.graph_path(id);
        if !path.is_file() {
            return Ok(
                json!({"nodes": [], "edges": [], "projected_sequence": 0, "source_sequence": life.sequence, "lag_events": life.sequence, "available": false, "semantic_available": false, "rule_version": RULE}),
            );
        }
        let owner = id.to_owned();
        let graph = tokio::task::spawn_blocking(move || Projection::load(&path, &owner, false))
            .await
            .map_err(|_| Error::Projection)??;
        Self::validate_graph_tail(&pool, &graph).await?;
        let node = node.map(str::to_owned);
        let mut result = tokio::task::spawn_blocking(move || {
            graph.view(node.as_deref(), at.unwrap_or(graph.sequence))
        })
        .await
        .map_err(|_| Error::Projection)??;
        let life = Self::snapshot(&pool).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        result["source_sequence"] = json!(life.sequence);
        result["lag_events"] = json!(
            life.sequence.saturating_sub(
                result["projected_sequence"]
                    .as_i64()
                    .ok_or(Error::Projection)?
            )
        );
        result["available"] = json!(true);
        Ok(result)
    }
}
