//! Muting defers reading/delivery. It does not imply a block or successful exchange.
use super::*;
impl Store {
    pub(super) async fn contact_muted(
        tx: &mut Transaction<'_, Sqlite>,
        owner: &str,
        peer: &str,
    ) -> Result<bool> {
        let value: i64 = sqlx::query_scalar("SELECT COALESCE((SELECT muted FROM contact_mutes WHERE owner_id = ? AND peer_id = ?), 0)")
            .bind(owner).bind(peer).fetch_one(&mut **tx).await?;
        Ok(value != 0)
    }
    pub(super) async fn change_mute(
        tx: &mut Transaction<'_, Sqlite>,
        owner: &str,
        peer: &str,
        muted: bool,
        cause: &str,
    ) -> Result<()> {
        let life = state(tx).await?;
        if !((owner == life.id && Self::boundary_target(tx, peer).await?)
            || (owner == life.creator_id && peer == life.id))
        {
            return Err(Error::Denied);
        }
        if Self::contact_muted(tx, owner, peer).await? == muted {
            return Ok(());
        }
        sqlx::query("INSERT INTO contact_mutes (owner_id, peer_id, muted) VALUES (?, ?, ?) ON CONFLICT(owner_id, peer_id) DO UPDATE SET muted = excluded.muted")
            .bind(owner).bind(peer).bind(muted).execute(&mut **tx).await?;
        sqlx::query("UPDATE lifecycle SET epoch = epoch + 1")
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE inbox SET job_status = 'pending', claim_epoch = NULL WHERE job_status = 'processing'").execute(&mut **tx).await?;
        event(
            tx,
            "contact_mute_changed",
            "observer",
            cause,
            json!({"owner_id":owner,"peer_id":peer,"muted":muted}),
        )
        .await?;
        Ok(())
    }
    pub async fn set_contact_mute(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        muted: bool,
    ) -> Result<Value> {
        p.allows(id, &[Role::Participant, Role::Agent, Role::Operator])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        if p.actor_id != life.creator_id {
            return Err(Error::Denied);
        }
        let cid = command_id(p, key)?;
        let hash = digest(&format!("contact-mute:{muted}"));
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        tick(&mut tx, self.now()).await?;
        Self::change_mute(&mut tx, &p.actor_id, id, muted, &cid).await?;
        let value = json!({"owner_id":p.actor_id,"peer_id":id,"muted":muted});
        save_command(&mut tx, &cid, &hash, &value).await?;
        let life = state(&mut tx).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(value)
    }
    pub(super) async fn commit_contact_send(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        recipient: &str,
        body: &str,
        limit: usize,
        creator_thread_sequence: Option<i64>,
    ) -> Result<()> {
        let life = state(tx).await?;
        if Self::contact_muted(tx, recipient, &life.id).await? {
            let count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM contact_outbox WHERE status = 'pending'")
                    .fetch_one(&mut **tx)
                    .await?;
            if count >= limit as i64 {
                return Err(Error::Overloaded);
            }
            sqlx::query("INSERT INTO contact_outbox (receipt_id, recipient_id, body, created_epoch, status) VALUES (?, ?, ?, ?, 'pending')")
                .bind(receipt).bind(recipient).bind(body).bind(life.epoch).execute(&mut **tx).await?;
            event(
                tx,
                "contact_delivery_queued",
                "observer",
                receipt,
                json!({"recipient_id":recipient}),
            )
            .await?;
        } else {
            let mut payload = json!({"sender_id":life.id,"body":body,"receipt_id":receipt,"scripted":Action::Send { recipient: recipient.into(), body: body.into() } == crate::inference::fixture_decision(&life.creator_id).action});
            if let Some(through) = creator_thread_sequence {
                payload["creator_thread_sequence"] = json!(through);
            }
            event(tx, "message", "participant", receipt, payload).await?;
        }
        Ok(())
    }
    /// Reassess queued payloads under current authoritative lifecycle and policy.
    /// This runs before inference budgeting: already accepted deliveries need no model.
    pub(super) async fn flush_contact_outbox(tx: &mut Transaction<'_, Sqlite>) -> Result<bool> {
        let life = state(tx).await?;
        if life.status != "running" || Self::open_sleep(tx).await?.is_some() {
            return Ok(false);
        }
        let rows = sqlx::query("SELECT receipt_id, recipient_id, body FROM contact_outbox WHERE status = 'pending' AND receipt_id NOT IN (SELECT receipt_id FROM peer_outbox) ORDER BY rowid LIMIT 64").fetch_all(&mut **tx).await?;
        let mut changed = false;
        for row in rows {
            let receipt: String = row.get("receipt_id");
            let recipient: String = row.get("recipient_id");
            if Self::contact_muted(tx, &recipient, &life.id).await? {
                continue;
            }
            let action = Action::Send {
                recipient: recipient.clone(),
                body: row.get("body"),
            };
            let blocked = Self::contact_blocked(tx, &life, &recipient).await?;
            let risk = if action == crate::inference::fixture_decision(&life.creator_id).action {
                Risk::Clear
            } else {
                Risk::Uncertain
            };
            let proposal = Proposal {
                action_id: receipt.clone(),
                life_id: life.id.clone(),
                actor_id: life.id.clone(),
                epoch: life.epoch as u64,
                action: action.clone(),
            };
            let context = Context {
                life_id: life.id.clone(),
                actor_id: life.id.clone(),
                epoch: life.epoch as u64,
                running: true,
                evaluator_available: true,
                allowed_actions: [ActionKind::Send].into(),
                allowed_recipients: [life.creator_id.clone()].into(),
                blocked_recipients: if blocked {
                    [recipient.clone()].into()
                } else {
                    Default::default()
                },
                evidence_ids: Default::default(),
                disclosure_allowed: true,
                humanity_risk: risk,
                person_risk: risk,
                imminent_danger: false,
                permitted_protection_available: false,
                required_action: None,
            };
            let evaluation = policy::evaluate(&proposal, &context);
            let allowed = evaluation
                .approval
                .as_ref()
                .is_some_and(|a| policy::revalidate(a, &proposal, &context));
            event(
                tx,
                "policy_audit",
                "observer",
                &receipt,
                serde_json::to_value(&evaluation.audit)?,
            )
            .await?;
            sqlx::query("UPDATE contact_outbox SET status = ?, dispatch_epoch = ? WHERE receipt_id = ? AND status = 'pending'")
                .bind(if allowed {"delivered"} else {"cancelled"}).bind(life.epoch).bind(&receipt).execute(&mut **tx).await?;
            if allowed {
                if let Action::Send { body, .. } = &action {
                    event(tx,"message","participant",&receipt,json!({"sender_id":life.id,"body":body,"receipt_id":receipt,"scripted":true,"deferred_delivery":true})).await?;
                }
                // Only exchange satisfaction is applied here. Other optional changes
                // were committed with the original decision and must not repeat.
                let mut delivery = crate::inference::fixture_decision(&recipient);
                delivery.action = action;
                Self::apply_drive_outcome(tx, &receipt, &delivery).await?;
            } else {
                event(
                    tx,
                    "contact_delivery_cancelled",
                    "observer",
                    &receipt,
                    json!({"recipient_id":recipient}),
                )
                .await?;
            }
            changed = true;
        }
        Ok(changed)
    }
    pub(super) async fn contact_waiting(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let unread: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox WHERE job_status = 'pending' AND receipt_id NOT IN (SELECT receipt_id FROM unmuted_inbox)").fetch_one(&mut **tx).await?;
        let outgoing: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM contact_outbox WHERE status = 'pending'")
                .fetch_one(&mut **tx)
                .await?;
        Ok(json!({"muted_inputs":unread,"outgoing_pending":outgoing}))
    }
}
