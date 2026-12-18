//! Private immutable writing revisions with inherited source restrictions.
use super::*;
use crate::policy::Inspiration;
use std::collections::BTreeSet;

type DraftProposal = (Option<String>, Vec<Inspiration>, Vec<String>);
pub(super) const MAX_DRAFT_BYTES: usize = 8192;
/// New links in one create or revise. A revision keeps the earlier links.
pub(super) const MAX_NEW_INSPIRATIONS: usize = 8;
impl Store {
    pub(super) async fn draft_proposal(
        tx: &mut Transaction<'_, Sqlite>,
        action: &Action,
    ) -> Result<Option<DraftProposal>> {
        let (title, body, inspirations, parent) = match action {
            Action::Create {
                title,
                body,
                inspirations,
            } => {
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM drafts")
                    .fetch_one(&mut **tx)
                    .await?;
                if count >= 32 {
                    return Ok(None);
                }
                (title, body, inspirations, None)
            }
            Action::Revise {
                draft_id,
                base_revision,
                title,
                body,
                inspirations,
            } => {
                let latest: Option<String> =
                    sqlx::query_scalar("SELECT latest_revision FROM drafts WHERE draft_id = ?")
                        .bind(draft_id)
                        .fetch_optional(&mut **tx)
                        .await?;
                if latest.as_ref() != Some(base_revision) {
                    return Ok(None);
                }
                let count: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM draft_revisions WHERE draft_id = ?")
                        .bind(draft_id)
                        .fetch_one(&mut **tx)
                        .await?;
                if count >= 16 {
                    return Ok(None);
                }
                (title, body, inspirations, Some(base_revision.clone()))
            }
            _ => return Ok(None),
        };
        if title.trim().is_empty()
            || title.len() > 128
            || body.trim().is_empty()
            || body.len() > MAX_DRAFT_BYTES
            || inspirations.len() > MAX_NEW_INSPIRATIONS
            || inspirations.iter().collect::<BTreeSet<_>>().len() != inspirations.len()
        {
            return Ok(None);
        }
        let now = state(tx).await?.active_ms;
        let mut all: BTreeSet<Inspiration> = inspirations.iter().cloned().collect();
        let mut sources: BTreeSet<String> = BTreeSet::new();
        if let Some(parent) = &parent {
            let previous: String =
                sqlx::query_scalar("SELECT inspirations FROM draft_revisions WHERE revision = ?")
                    .bind(parent)
                    .fetch_one(&mut **tx)
                    .await?;
            all.extend(serde_json::from_str::<Vec<Inspiration>>(&previous)?);
            let prior: Vec<String> =
                sqlx::query_scalar("SELECT encounter_id FROM draft_sources WHERE revision = ?")
                    .bind(parent)
                    .fetch_all(&mut **tx)
                    .await?;
            sources.extend(prior);
        }
        let dreams = Self::recalled_dreams(tx, now).await?;
        for inspiration in &all {
            match inspiration {
                Inspiration::Encounter(id) => {
                    sources.insert(id.clone());
                }
                Inspiration::Dream(id) => {
                    let Some(dream) = dreams.iter().find(|d| d["memory_id"] == *id) else {
                        return Ok(None);
                    };
                    sources.extend(serde_json::from_value::<Vec<String>>(
                        dream["evidence_ids"].clone(),
                    )?);
                }
            }
        }
        if all.len() > 32 || sources.len() > 32 {
            return Ok(None);
        }
        for id in &sources {
            let granted: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM encounters e JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE e.encounter_id = ? AND w.granted = 1)")
                .bind(id).fetch_one(&mut **tx).await?;
            if !granted || Self::memory_strength(tx, id, now).await?.0 < 0.05 {
                return Ok(None);
            }
        }
        Ok(Some((
            parent,
            all.into_iter().collect(),
            sources.into_iter().collect(),
        )))
    }

    pub(super) async fn commit_draft(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        action: &Action,
    ) -> Result<()> {
        let (parent, inspirations, sources) = Self::draft_proposal(tx, action)
            .await?
            .ok_or(Error::Invalid)?;
        let (draft_id, title, body) = match action {
            Action::Create { title, body, .. } => (receipt, title, body),
            Action::Revise {
                draft_id,
                title,
                body,
                ..
            } => (draft_id.as_str(), title, body),
            _ => return Err(Error::Invalid),
        };
        let now = state(tx).await?.active_ms;
        let revision = digest(&json!({"draft_id": draft_id, "parent_revision": parent, "title": title, "body": body, "inspirations": inspirations}).to_string());
        if parent.is_none() {
            sqlx::query("INSERT INTO drafts (draft_id, latest_revision, created_active_ms) VALUES (?, ?, ?)")
                .bind(draft_id).bind(&revision).bind(now).execute(&mut **tx).await?;
        }
        sqlx::query("INSERT INTO draft_revisions (revision, draft_id, parent_revision, decision_id, title, body, inspirations, active_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(&revision).bind(draft_id).bind(&parent).bind(receipt).bind(title).bind(body).bind(serde_json::to_string(&inspirations)?).bind(now).execute(&mut **tx).await?;
        for id in sources {
            sqlx::query("INSERT INTO draft_sources (revision, encounter_id) VALUES (?, ?)")
                .bind(&revision)
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
        sqlx::query("UPDATE drafts SET latest_revision = ? WHERE draft_id = ?")
            .bind(&revision)
            .bind(draft_id)
            .execute(&mut **tx)
            .await?;
        event(tx, "draft_revision_created", "observer", receipt, json!({"draft_id": draft_id, "revision": revision,
            "parent_revision": parent, "title": title, "audience": "private", "inspirations": inspirations,
            "origin": "authored_draft", "independent_evidence": false, "rule_version": "draft-v1"})).await?;
        Ok(())
    }

    pub(super) async fn draft_records(
        tx: &mut Transaction<'_, Sqlite>,
        draft: Option<&str>,
        now: Option<i64>,
    ) -> Result<Vec<Value>> {
        let rows = sqlx::query("SELECT r.* FROM draft_revisions r JOIN drafts d USING (draft_id) WHERE (? IS NULL AND r.revision = d.latest_revision) OR r.draft_id = ? ORDER BY r.active_ms DESC, r.rowid DESC LIMIT 32")
            .bind(draft).bind(draft).fetch_all(&mut **tx).await?;
        let dreams = if let Some(now) = now {
            Self::recalled_dreams(tx, now).await?
        } else {
            Vec::new()
        };
        let mut items = Vec::new();
        let mut bytes = 0;
        for r in rows {
            let revision: String = r.get("revision");
            let sources = sqlx::query("SELECT e.encounter_id, w.granted FROM draft_sources d JOIN encounters e USING (encounter_id) JOIN works w ON w.work_id = e.work_id AND w.revision = e.revision WHERE d.revision = ?")
                .bind(&revision).fetch_all(&mut **tx).await?;
            let mut eligible = sources.iter().all(|s| s.get::<bool, _>("granted"));
            if let Some(now) = now {
                for source in &sources {
                    if Self::memory_strength(tx, source.get("encounter_id"), now)
                        .await?
                        .0
                        < 0.05
                    {
                        eligible = false;
                    }
                }
            }
            let inspirations: Vec<Inspiration> = serde_json::from_str(r.get("inspirations"))?;
            if now.is_some() && inspirations.iter().any(|i| matches!(i, Inspiration::Dream(id) if !dreams.iter().any(|d| d["memory_id"] == *id))) {eligible = false;}
            if !eligible {
                continue;
            }
            let item = json!({"draft_id": r.get::<String,_>("draft_id"), "revision": revision,
                "parent_revision": r.get::<Option<String>,_>("parent_revision"), "title": r.get::<String,_>("title"),
                "body": r.get::<String,_>("body"), "inspirations": serde_json::from_str::<Value>(r.get("inspirations"))?,
                "active_ms": r.get::<i64,_>("active_ms"), "audience": "private", "origin": "authored_draft", "independent_evidence": false});
            bytes += item.to_string().len();
            if now.is_some() && (items.len() >= 4 || bytes > 8192) {
                break;
            }
            items.push(item);
        }
        Ok(items)
    }

    /// The newest text of a draft as a message. None when it is not one that
    /// the life can use now, for example after a source was revoked.
    pub(super) async fn draft_message(
        tx: &mut Transaction<'_, Sqlite>,
        draft: &str,
        note: Option<&str>,
    ) -> Result<Option<String>> {
        let now = state(tx).await?.active_ms;
        let latest: Option<String> =
            sqlx::query_scalar("SELECT latest_revision FROM drafts WHERE draft_id=?")
                .bind(draft)
                .fetch_optional(&mut **tx)
                .await?;
        let records = Self::draft_records(tx, Some(draft), Some(now)).await?;
        Ok(records
            .iter()
            .find(|record| record["revision"].as_str() == latest.as_deref())
            .map(|record| {
                [note, record["title"].as_str(), record["body"].as_str()]
                    .into_iter()
                    .flatten()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }))
    }

    pub async fn inspect_drafts(
        &self,
        p: &Principal,
        id: &str,
        draft: Option<&str>,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let items = Self::draft_records(&mut tx, draft, None).await?;
        tx.commit().await?;
        Ok(json!({"items": items, "audience": "private", "limit": 32}))
    }
}
