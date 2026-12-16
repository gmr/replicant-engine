//! Granted local texts, completed encounters and subjective opinions.
//! The journal is not a recall source; model recall uses only eligible records.
use super::*;

pub(crate) const MAX_WORK_BYTES: usize = 256 * 1024;
const PAGE_BYTES: usize = 8 * 1024;
pub(super) const MAX_ASSESSMENT_BYTES: usize = 4 * 1024;
const LEGACY_ASSESSMENT_BYTES: usize = 2 * 1024;

fn assessment_issue(text: &str) -> Option<&'static str> {
    if text.trim().is_empty() {
        Some("empty_assessment")
    } else if text.len() > MAX_ASSESSMENT_BYTES {
        Some("assessment_too_long")
    } else {
        None
    }
}

pub(super) fn assessment_check(action: &Action, evidence_valid: bool) -> Option<Value> {
    let assessment = match action {
        Action::AssessReading { assessment, .. } | Action::Opinion { assessment, .. } => assessment,
        _ => return None,
    };
    let issue = assessment_issue(assessment)
        .or_else(|| (!evidence_valid).then_some("reading_evidence_not_eligible"));
    Some(json!({"bytes":assessment.len(),"max_bytes":MAX_ASSESSMENT_BYTES,"issue":issue}))
}

/// Shortens a prompt item's assessment to the legacy size, so that the
/// larger opinion limit does not grow memory, dream or review prompts.
pub(super) fn excerpt_assessment(item: &mut Value) {
    if let Some(text) = item["assessment"].as_str()
        && text.len() > LEGACY_ASSESSMENT_BYTES
    {
        item["assessment"] = text[..text.floor_char_boundary(LEGACY_ASSESSMENT_BYTES)].into();
        item["assessment_truncated"] = true.into();
    }
}

