//! Exact authorized snapshots. Reading permission alone never authorizes export.
use super::*;
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharePermissionInput {
    pub recipient: String,
    pub work_id: String,
    pub revision: String,
    pub purpose: String,
    pub allowed_use: String,
    pub assessment: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShareSnapshot {
    permission_id: String,
    recipient: String,
    work_id: String,
    revision: String,
    title: String,
    creator: String,
    body: String,
    purpose: String,
    allowed_use: String,
}
impl ShareSnapshot {
    pub(super) fn peer_action(&self) -> Action {
        Action::Approach {
            recipient: self.recipient.clone(),
            body: PEER_FIXTURE_MESSAGE.into(),
            reason: format!("Share approved work {}", self.permission_id),
        }
    }
}
impl Store {
    pub async fn permit_sharing(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        input: &SharePermissionInput,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        if input.assessment != "clear_for_export"
            || input.purpose != "reading"
            || input.allowed_use != "private_read"
        {
            return Err(Error::Invalid);
        }
        let cid = command_id(p, key)?;
        let hash = digest(&serde_json::to_string(input)?);
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        let contact: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM acquaintances WHERE peer_id=? AND status='active'",
        )
        .bind(&input.recipient)
        .fetch_one(&mut *tx)
        .await?;
        let eligible:i64=sqlx::query_scalar("SELECT COUNT(*) FROM works WHERE work_id=? AND revision=? AND granted=1 AND work_id NOT IN (SELECT work_id FROM shared_copies)").bind(&input.work_id).bind(&input.revision).fetch_one(&mut *tx).await?;
        if contact != 1 || eligible != 1 {
            return Err(Error::Denied);
        }
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM share_permissions WHERE active=1")
                .fetch_one(&mut *tx)
                .await?;
        if count >= 32 {
            return Err(Error::Overloaded);
        }
        let permission = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO share_permissions VALUES (?,?,?,?,?,?,?,1)")
            .bind(&permission)
            .bind(&input.recipient)
            .bind(&input.work_id)
            .bind(&input.revision)
            .bind(&input.purpose)
            .bind(&input.allowed_use)
            .bind(policy::policy_id())
            .execute(&mut *tx)
            .await?;
        let result = json!({"permission_id":permission,"recipient_id":input.recipient,"work_id":input.work_id,"revision":input.revision,"purpose":input.purpose,"allowed_use":input.allowed_use,"onward_sharing":false,"active":true});
        event(
            &mut tx,
            "share_permission_granted",
            "observer",
            &cid,
            result.clone(),
        )
        .await?;
        save_command(&mut tx, &cid, &hash, &result).await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn revoke_sharing(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        permission: &str,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let cid = command_id(p, key)?;
        let hash = digest(&format!("revoke-share:{permission}"));
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        let active: Option<bool> =
            sqlx::query_scalar("SELECT active FROM share_permissions WHERE permission_id=?")
                .bind(permission)
                .fetch_optional(&mut *tx)
                .await?;
        if active.is_none() {
            return Err(Error::NotFound);
        }
        if active == Some(true) {
            sqlx::query("UPDATE share_permissions SET active=0 WHERE permission_id=?")
                .bind(permission)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE contact_outbox SET status='cancelled' WHERE status='pending' AND receipt_id IN (SELECT receipt_id FROM share_outbox WHERE permission_id=?)").bind(permission).execute(&mut *tx).await?;
            sqlx::query("UPDATE lifecycle SET epoch=epoch+1")
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE inbox SET job_status='pending',claim_epoch=NULL WHERE job_status='processing'").execute(&mut *tx).await?;
            event(
                &mut tx,
                "share_permission_revoked",
                "observer",
                &cid,
                json!({"permission_id":permission}),
            )
            .await?;
        }
        let result = json!({"permission_id":permission,"active":false});
        save_command(&mut tx, &cid, &hash, &result).await?;
        let life = state(&mut tx).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(result)
    }
    pub(super) async fn share_permissions(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let rows=sqlx::query("SELECT p.* FROM share_permissions p JOIN works w USING(work_id) WHERE p.active=1 AND p.policy_id=? AND w.granted=1 AND p.revision=w.revision ORDER BY p.rowid DESC LIMIT 32").bind(policy::policy_id()).fetch_all(&mut **tx).await?;
        Ok(json!(rows.iter().map(|r|json!({"permission_id":r.get::<String,_>("permission_id"),"recipient_id":r.get::<String,_>("recipient_id"),"work_id":r.get::<String,_>("work_id"),"revision":r.get::<String,_>("revision"),"purpose":r.get::<String,_>("purpose"),"allowed_use":r.get::<String,_>("allowed_use"),"onward_sharing":false})).collect::<Vec<_>>()))
    }
    pub async fn inspect_share_permissions(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let items = Self::share_permissions(&mut tx).await?;
        tx.commit().await?;
        Ok(json!({"items":items,"limit":32}))
    }
    pub(super) async fn share_proposal(
        tx: &mut Transaction<'_, Sqlite>,
        action: &Action,
    ) -> Result<Option<ShareSnapshot>> {
        let Action::Share {
            recipient,
            work_id,
            revision,
            purpose,
            allowed_use,
        } = action
        else {
            return Ok(None);
        };
        if purpose != "reading" || allowed_use != "private_read" {
            return Ok(None);
        }
        let row=sqlx::query("SELECT p.permission_id,w.title,w.creator,w.body FROM share_permissions p JOIN works w USING(work_id) WHERE p.active=1 AND p.policy_id=? AND p.recipient_id=? AND p.work_id=? AND p.revision=? AND p.revision=w.revision AND w.granted=1 AND p.purpose=? AND p.allowed_use=? AND w.work_id NOT IN (SELECT work_id FROM shared_copies) ORDER BY p.rowid DESC LIMIT 1").bind(policy::policy_id()).bind(recipient).bind(work_id).bind(revision).bind(purpose).bind(allowed_use).fetch_optional(&mut **tx).await?;
        Ok(row.map(|r| ShareSnapshot {
            permission_id: r.get("permission_id"),
            recipient: recipient.clone(),
            work_id: work_id.clone(),
            revision: revision.clone(),
            title: r.get("title"),
            creator: r.get("creator"),
            body: r.get("body"),
            purpose: purpose.clone(),
            allowed_use: allowed_use.clone(),
        }))
    }
    pub(super) async fn queue_share(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        snapshot: &ShareSnapshot,
    ) -> Result<()> {
        sqlx::query("INSERT INTO share_outbox VALUES (?,?,?)")
            .bind(receipt)
            .bind(&snapshot.permission_id)
            .bind(serde_json::to_string(snapshot)?)
            .execute(&mut **tx)
            .await?;
        event(tx,"share_queued","observer",receipt,json!({"recipient_id":snapshot.recipient,"work_id":snapshot.work_id,"revision":snapshot.revision,"purpose":snapshot.purpose,"allowed_use":snapshot.allowed_use})).await?;
        Ok(())
    }
    pub(super) async fn queued_share_action(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Option<Action>> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM share_outbox WHERE receipt_id=?")
                .bind(receipt)
                .fetch_optional(&mut **tx)
                .await?;
        let Some(raw) = raw else { return Ok(None) };
        let s: ShareSnapshot = serde_json::from_str(&raw)?;
        Ok(Some(Action::Share {
            recipient: s.recipient,
            work_id: s.work_id,
            revision: s.revision,
            purpose: s.purpose,
            allowed_use: s.allowed_use,
        }))
    }
    pub(super) async fn acknowledge_share(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<()> {
        if let Some(action) = Self::queued_share_action(tx, receipt).await? {
            event(
                tx,
                "share_delivered",
                "observer",
                receipt,
                serde_json::to_value(action)?,
            )
            .await?;
        }
        Ok(())
    }
    pub(super) async fn share_dispatch_valid(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<bool> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM share_outbox WHERE receipt_id=?")
                .bind(receipt)
                .fetch_optional(&mut **tx)
                .await?;
        let Some(raw) = raw else { return Ok(true) };
        let snapshot: ShareSnapshot = serde_json::from_str(&raw)?;
        let valid:i64=sqlx::query_scalar("SELECT COUNT(*) FROM share_permissions p JOIN works w USING(work_id) JOIN share_outbox o USING(permission_id) JOIN contact_outbox c USING(receipt_id) WHERE o.receipt_id=? AND p.permission_id=? AND p.active=1 AND p.policy_id=? AND p.recipient_id=? AND c.recipient_id=p.recipient_id AND p.work_id=? AND p.revision=? AND w.revision=p.revision AND w.granted=1 AND w.title=? AND w.creator=? AND w.body=? AND p.purpose=? AND p.allowed_use=? AND w.work_id NOT IN (SELECT work_id FROM shared_copies)").bind(receipt).bind(&snapshot.permission_id).bind(policy::policy_id()).bind(&snapshot.recipient).bind(&snapshot.work_id).bind(&snapshot.revision).bind(&snapshot.title).bind(&snapshot.creator).bind(&snapshot.body).bind(&snapshot.purpose).bind(&snapshot.allowed_use).fetch_one(&mut **tx).await?;
        Ok(valid == 1 && snapshot.purpose == "reading" && snapshot.allowed_use == "private_read")
    }
    pub(super) async fn share_room(
        origin: &mut Transaction<'_, Sqlite>,
        target: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<bool> {
        let share: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM share_outbox WHERE receipt_id=?")
            .bind(receipt)
            .fetch_one(&mut **origin)
            .await?;
        if share == 0 {
            return Ok(true);
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM works")
            .fetch_one(&mut **target)
            .await?;
        Ok(count < 32)
    }
    pub(super) async fn deliver_share(
        origin: &mut Transaction<'_, Sqlite>,
        target: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        local_receipt: &str,
    ) -> Result<()> {
        let raw: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM share_outbox WHERE receipt_id=?")
                .bind(receipt)
                .fetch_optional(&mut **origin)
                .await?;
        let Some(raw) = raw else { return Ok(()) };
        let snapshot: ShareSnapshot = serde_json::from_str(&raw)?;
        let sender = state(origin).await?;
        // Only these approved bytes and public attribution cross the boundary.
        // New IDs/revisions deliberately exclude sender-local IDs and history.
        let work = WorkInput {
            work_id: format!("shared-{local_receipt}"),
            title: snapshot.title,
            creator: snapshot.creator,
            provenance: format!(
                "Shared by {} for private reading; no onward sharing.",
                sender.name
            ),
            body: snapshot.body,
        };
        let revision = work.revision();
        sqlx::query("INSERT INTO works(work_id,revision,title,creator,provenance,body) VALUES (?,?,?,?,?,?)").bind(&work.work_id).bind(&revision).bind(&work.title).bind(&work.creator).bind(&work.provenance).bind(&work.body).execute(&mut **target).await?;
        sqlx::query("INSERT INTO shared_copies VALUES (?,?,?,?,?,?)")
            .bind(&work.work_id)
            .bind(local_receipt)
            .bind(&sender.id)
            .bind(&snapshot.purpose)
            .bind(&snapshot.allowed_use)
            .bind(digest(&work.body))
            .execute(&mut **target)
            .await?;
        event(
            target,
            "work_granted",
            "observer",
            local_receipt,
            json!({"work_id":work.work_id,"revision":revision,"granted":true}),
        )
        .await?;
        event(target,"share_received","observer",local_receipt,json!({"work_id":work.work_id,"revision":revision,"sender_id":sender.id,"purpose":snapshot.purpose,"allowed_use":snapshot.allowed_use,"onward_sharing":false})).await?;
        Ok(())
    }
    pub(super) async fn shared_artifacts(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let rows=sqlx::query("SELECT s.* FROM shared_copies s JOIN works w USING(work_id) WHERE w.granted=1 ORDER BY s.rowid DESC LIMIT 32").fetch_all(&mut **tx).await?;
        Ok(json!(rows.iter().map(|r|json!({"work_id":r.get::<String,_>("work_id"),"sender_id":r.get::<String,_>("sender_id"),"purpose":r.get::<String,_>("purpose"),"allowed_use":r.get::<String,_>("allowed_use"),"onward_sharing":false})).collect::<Vec<_>>()))
    }
}
