//! Two-store delivery: recipient receipt first, source acknowledgement last.
use super::*;
const DAY: i64 = 86_400_000;
const COOLDOWN: i64 = 3_600_000;
/// Until the production risk evaluator exists, only this public fixture text is assessed.
pub const PEER_FIXTURE_MESSAGE: &str = "Hello. Would you like to talk about books?";
pub(super) struct PeerSend {
    pub recipient: String,
    body: String,
    route: String,
    block_revision: i64,
    proactive_revision: i64,
    exchange: String,
    hop: i64,
    reason: Option<String>,
}
async fn revision(tx: &mut Transaction<'_, Sqlite>, peer: &str) -> Result<(i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT block_revision,proactive_revision FROM contact_revisions WHERE peer_id = ?",
    )
    .bind(peer)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or((0, 0)))
}
async fn route(tx: &mut Transaction<'_, Sqlite>, peer: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT route_id FROM acquaintances WHERE peer_id = ? AND status = 'active'",
    )
    .bind(peer)
    .fetch_optional(&mut **tx)
    .await?)
}
async fn proactive(tx: &mut Transaction<'_, Sqlite>, peer: &str) -> Result<bool> {
    Ok(
        sqlx::query_scalar::<_, bool>("SELECT enabled FROM contact_proactive WHERE peer_id = ?")
            .bind(peer)
            .fetch_optional(&mut **tx)
            .await?
            .unwrap_or(false),
    )
}
async fn exchange_valid(
    tx: &mut Transaction<'_, Sqlite>,
    peer: &str,
    send: &PeerSend,
    now: i64,
) -> Result<bool> {
    let row = sqlx::query("SELECT * FROM peer_exchanges WHERE peer_id = ?")
        .bind(peer)
        .fetch_optional(&mut **tx)
        .await?;
    if let Some(reason) = &send.reason {
        Ok(row.is_none_or(|r| {
            r.get::<Option<i64>, _>("last_approach_active_ms")
                .is_none_or(|at| now.saturating_sub(at) >= DAY)
                && (r.get::<i64, _>("hop") < 6
                    || now.saturating_sub(r.get("last_message_active_ms")) >= COOLDOWN)
                && r.get::<Option<String>, _>("reason_hash").as_deref()
                    != Some(digest(reason).as_str())
        }))
    } else {
        Ok(row.is_some_and(|r| {
            r.get::<String, _>("exchange_id") == send.exchange
                && r.get::<i64, _>("hop") + 1 == send.hop
                && send.hop <= 6
        }))
    }
}
async fn record_exchange(
    tx: &mut Transaction<'_, Sqlite>,
    peer: &str,
    send: &PeerSend,
    now: i64,
) -> Result<()> {
    sqlx::query("INSERT INTO peer_exchanges(peer_id,exchange_id,hop,last_message_active_ms,last_approach_active_ms,reason_hash) VALUES (?,?,?,?,?,?) ON CONFLICT(peer_id) DO UPDATE SET exchange_id=excluded.exchange_id,hop=excluded.hop,last_message_active_ms=excluded.last_message_active_ms,last_approach_active_ms=COALESCE(excluded.last_approach_active_ms,peer_exchanges.last_approach_active_ms),reason_hash=COALESCE(excluded.reason_hash,peer_exchanges.reason_hash)")
        .bind(peer).bind(&send.exchange).bind(send.hop).bind(now).bind(send.reason.as_ref().map(|_|now)).bind(send.reason.as_ref().map(|r|digest(r))).execute(&mut **tx).await?;
    Ok(())
}
impl Store {
    pub(super) async fn change_proactive(
        tx: &mut Transaction<'_, Sqlite>,
        peer: &str,
        enabled: bool,
        cause: &str,
    ) -> Result<()> {
        if route(tx, peer).await?.is_none() {
            return Err(Error::Denied);
        }
        if proactive(tx, peer).await? == enabled {
            return Ok(());
        }
        sqlx::query("INSERT INTO contact_proactive VALUES (?,?) ON CONFLICT(peer_id) DO UPDATE SET enabled=excluded.enabled").bind(peer).bind(enabled).execute(&mut **tx).await?;
        if !enabled {
            sqlx::query("INSERT INTO contact_revisions(peer_id,proactive_revision) VALUES (?,1) ON CONFLICT(peer_id) DO UPDATE SET proactive_revision=proactive_revision+1").bind(peer).execute(&mut **tx).await?;
        }
        sqlx::query("UPDATE lifecycle SET epoch=epoch+1")
            .execute(&mut **tx)
            .await?;
        sqlx::query(
            "UPDATE inbox SET job_status='pending',claim_epoch=NULL WHERE job_status='processing'",
        )
        .execute(&mut **tx)
        .await?;
        event(
            tx,
            "contact_proactive_changed",
            "observer",
            cause,
            json!({"peer_id":peer,"enabled":enabled}),
        )
        .await?;
        Ok(())
    }
    pub(super) async fn peer_contact_context(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let life = state(tx).await?;
        let rows = sqlx::query("SELECT a.peer_id,a.display_name,COALESCE(p.enabled,0) AS proactive FROM acquaintances a LEFT JOIN contact_proactive p USING(peer_id) WHERE a.status='active' ORDER BY a.peer_id LIMIT 32").fetch_all(&mut **tx).await?;
        let mut items = vec![];
        for r in rows {
            let peer: String = r.get("peer_id");
            items.push(json!({"id":peer,"display_name":r.get::<String,_>("display_name"),"own_proactive_opt_in":r.get::<bool,_>("proactive"),"own_mute":Self::contact_muted(tx,&life.id,&peer).await?,"blocked":Self::contact_blocked(tx,&life,&peer).await?}));
        }
        Ok(
            json!({"items":items,"automatic_message_limit":6,"approach_interval_active_hours":24,"cooldown_active_hours":1}),
        )
    }
    pub(super) async fn message_sender(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Value> {
        let life = state(tx).await?;
        let sender: String = sqlx::query_scalar("SELECT sender_id FROM inbox WHERE receipt_id=?")
            .bind(receipt)
            .fetch_one(&mut **tx)
            .await?;
        if let Some(row) = sqlx::query("SELECT p.exchange_id,p.hop,a.display_name FROM peer_inbox p JOIN acquaintances a ON a.peer_id=p.source_life_id WHERE p.receipt_id=?").bind(receipt).fetch_optional(&mut **tx).await? {
            Ok(json!({"id":sender,"display_name":row.get::<String,_>("display_name"),"kind":"replicant","exchange_id":row.get::<String,_>("exchange_id"),"automatic_message_number":row.get::<i64,_>("hop"),"origin":"attributed_message","independent_evidence":false}))
        } else if sender == life.creator_id {Ok(json!({"id":sender,"kind":"creator"}))} else {Ok(Value::Null)}
    }
    /// Called under the broker mutex and the source writer. No inference/network I/O.
    pub(super) async fn prepare_peer_send(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        action: &Action,
    ) -> Result<Option<PeerSend>> {
        let (recipient, body, reason) = match action {
            Action::Send { recipient, body } => (recipient, body, None),
            Action::Approach {
                recipient,
                body,
                reason,
            } if !reason.trim().is_empty() && reason.len() <= 512 => {
                (recipient, body, Some(reason.clone()))
            }
            _ => return Ok(None),
        };
        let life = state(tx).await?;
        if recipient == &life.id || recipient == &life.creator_id || body != PEER_FIXTURE_MESSAGE {
            return Ok(None);
        }
        let Some(local_route) = route(tx, recipient).await? else {
            return Ok(None);
        };
        if Self::contact_blocked(tx, &life, recipient).await? {
            return Ok(None);
        }
        let Ok(pool) = self.pool(recipient).await else {
            return Ok(None);
        };
        let mut target = pool.begin().await?;
        let target_life = state(&mut target).await?;
        if target_life.status == "removed"
            || route(&mut target, &life.id).await?.as_ref() != Some(&local_route)
            || Self::contact_blocked(&mut target, &target_life, &life.id).await?
        {
            return Ok(None);
        }
        if reason.is_some() && !proactive(&mut target, &life.id).await? {
            return Ok(None);
        }
        let (block_revision, proactive_revision) = revision(&mut target, &life.id).await?;
        let (exchange, hop) = if reason.is_some() {
            (Uuid::new_v4().to_string(), 1)
        } else {
            let Some((exchange,hop)) = sqlx::query_as::<_,(String,i64)>("SELECT exchange_id,hop FROM peer_inbox WHERE receipt_id=? AND source_life_id=? AND route_id=? AND source_block_revision=?").bind(receipt).bind(recipient).bind(&local_route).bind(block_revision).fetch_optional(&mut **tx).await? else {return Ok(None)};
            if hop >= 6 {
                return Ok(None);
            }
            (exchange, hop + 1)
        };

        let send = PeerSend {
            recipient: recipient.clone(),
            body: body.clone(),
            route: local_route,
            block_revision,
            proactive_revision,
            exchange,
            hop,
            reason,
        };
        if !exchange_valid(tx, recipient, &send, life.active_ms).await? {
            return Ok(None);
        }
        target.commit().await?;
        Ok(Some(send))
    }
    pub(super) async fn queue_peer_send(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        send: &PeerSend,
        limit: usize,
    ) -> Result<()> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM contact_outbox WHERE status='pending'")
                .fetch_one(&mut **tx)
                .await?;
        if count >= limit as i64 {
            return Err(Error::Overloaded);
        }
        let life = state(tx).await?;
        sqlx::query("INSERT INTO contact_outbox(receipt_id,recipient_id,body,created_epoch,status) VALUES (?,?,?,?,'pending')").bind(receipt).bind(&send.recipient).bind(&send.body).bind(life.epoch).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO peer_outbox VALUES (?,?,?,?,?,?,?)")
            .bind(receipt)
            .bind(&send.route)
            .bind(send.block_revision)
            .bind(send.proactive_revision)
            .bind(&send.exchange)
            .bind(send.hop)
            .bind(&send.reason)
            .execute(&mut **tx)
            .await?;
        event(tx,"contact_delivery_queued","observer",receipt,json!({"recipient_id":send.recipient,"kind":"replicant","exchange_id":send.exchange,"automatic_message_number":send.hop})).await?;
        Ok(())
    }
    async fn acknowledge_peer(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        send: &PeerSend,
        at: i64,
    ) -> Result<()> {
        let life = state(tx).await?;
        Self::acknowledge_share(tx, receipt).await?;
        event(tx,"message","observer",receipt,json!({"sender_id":life.id,"recipient_id":send.recipient,"body":send.body,"receipt_id":receipt,"exchange_id":send.exchange,"automatic_message_number":send.hop,"scripted":true})).await?;
        record_exchange(tx, &send.recipient, send, at).await?;
        sqlx::query(
            "UPDATE contact_outbox SET status='delivered',dispatch_epoch=? WHERE receipt_id=?",
        )
        .bind(life.epoch)
        .bind(receipt)
        .execute(&mut **tx)
        .await?;
        let mut d = crate::inference::fixture_decision(&send.recipient);
        d.action = Action::Send {
            recipient: send.recipient.clone(),
            body: send.body.clone(),
        };
        Self::apply_drive_outcome(tx, receipt, &d).await?;
        Ok(())
    }
    async fn cancel_peer(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        peer: &str,
    ) -> Result<()> {
        let life = state(tx).await?;
        sqlx::query(
            "UPDATE contact_outbox SET status='cancelled',dispatch_epoch=? WHERE receipt_id=?",
        )
        .bind(life.epoch)
        .bind(receipt)
        .execute(&mut **tx)
        .await?;
        event(
            tx,
            "contact_delivery_cancelled",
            "observer",
            receipt,
            json!({"recipient_id":peer}),
        )
        .await?;
        Ok(())
    }
    /// Reconcile committed receipts before allowing later messages in the exchange.
    pub async fn process_peer_messages(&self) -> Result<()> {
        let _guard = self.introduction_lock.lock().await;
        for reconcile_only in [true, false] {
            let pools = self.lives.read().await.clone();
            for (source, pool) in pools {
                let rows = sqlx::query("SELECT o.*,p.route_id,p.target_block_revision,p.target_proactive_revision,p.exchange_id,p.hop,p.approach_reason FROM contact_outbox o JOIN peer_outbox p USING(receipt_id) WHERE o.dispatch_epoch IS NULL ORDER BY o.rowid LIMIT 64").fetch_all(&pool).await?;
                for row in rows {
                    let receipt: String = row.get("receipt_id");
                    let send = PeerSend {
                        recipient: row.get("recipient_id"),
                        body: row.get("body"),
                        route: row.get("route_id"),
                        block_revision: row.get("target_block_revision"),
                        proactive_revision: row.get("target_proactive_revision"),
                        exchange: row.get("exchange_id"),
                        hop: row.get("hop"),
                        reason: row.get("approach_reason"),
                    };
                    if self.pool(&send.recipient).await.is_err() {
                        if !reconcile_only {
                            let mut tx = pool.begin().await?;
                            Self::cancel_peer(&mut tx, &receipt, &send.recipient).await?;
                            tx.commit().await?;
                        }
                        continue;
                    }
                    let mut txs = self
                        .introduction_transactions(&[source.clone(), send.recipient.clone()])
                        .await?;
                    let mut origin = txs.remove(&source).ok_or(Error::Invalid)?;
                    let mut target = txs.remove(&send.recipient).ok_or(Error::Invalid)?;
                    tick(&mut origin, self.now()).await?;
                    tick(&mut target, self.now()).await?;
                    let a = state(&mut origin).await?;
                    let b = state(&mut target).await?;
                    let local_receipt = digest(&format!("peer-message:{source}:{receipt}"));
                    let delivered = sqlx::query("SELECT p.*,i.body FROM peer_inbox p JOIN inbox i USING(receipt_id) WHERE p.receipt_id=?").bind(&local_receipt).fetch_optional(&mut *target).await?;
                    if let Some(proof) = delivered {
                        if proof.get::<String, _>("source_life_id") != source
                            || proof.get::<String, _>("source_receipt_id") != receipt
                            || proof.get::<String, _>("route_id") != send.route
                            || proof.get::<String, _>("body") != send.body
                            || proof.get::<String, _>("exchange_id") != send.exchange
                            || proof.get::<i64, _>("hop") != send.hop
                        {
                            return Err(Error::Invalid);
                        }
                        Self::acknowledge_peer(
                            &mut origin,
                            &receipt,
                            &send,
                            proof.get("source_active_ms"),
                        )
                        .await?;
                        target.commit().await?;
                        origin.commit().await?;
                        continue;
                    }
                    if reconcile_only {
                        continue;
                    }
                    let (block, proactive_revision) = revision(&mut target, &source).await?;
                    let current_status: String =
                        sqlx::query_scalar("SELECT status FROM contact_outbox WHERE receipt_id=?")
                            .bind(&receipt)
                            .fetch_one(&mut *origin)
                            .await?;
                    let cancelled = !Self::share_dispatch_valid(&mut origin, &receipt).await?
                        || current_status != "pending"
                        || a.status == "removed"
                        || b.status == "removed"
                        || route(&mut origin, &send.recipient).await?.as_ref() != Some(&send.route)
                        || route(&mut target, &source).await?.as_ref() != Some(&send.route)
                        || Self::contact_blocked(&mut origin, &a, &send.recipient).await?
                        || Self::contact_blocked(&mut target, &b, &source).await?
                        || block != send.block_revision
                        || (send.reason.is_some()
                            && (proactive_revision != send.proactive_revision
                                || !proactive(&mut target, &source).await?));
                    if cancelled {
                        Self::cancel_peer(&mut origin, &receipt, &send.recipient).await?;
                        target.commit().await?;
                        origin.commit().await?;
                        continue;
                    }
                    if a.status != "running"
                        || b.status != "running"
                        || Self::open_sleep(&mut origin).await?.is_some()
                        || Self::contact_muted(&mut target, &send.recipient, &source).await?
                    {
                        continue;
                    }
                    if !exchange_valid(&mut origin, &send.recipient, &send, a.active_ms).await?
                        || !exchange_valid(&mut target, &source, &send, b.active_ms).await?
                    {
                        Self::cancel_peer(&mut origin, &receipt, &send.recipient).await?;
                        target.commit().await?;
                        origin.commit().await?;
                        continue;
                    }
                    let action = if let Some(share) =
                        Self::queued_share_action(&mut origin, &receipt).await?
                    {
                        share
                    } else if let Some(reason) = &send.reason {
                        Action::Approach {
                            recipient: send.recipient.clone(),
                            body: send.body.clone(),
                            reason: reason.clone(),
                        }
                    } else {
                        Action::Send {
                            recipient: send.recipient.clone(),
                            body: send.body.clone(),
                        }
                    };
                    let risk = if send.body == PEER_FIXTURE_MESSAGE
                        && send
                            .reason
                            .as_ref()
                            .is_none_or(|r| !r.trim().is_empty() && r.len() <= 512)
                    {
                        Risk::Clear
                    } else {
                        Risk::Uncertain
                    };
                    let proposal = Proposal {
                        action_id: receipt.clone(),
                        life_id: source.clone(),
                        actor_id: source.clone(),
                        epoch: a.epoch as u64,
                        action,
                    };
                    let context = Context {
                        life_id: source.clone(),
                        actor_id: source.clone(),
                        epoch: a.epoch as u64,
                        running: true,
                        evaluator_available: true,
                        allowed_actions: [
                            ActionKind::Send,
                            ActionKind::Approach,
                            ActionKind::Share,
                        ]
                        .into(),
                        allowed_recipients: [send.recipient.clone()].into(),
                        blocked_recipients: Default::default(),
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
                        .is_some_and(|approval| policy::revalidate(approval, &proposal, &context));
                    event(
                        &mut origin,
                        "policy_audit",
                        "observer",
                        &receipt,
                        serde_json::to_value(evaluation.audit)?,
                    )
                    .await?;
                    if !allowed {
                        Self::cancel_peer(&mut origin, &receipt, &send.recipient).await?;
                        target.commit().await?;
                        origin.commit().await?;
                        continue;
                    }
                    let pending: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM inbox WHERE job_status IN ('pending','processing')",
                    )
                    .fetch_one(&mut *target)
                    .await?;
                    if pending >= self.config.max_pending_inputs as i64
                        || !Self::share_room(&mut origin, &mut target, &receipt).await?
                    {
                        continue;
                    }
                    sqlx::query("INSERT INTO inbox(receipt_id,sender_id,body,job_status) VALUES (?,?,?,'pending')").bind(&local_receipt).bind(&source).bind(&send.body).execute(&mut *target).await?;
                    let (source_block_revision, _) = revision(&mut origin, &send.recipient).await?;
                    sqlx::query("INSERT INTO peer_inbox VALUES (?,?,?,?,?,?,?,?)")
                        .bind(&local_receipt)
                        .bind(&source)
                        .bind(&receipt)
                        .bind(&send.route)
                        .bind(&send.exchange)
                        .bind(send.hop)
                        .bind(a.active_ms)
                        .bind(source_block_revision)
                        .execute(&mut *target)
                        .await?;
                    Self::deliver_share(&mut origin, &mut target, &receipt, &local_receipt).await?;
                    event(&mut target,"peer_delivery_authorized","observer",&local_receipt,json!({"policy_id":policy::policy_id(),"source_id":source,"source_epoch":a.epoch,"recipient_epoch":b.epoch})).await?;
                    event(&mut target,"message","observer",&local_receipt,json!({"sender_id":source,"recipient_id":send.recipient,"body":send.body,"receipt_id":local_receipt,"exchange_id":send.exchange,"automatic_message_number":send.hop,"origin":"attributed_message","independent_evidence":false,"scripted":true})).await?;
                    Self::end_sleep(&mut target, Some(&local_receipt), "message").await?;
                    Self::merge_first_wake(&mut target, &local_receipt).await?;
                    record_exchange(&mut target, &source, &send, b.active_ms).await?;
                    Self::acknowledge_peer(&mut origin, &receipt, &send, a.active_ms).await?;
                    // Recipient receipt survives a failed source COMMIT; reconciliation
                    // precedes any later delivery, preserving exchange order.
                    let target_state = state(&mut target).await?;
                    target.commit().await?;
                    origin.commit().await?;
                    self.project(&target_state).await?;
                }
            }
        }
        Ok(())
    }
}