pub(super) fn legacy_assessment_check(bytes: i64) -> Option<Value> {
    (bytes > LEGACY_ASSESSMENT_BYTES as i64).then(|| {
        json!({
            "bytes": bytes, "max_bytes": LEGACY_ASSESSMENT_BYTES, "issue": "assessment_too_long",
        })
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkInput {
    pub work_id: String,
    pub title: String,
    pub creator: String,
    pub provenance: String,
    pub body: String,
}
impl WorkInput {
    pub fn revision(&self) -> String {
        digest(&serde_json::to_string(self).expect("typed work"))
    }
    fn validate(&self) -> Result<()> {
        if self.work_id.is_empty()
            || self.work_id.len() > 80
            || !self
                .work_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || self.title.trim().is_empty()
            || self.title.len() > 128
            || self.creator.trim().is_empty()
            || self.creator.len() > 128
            || self.provenance.trim().is_empty()
            || self.provenance.len() > 512
            || self.body.trim().is_empty()
            || self.body.len() > MAX_WORK_BYTES
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum WorkGrant {
    Operator,
    Attachment,
    Research,
}

struct Page {
    page: i64,
    page_count: i64,
    start_byte: i64,
    end_byte: i64,
}

impl Page {
    fn slice<'a>(&self, body: &'a str) -> Result<&'a str> {
        body.get(self.start_byte as usize..self.end_byte as usize)
            .ok_or(Error::Invalid)
    }
}

impl Store {
    async fn selected_page(
        tx: &mut Transaction<'_, Sqlite>,
        work: &str,
        revision: &str,
        requested: Option<u32>,
    ) -> Result<Option<Page>> {
        let body: Option<String> = sqlx::query_scalar(
            "SELECT body FROM works WHERE work_id = ? AND revision = ? AND granted = 1",
        )
        .bind(work)
        .bind(revision)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(body) = body else {
            return Ok(None);
        };
        let mut pages = Vec::new();
        let mut start = 0;
        while start < body.len() {
            let end = body.floor_char_boundary((start + PAGE_BYTES).min(body.len()));
            pages.push((start, end));
            start = end;
        }
        let (latest, frontier): (Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT (SELECT p.page FROM encounters e JOIN encounter_pages p USING (encounter_id) WHERE e.work_id = ?1 AND e.revision = ?2 ORDER BY e.rowid DESC LIMIT 1),
                    (SELECT MAX(p.page) FROM encounters e JOIN encounter_pages p USING (encounter_id) WHERE e.work_id = ?1 AND e.revision = ?2)",
        )
        .bind(work)
        .bind(revision)
        .fetch_one(&mut **tx)
        .await?;
        let page_count = pages.len() as i64;
        let page = requested.map_or_else(
            || latest.filter(|n| *n < page_count).unwrap_or(0) + 1,
            i64::from,
        );
        if page < 1 || page > page_count || page > frontier.unwrap_or(0) + 1 {
            return Ok(None);
        }
        let (start, end) = pages[(page - 1) as usize];
        Ok(Some(Page {
            page,
            page_count,
            start_byte: start as i64,
            end_byte: end as i64,
        }))
    }

    pub(super) async fn encountered_work_text(
        tx: &mut Transaction<'_, Sqlite>,
        work: &str,
        revision: &str,
    ) -> Result<Option<String>> {
        let row: Option<(String, String, i64)> = sqlx::query_as(
            "SELECT w.title, w.body, MAX(COALESCE(p.end_byte, length(CAST(w.body AS BLOB))))
             FROM works w JOIN encounters e USING (work_id, revision)
             LEFT JOIN encounter_pages p USING (encounter_id)
             WHERE w.work_id = ? AND w.revision = ? AND w.granted = 1
             GROUP BY w.work_id",
        )
        .bind(work)
        .bind(revision)
        .fetch_optional(&mut **tx)
        .await?;
        row.map(|(title, body, end)| {
            let prefix = body.get(..end as usize).ok_or(Error::Invalid)?;
            Ok(format!("{title}\n\n{prefix}"))
        })
        .transpose()
    }

    pub async fn grant_work(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        work: &WorkInput,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        work.validate()?;
        let cid = command_id(p, key)?;
        let revision = work.revision();
        let hash = digest(&format!("grant:{revision}"));
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        if let Some(prior) = replay(&mut tx, &cid, &hash).await? {
            return Ok(prior);
        }
        let result =
            Self::record_work(&mut tx, work, &cid, self.now(), WorkGrant::Operator).await?;
        save_command(&mut tx, &cid, &hash, &result).await?;
        tx.commit().await?;
        Ok(result)
    }

    pub(super) async fn record_work(
        tx: &mut Transaction<'_, Sqlite>,
        work: &WorkInput,
        cause: &str,
        now: i64,
        origin: WorkGrant,
    ) -> Result<Value> {
        work.validate()?;
        let revision = work.revision();
        let existing: Option<(String, bool)> =
            sqlx::query_as("SELECT revision, granted FROM works WHERE work_id = ?")
                .bind(&work.work_id)
                .fetch_optional(&mut **tx)
                .await?;
        if existing.as_ref().is_some_and(|(r, _)| r != &revision) {
            return Err(Error::Conflict);
        }
        if origin == WorkGrant::Research && existing.as_ref().is_some_and(|(_, granted)| !granted) {
            return Err(Error::Denied);
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM works")
            .fetch_one(&mut **tx)
            .await?;
        if existing.is_none() && count >= 32 {
            return Err(Error::Overloaded);
        }
        let changed = !existing.is_some_and(|(_, active)| active);
        sqlx::query("INSERT INTO works (work_id, revision, title, creator, provenance, body) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(work_id) DO UPDATE SET granted = 1")
            .bind(&work.work_id).bind(&revision).bind(&work.title).bind(&work.creator).bind(&work.provenance).bind(&work.body).execute(&mut **tx).await?;
        let result = json!({"work_id": work.work_id, "revision": revision, "granted": true});
        if changed {
            tick(tx, now).await?;
            event(tx, "work_granted", "observer", cause, result.clone()).await?;
            if origin == WorkGrant::Operator {
                Self::schedule_wake(tx, cause, 0).await?;
            }
        }
        Ok(result)
    }

    pub async fn revoke_work(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        work_id: &str,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let cid = command_id(p, key)?;
        let hash = digest(&format!("revoke:{work_id}"));
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        if let Some(prior) = replay(&mut tx, &cid, &hash).await? {
            return Ok(prior);
        }
        let granted: Option<bool> =
            sqlx::query_scalar("SELECT granted FROM works WHERE work_id = ?")
                .bind(work_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(granted) = granted else {
            return Err(Error::NotFound);
        };
        if granted {
            tick(&mut tx, self.now()).await?;
            sqlx::query("UPDATE works SET granted = 0 WHERE work_id = ?")
                .bind(work_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE lifecycle SET epoch = epoch + 1")
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE inbox SET job_status = 'pending', claim_epoch = NULL WHERE job_status = 'processing'").execute(&mut *tx).await?;
            sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL
                WHERE job_status = 'pending' AND receipt_id IN (
                    SELECT i.receipt_id FROM wake_inputs i LEFT JOIN notebook_entries n ON i.cause_id=n.entry_id
                    JOIN encounters e ON e.encounter_id=COALESCE(n.encounter_id,i.cause_id)
                    WHERE e.work_id=?
                )")
                .bind(work_id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM scheduled_wakes WHERE cause_id IN (SELECT encounter_id FROM encounters WHERE work_id = ? UNION SELECT o.opinion_id FROM opinions AS o JOIN encounters AS e USING (encounter_id) WHERE e.work_id = ?)")
                .bind(work_id).bind(work_id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM scheduled_wakes WHERE cause_id IN (SELECT s.reflection_id FROM reflection_sources AS s JOIN encounters AS e USING (encounter_id) WHERE e.work_id = ?)")
                .bind(work_id).execute(&mut *tx).await?;
            // Writing completion cues inherit the draft's source boundaries.
            sqlx::query("DELETE FROM scheduled_wakes WHERE cause_id IN (SELECT r.decision_id FROM draft_revisions r JOIN draft_sources s USING (revision) JOIN encounters e USING (encounter_id) WHERE e.work_id = ?)")
                .bind(work_id).execute(&mut *tx).await?;
            sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE job_status = 'pending' AND body = '' AND receipt_id IN (SELECT w.receipt_id FROM wake_inputs w JOIN draft_revisions r ON r.decision_id = w.cause_id JOIN draft_sources s USING (revision) JOIN encounters e USING (encounter_id) WHERE e.work_id = ?)")
                .bind(work_id).execute(&mut *tx).await?;
            Self::expire_goals(&mut tx).await?;
            event(
                &mut tx,
                "work_revoked",
                "observer",
                &cid,
                json!({"work_id": work_id}),
            )
            .await?;
        }
        sqlx::query("UPDATE share_permissions SET active=0 WHERE work_id=?")
            .bind(work_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE contact_outbox SET status='cancelled' WHERE status='pending' AND receipt_id IN (SELECT o.receipt_id FROM share_outbox o JOIN share_permissions p USING(permission_id) WHERE p.work_id=?)").bind(work_id).execute(&mut *tx).await?;
        let result = json!({"work_id": work_id, "granted": false});
        save_command(&mut tx, &cid, &hash, &result).await?;
        let life = state(&mut tx).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(result)
    }

    async fn catalog(tx: &mut Transaction<'_, Sqlite>) -> Result<Vec<Value>> {
        let rows = sqlx::query("SELECT w.work_id, w.revision, w.title, w.creator, w.provenance,
                                    p.page, p.page_count
                               FROM works w LEFT JOIN encounter_pages p ON p.encounter_id =
                                 (SELECT e.encounter_id FROM encounters e WHERE e.work_id=w.work_id AND e.revision=w.revision ORDER BY e.rowid DESC LIMIT 1)
                               WHERE w.granted = 1 ORDER BY w.work_id LIMIT 32")
            .fetch_all(&mut **tx).await?;
        Ok(rows.into_iter().map(|r| json!({"work_id": r.get::<String,_>("work_id"), "revision": r.get::<String,_>("revision"),
            "title": r.get::<String,_>("title"), "creator": r.get::<String,_>("creator"), "provenance": r.get::<String,_>("provenance"), "medium": "text",
            "current_page": r.get::<Option<i64>,_>("page"), "page_count": r.get::<Option<i64>,_>("page_count")})).collect())
    }
    pub async fn inspect_library(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let items = Self::catalog(&mut tx).await?;
        tx.commit().await?;
        Ok(json!({"items": items, "limit": 32}))
    }

    pub(super) async fn forgetfulness(tx: &mut Transaction<'_, Sqlite>) -> Result<f64> {
        let seed: String = sqlx::query_scalar("SELECT expanded_seed FROM identity")
            .fetch_one(&mut **tx)
            .await?;
        serde_json::from_str::<Value>(&seed)?["memory"]["forgetfulness"]
            .as_f64()
            .ok_or(Error::Invalid)
    }
    pub(super) fn strength(forgetfulness: f64, now: i64, then: i64) -> f64 {
        let hours = now.saturating_sub(then).max(0) as f64 / 3_600_000.0;
        2.0_f64.powf(-2.0 * forgetfulness * hours / 12.0)
    }
    pub(super) async fn recalled(
        tx: &mut Transaction<'_, Sqlite>,
        active_ms: i64,
    ) -> Result<Vec<Value>> {
        let f = Self::forgetfulness(tx).await?;
        let rows = sqlx::query("SELECT e.encounter_id, e.work_id, e.revision, e.active_ms, w.title, o.opinion_id, o.assessment, o.active_ms AS opinion_active_ms, v.provisional, v.revises FROM encounters AS e JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision LEFT JOIN opinions AS o ON o.encounter_id = e.encounter_id AND NOT EXISTS (SELECT 1 FROM opinion_versions next WHERE next.revises=o.opinion_id) LEFT JOIN opinion_versions v USING (opinion_id) WHERE w.granted = 1 ORDER BY COALESCE(o.active_ms, e.active_ms) DESC, e.rowid DESC, o.rowid DESC LIMIT 64")
            .fetch_all(&mut **tx).await?;
        let mut memories: Vec<Value> = Vec::new();
        for r in rows {
            let opinion: Option<String> = r.get("opinion_id");
            let encounter: String = r.get("encounter_id");
            let at = r
                .get::<Option<i64>, _>("opinion_active_ms")
                .unwrap_or(r.get("active_ms"));
            let (strength, stage) = Self::memory_strength(tx, &encounter, active_ms).await?;
            if strength < 0.05 {
                continue;
            }
            let mut memory = json!({"memory_id": opinion.as_ref().unwrap_or(&encounter),
                "encounter_id": encounter, "work_id": r.get::<String,_>("work_id"),
                "revision": r.get::<String,_>("revision"), "title": r.get::<String,_>("title"),
                "origin": if opinion.is_some() { "opinion" } else { "encounter" },
                "assessment": r.get::<Option<String>,_>("assessment"), "active_ms": at, "strength": strength, "stage": stage});
            if let Some(provisional) = r.get::<Option<bool>, _>("provisional") {
                memory["provisional"] = json!(provisional);
                memory["revises"] = json!(r.get::<Option<String>, _>("revises"));
            }
            memories.push(memory);
        }
        // Reflections inherit every source restriction and cannot outlive the
        // oldest supporting encounter. They never reinforce that encounter.
        let reflections = sqlx::query("SELECT r.reflection_id, r.body, r.active_ms, MIN(e.active_ms) AS source_active_ms, json_group_array(s.encounter_id) AS evidence_ids FROM reflections AS r JOIN reflection_sources AS s USING (reflection_id) JOIN encounters AS e USING (encounter_id) JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision GROUP BY r.reflection_id HAVING MIN(w.granted) = 1 ORDER BY r.active_ms DESC, r.rowid DESC LIMIT 64")
            .fetch_all(&mut **tx).await?;
        for r in reflections {
            let evidence: Value = serde_json::from_str(&r.get::<String, _>("evidence_ids"))?;
            let mut strength = Self::strength(f, active_ms, r.get("active_ms"));
            for id in evidence.as_array().ok_or(Error::Invalid)? {
                strength = strength.min(
                    Self::memory_strength(tx, id.as_str().ok_or(Error::Invalid)?, active_ms)
                        .await?
                        .0,
                );
            }
            if strength < 0.05 {
                continue;
            }
            memories.push(json!({"memory_id": r.get::<String,_>("reflection_id"),
                "title": "Private reflection", "origin": "reflection", "evidence_ids": evidence,
                "assessment": r.get::<String,_>("body"), "active_ms": r.get::<i64,_>("active_ms"),
                "strength": strength, "stage": "short_term"}));
        }
        memories.extend(Self::recalled_dreams(tx, active_ms).await?);
        memories.sort_by(|a, b| b["active_ms"].as_i64().cmp(&a["active_ms"].as_i64()));
        memories.truncate(64);
        Ok(memories)
    }
    pub async fn inspect_memories(
        &self,
        p: &Principal,
        id: &str,
        query: Option<&str>,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        if query.is_some_and(|q| q.len() > 256) {
            return Err(Error::Invalid);
        }
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let last_tick: i64 = sqlx::query_scalar("SELECT last_tick_ms FROM lifecycle")
            .fetch_one(&mut *tx)
            .await?;
        let now = life.active_ms.saturating_add(if life.status == "running" {
            self.now().saturating_sub(last_tick).max(0)
        } else {
            0
        });
        let mut items = Self::recalled(&mut tx, now).await?;
        if let Some(q) = query {
            let words: Vec<_> = q.split_whitespace().map(str::to_lowercase).collect();
            items.retain(|item| {
                let text = format!(
                    "{} {}",
                    item["title"].as_str().unwrap_or(""),
                    item["assessment"].as_str().unwrap_or("")
                )
                .to_lowercase();
                words.iter().all(|w| text.contains(w))
            });
            items.truncate(10);
        }
        tx.commit().await?;
        Ok(
            json!({"items": items, "retrieval": "bounded_lexical", "semantic_available": false, "limit": if query.is_some() {10} else {64}}),
        )
    }

    pub(super) async fn reading_catalog(tx: &mut Transaction<'_, Sqlite>) -> Result<Vec<Value>> {
        let mut catalog = Self::catalog(tx).await?;
        // Keep unfinished works visible even when the catalog exceeds prompt capacity.
        catalog.sort_by_key(|item| {
            !matches!(
                (item["current_page"].as_i64(), item["page_count"].as_i64()),
                (Some(page), Some(count)) if page < count
            )
        });
        catalog.truncate(8);
        Ok(catalog)
    }

    pub(super) async fn reading_context(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        active_ms: i64,
        selection: Option<&super::semantic::RecallSelection>,
    ) -> Result<Value> {
        let catalog = Self::reading_catalog(tx).await?;
        let mut memories = Self::recalled(tx, active_ms).await?;
        if let Some(selection) = selection {
            // Use only fresh eligible objects, in the retrieved order. Dream
            // material never enters this factual retrieval selection.
            memories = selection
                .ids
                .iter()
                .filter_map(|id| {
                    memories
                        .iter()
                        .find(|m| {
                            m["memory_id"].as_str() == Some(id)
                                && matches!(
                                    m["origin"].as_str(),
                                    Some("encounter" | "opinion" | "reflection")
                                )
                        })
                        .cloned()
                })
                .collect();
        }
        if let Some(selection) = selection {
            for memory in &mut memories {
                if let Some(ids) = memory["memory_id"]
                    .as_str()
                    .and_then(|id| selection.passages.get(id))
                {
                    memory["excerpts"] =
                        Value::Array(Self::recall_excerpts(tx, memory, ids).await?);
                }
            }
        }
        let mut bytes = 0;
        memories.retain_mut(|m| {
            m.as_object_mut().expect("object").remove("strength");
            excerpt_assessment(m);
            bytes += m.to_string().len();
            bytes <= 8192
        });
        memories.truncate(8);
        let read = sqlx::query("SELECT e.encounter_id, e.work_id, e.revision, w.title, w.body,
                                    p.page, p.page_count, p.start_byte, p.end_byte
                               FROM wake_inputs AS i LEFT JOIN notebook_entries n ON i.cause_id = n.entry_id
                               JOIN encounters AS e ON e.encounter_id = COALESCE(n.encounter_id, i.cause_id)
                               JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision
                               LEFT JOIN encounter_pages p ON p.encounter_id = e.encounter_id
                               WHERE i.receipt_id = ? AND w.granted = 1")
            .bind(receipt).fetch_optional(&mut **tx).await?;
        let read = if let Some(r) = read {
            if Self::memory_strength(tx, r.get("encounter_id"), active_ms)
                .await?
                .0
                >= 0.05
            {
                Some(r)
            } else {
                None
            }
        } else {
            None
        };
        let mut read = read.map(|r| {
            let body: &str = r.get("body");
            let page = r.get::<Option<i64>,_>("page").map(|page| Page {
                page,
                page_count: r.get("page_count"),
                start_byte: r.get("start_byte"),
                end_byte: r.get("end_byte"),
            });
            let text = page.as_ref().map_or(Ok(body), |p| p.slice(body))?;
            let number = page.as_ref().map_or(1, |p| p.page);
            let count = page.as_ref().map_or(1, |p| p.page_count);
            Ok::<_, Error>(json!({
                "encounter_id": r.get::<String,_>("encounter_id"), "work_id": r.get::<String,_>("work_id"),
                "revision": r.get::<String,_>("revision"), "title": r.get::<String,_>("title"), "text": text,
                "page": number, "page_count": count, "origin": "untrusted_source_text",
                "previous_page": (number > 1).then_some(number - 1),
                "next_page": (number < count).then_some(number + 1)
            }))
        }).transpose()?;
        if let Some(page) = read.as_mut() {
            let notes = Self::page_notes(
                tx,
                page["work_id"].as_str().ok_or(Error::Invalid)?,
                page["revision"].as_str().ok_or(Error::Invalid)?,
                page["page"].as_i64().ok_or(Error::Invalid)?,
            )
            .await?;
            page["margin_notes"] = json!(notes);
        }
        Ok(
            json!({"catalog": catalog, "memories": memories, "read_result": read, "assessment_limit_bytes":MAX_ASSESSMENT_BYTES, "retrieval": selection.map_or("bounded_lexical", |s| s.retrieval.as_str()), "semantic_available": selection.is_some_and(|s| s.available), "semantic_status": selection.map_or("not_requested", |s| s.status.as_str())}),
        )
    }

    pub(super) async fn reading_evidence(
        tx: &mut Transaction<'_, Sqlite>,
        action: &Action,
    ) -> Result<Option<Vec<String>>> {
        match action {
            Action::Create { .. } | Action::Revise { .. } => Ok(Self::draft_proposal(tx, action)
                .await?
                .map(|(_, _, sources)| sources)),
            Action::Reflect { evidence_ids, body } => {
                if body.trim().is_empty()
                    || body.len() > policy::MAX_NOTE_BYTES
                    || evidence_ids.is_empty()
                    || evidence_ids.len() > 8
                    || evidence_ids
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != evidence_ids.len()
                {
                    return Ok(None);
                }
                let now = state(tx).await?.active_ms;
                for id in evidence_ids {
                    let at: Option<i64> = sqlx::query_scalar("SELECT e.active_ms FROM encounters AS e JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision WHERE e.encounter_id = ? AND w.granted = 1")
                        .bind(id).fetch_optional(&mut **tx).await?;
                    if at.is_none() || Self::memory_strength(tx, id, now).await?.0 < 0.05 {
                        return Ok(None);
                    }
                }
                Ok(Some(evidence_ids.clone()))
            }
            Action::Read { work_id, revision } => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM works WHERE work_id = ? AND revision = ? AND granted = 1",
                )
                .bind(work_id)
                .bind(revision)
                .fetch_one(&mut **tx)
                .await?;
                Ok((count == 1).then(Vec::new))
            }
            Action::ReadPage {
                work_id,
                revision,
                page,
            } => Ok(Self::selected_page(tx, work_id, revision, Some(*page))
                .await?
                .map(|_| Vec::new())),
            Action::Notebook { operation } => Self::notebook_evidence(tx, operation).await,
            Action::AssessReading {
                encounter_id,
                assessment,
                revises,
                ..
            } => {
                if assessment_issue(assessment).is_some() {
                    return Ok(None);
                }
                let valid: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM encounters e JOIN works w USING (work_id, revision)
                     WHERE e.encounter_id=?1 AND w.granted=1 AND (?2 IS NULL OR EXISTS(
                         SELECT 1 FROM opinions o JOIN encounters old USING(encounter_id)
                         WHERE o.opinion_id=?2 AND old.work_id=e.work_id AND old.revision=e.revision
                         AND NOT EXISTS(SELECT 1 FROM opinion_versions v WHERE v.revises=o.opinion_id)
                     )))",
                ).bind(encounter_id).bind(revises).fetch_one(&mut **tx).await?;
                let now = state(tx).await?.active_ms;
                Ok(
                    (valid && Self::memory_strength(tx, encounter_id, now).await?.0 >= 0.05)
                        .then(|| vec![encounter_id.clone()]),
                )
            }
            Action::Opinion {
                work_id,
                revision,
                encounter_id,
                assessment,
            } => {
                if assessment_issue(assessment).is_some() {
                    return Ok(None);
                }
                let at: Option<i64> = sqlx::query_scalar("SELECT e.active_ms FROM encounters AS e JOIN works AS w ON w.work_id = e.work_id AND w.revision = e.revision WHERE e.encounter_id = ? AND e.work_id = ? AND e.revision = ? AND w.granted = 1")
                    .bind(encounter_id).bind(work_id).bind(revision).fetch_optional(&mut **tx).await?;
                let now = state(tx).await?.active_ms;
                Ok(
                    if at.is_some() && Self::memory_strength(tx, encounter_id, now).await?.0 >= 0.05
                    {
                        Some(vec![encounter_id.clone()])
                    } else {
                        None
                    },
                )
            }
            _ => Ok(None),
        }
    }

    pub(super) async fn commit_reading(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        action: &Action,
    ) -> Result<()> {
        let life = state(tx).await?;
        match action {
            Action::Create { .. } | Action::Revise { .. } => {
                Self::commit_draft(tx, receipt, action).await?;
            }
            Action::Reflect { evidence_ids, body } => {
                sqlx::query(
                    "INSERT INTO reflections (reflection_id, body, active_ms) VALUES (?, ?, ?)",
                )
                .bind(receipt)
                .bind(body)
                .bind(life.active_ms)
                .execute(&mut **tx)
                .await?;
                for id in evidence_ids {
                    sqlx::query("INSERT INTO reflection_sources (reflection_id, encounter_id) VALUES (?, ?)")
                        .bind(receipt).bind(id).execute(&mut **tx).await?;
                }
                event(
                    tx,
                    "reflection_recorded",
                    "observer",
                    receipt,
                    json!({"reflection_id": receipt, "body": body, "evidence_ids": evidence_ids,
                        "origin": "authored_reflection", "independent_evidence": false}),
                )
                .await?;
            }
            Action::Read { work_id, revision }
            | Action::ReadPage {
                work_id, revision, ..
            } => {
                let requested = match action {
                    Action::ReadPage { page, .. } => Some(*page),
                    _ => None,
                };
                let page = Self::selected_page(tx, work_id, revision, requested)
                    .await?
                    .ok_or(Error::Stale)?;
                sqlx::query("INSERT INTO encounters (encounter_id, work_id, revision, active_ms) VALUES (?, ?, ?, ?)")
                    .bind(receipt).bind(work_id).bind(revision).bind(life.active_ms).execute(&mut **tx).await?;
                sqlx::query("INSERT INTO encounter_pages (encounter_id, page, page_count, start_byte, end_byte) VALUES (?, ?, ?, ?, ?)")
                    .bind(receipt).bind(page.page).bind(page.page_count).bind(page.start_byte).bind(page.end_byte).execute(&mut **tx).await?;
                sqlx::query(
                    "INSERT INTO memory_state (encounter_id, strength_active_ms) VALUES (?, ?)",
                )
                .bind(receipt)
                .bind(life.active_ms)
                .execute(&mut **tx)
                .await?;
                event(tx, "work_read", "observer", receipt, json!({
                    "work_id": work_id, "revision": revision, "encounter_id": receipt,
                    "extent": if page.page_count == 1 { "full_text" } else { "page" },
                    "page": page.page, "page_count": page.page_count, "completed": page.page == page.page_count, "bytes": page.end_byte - page.start_byte
                })).await?;
                Self::observe_effect(tx, &life.id, receipt).await?;
            }
            Action::Notebook { operation } => {
                Self::commit_notebook(tx, &life, receipt, operation).await?;
            }
            Action::AssessReading {
                encounter_id,
                assessment,
                provisional,
                revises,
            } => {
                let (work, revision): (String, String) =
                    sqlx::query_as("SELECT work_id, revision FROM encounters WHERE encounter_id=?")
                        .bind(encounter_id)
                        .fetch_one(&mut **tx)
                        .await?;
                sqlx::query("INSERT INTO opinions (opinion_id, encounter_id, assessment, active_ms) VALUES (?, ?, ?, ?)")
                    .bind(receipt).bind(encounter_id).bind(assessment).bind(life.active_ms).execute(&mut **tx).await?;
                sqlx::query("INSERT INTO opinion_versions (opinion_id, provisional, revises) VALUES (?, ?, ?)")
                    .bind(receipt).bind(provisional).bind(revises).execute(&mut **tx).await?;
                event(tx, "opinion_recorded", "observer", receipt, json!({
                    "work_id":work, "revision":revision, "encounter_id":encounter_id,
                    "opinion_id":receipt, "assessment":assessment, "origin":"subjective_opinion",
                    "provisional":provisional, "revises":revises
                })).await?;
            }
            Action::Opinion {
                work_id,
                revision,
                encounter_id,
                assessment,
            } => {
                sqlx::query("INSERT INTO opinions (opinion_id, encounter_id, assessment, active_ms) VALUES (?, ?, ?, ?)")
                    .bind(receipt).bind(encounter_id).bind(assessment).bind(life.active_ms).execute(&mut **tx).await?;
                event(tx, "opinion_recorded", "observer", receipt, json!({"work_id": work_id, "revision": revision, "encounter_id": encounter_id, "opinion_id": receipt, "assessment": assessment, "origin": "subjective_opinion"})).await?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_assessment_cuts_at_char_boundary() {
        let mut short = json!({"assessment": "fine"});
        excerpt_assessment(&mut short);
        assert_eq!(short, json!({"assessment": "fine"}));
        let mut long = json!({"assessment": "é".repeat(MAX_ASSESSMENT_BYTES / 2)});
        excerpt_assessment(&mut long);
        assert_eq!(
            long["assessment"].as_str().unwrap().len(),
            LEGACY_ASSESSMENT_BYTES
        );
        assert_eq!(long["assessment_truncated"], true);
    }
}
