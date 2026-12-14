//! Consent receipts live in each recipient's store. Broker work never infers consent.
use super::*;
const WINDOW: i64 = 7 * 86_400_000;
fn side<'a>(
    txs: &'a mut BTreeMap<String, Transaction<'static, Sqlite>>,
    id: &str,
) -> Result<&'a mut Transaction<'static, Sqlite>> {
    txs.get_mut(id).ok_or(Error::NotFound)
}
impl Store {
    pub(super) async fn known_contact(
        tx: &mut Transaction<'_, Sqlite>,
        peer: &str,
    ) -> Result<bool> {
        let life = state(tx).await?;
        if life.creator_id == peer {
            return Ok(true);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM acquaintances WHERE peer_id = ? AND status = 'active'",
        )
        .bind(peer)
        .fetch_one(&mut **tx)
        .await?;
        Ok(count == 1)
    }
    pub(super) async fn boundary_target(
        tx: &mut Transaction<'_, Sqlite>,
        peer: &str,
    ) -> Result<bool> {
        let life = state(tx).await?;
        let retained: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM (SELECT owner_id, peer_id FROM contact_boundaries UNION SELECT owner_id, peer_id FROM contact_mutes) WHERE owner_id = ? AND peer_id = ?",
        )
        .bind(&life.id)
        .bind(peer)
        .fetch_one(&mut **tx)
        .await?;
        if retained > 0 || Self::known_contact(tx, peer).await? {
            return Ok(true);
        }
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invitations WHERE peer_id = ? AND status IN ('pending', 'accepted')").bind(peer).fetch_one(&mut **tx).await?;
        Ok(count > 0)
    }
    pub(super) async fn acquaintance_context(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let rows = sqlx::query("SELECT peer_id, display_name FROM acquaintances WHERE status = 'active' ORDER BY peer_id LIMIT 32").fetch_all(&mut **tx).await?;
        Ok(json!(rows.iter().map(|r|json!({"id":r.get::<String,_>("peer_id"),"display_name":r.get::<String,_>("display_name"),"kind":"replicant"})).collect::<Vec<_>>()))
    }
    pub(super) async fn invitation_context(
        tx: &mut Transaction<'_, Sqlite>,
        now: i64,
    ) -> Result<Value> {
        let rows = sqlx::query("SELECT i.* FROM invitations i WHERE i.status IN ('pending', 'accepted') AND i.expires_active_ms > ? AND NOT EXISTS (SELECT 1 FROM contact_mutes m JOIN identity l ON m.owner_id = l.life_id WHERE m.peer_id = i.introducer_id AND m.muted = 1) ORDER BY i.rowid LIMIT 16")
            .bind(now).fetch_all(&mut **tx).await?;
        Ok(json!(rows.iter().map(|r|json!({"id":r.get::<String,_>("invitation_id"),"peer_id":r.get::<String,_>("peer_id"),"peer_name":r.get::<String,_>("peer_name"),"introducer_id":r.get::<String,_>("introducer_id"),"introducer_name":r.get::<String,_>("introducer_name"),"note":r.get::<String,_>("note"),"status":r.get::<String,_>("status"),"origin":"attributed_introduction","independent_evidence":false})).collect::<Vec<_>>()))
    }
    pub(super) async fn introduction_action_valid(
        tx: &mut Transaction<'_, Sqlite>,
        action: &Action,
    ) -> Result<bool> {
        let life = state(tx).await?;
        match action {
            Action::Introduce { left, right } => Ok(left != right
                && left != &life.id
                && right != &life.id
                && Uuid::parse_str(left).is_ok()
                && Uuid::parse_str(right).is_ok()
                && Self::known_contact(tx, left).await?
                && Self::known_contact(tx, right).await?
                && !Self::contact_blocked(tx, &life, left).await?
                && !Self::contact_blocked(tx, &life, right).await?),
            Action::RespondIntroduction { invitation_id, .. } => {
                let available = Self::invitation_context(tx, life.active_ms).await?;
                Ok(available
                    .as_array()
                    .ok_or(Error::Invalid)?
                    .iter()
                    .any(|i| i["id"] == *invitation_id && i["status"] == "pending"))
            }
            _ => Ok(false),
        }
    }
    async fn insert_offer(
        tx: &mut Transaction<'_, Sqlite>,
        id: &str,
        actor: &str,
        kind: &str,
        left: &str,
        right: &str,
        note: &str,
    ) -> Result<String> {
        let (left, right) = if left < right {
            (left, right)
        } else {
            (right, left)
        };
        let prior: Option<String> = sqlx::query_scalar("SELECT offer_id FROM introduction_offers WHERE left_id = ? AND right_id = ? AND status IN ('pending','delivered')").bind(left).bind(right).fetch_optional(&mut **tx).await?;
        if let Some(prior) = prior {
            return Ok(prior);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM introduction_offers WHERE status IN ('pending','delivered')",
        )
        .fetch_one(&mut **tx)
        .await?;
        if count >= 32 {
            return Err(Error::Overloaded);
        }
        sqlx::query("INSERT INTO introduction_offers VALUES (?, ?, ?, ?, ?, ?, 'pending')")
            .bind(id)
            .bind(actor)
            .bind(kind)
            .bind(left)
            .bind(right)
            .bind(note)
            .execute(&mut **tx)
            .await?;
        event(
            tx,
            "introduction_offered",
            "observer",
            id,
            json!({"offer_id":id,"introducer_id":actor,"left_id":left,"right_id":right}),
        )
        .await?;
        Ok(id.into())
    }
    pub(super) async fn commit_introduction_action(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
        action: &Action,
    ) -> Result<()> {
        match action {
            Action::Introduce { left, right } => {
                if !Self::introduction_action_valid(tx, action).await? {
                    return Err(Error::Denied);
                }
                let life = state(tx).await?;
                // The model chooses contacts, not private prose to disclose to them.
                Self::insert_offer(
                    tx,
                    receipt,
                    &life.id,
                    "replicant",
                    left,
                    right,
                    "I would like to introduce you to one another.",
                )
                .await?;
            }
            Action::RespondIntroduction {
                invitation_id,
                accept,
            } => {
                if !Self::introduction_action_valid(tx, action).await? {
                    return Err(Error::Invalid);
                }
                let status = if *accept { "accepted" } else { "declined" };
                sqlx::query("UPDATE invitations SET status = ? WHERE invitation_id = ? AND status = 'pending'").bind(status).bind(invitation_id).execute(&mut **tx).await?;
                event(
                    tx,
                    "introduction_response",
                    "observer",
                    receipt,
                    json!({"invitation_id":invitation_id,"status":status}),
                )
                .await?;
            }
            _ => {}
        }
        Ok(())
    }
    // Acquire every participant writer in a canonical order. Single-life operations
    // never wait for another life; broker operations are serialized by their mutex.
    pub(super) async fn introduction_transactions(
        &self,
        ids: &[String],
    ) -> Result<BTreeMap<String, Transaction<'static, Sqlite>>> {
        let mut txs = BTreeMap::new();
        for id in ids.iter().collect::<std::collections::BTreeSet<_>>() {
            let pool = self.pool(id).await?;
            let mut tx = pool.begin().await?;
            sqlx::query("UPDATE lifecycle SET epoch = epoch")
                .execute(&mut *tx)
                .await?;
            txs.insert(id.clone(), tx);
        }
        Ok(txs)
    }
    /// Authenticated human introduction. Both life scopes and both established
    /// creator relationships are required; operator status alone is insufficient.
    pub async fn introduce(
        &self,
        p: &Principal,
        left: &str,
        right: &str,
        key: &str,
        note: &str,
    ) -> Result<Value> {
        p.allows(left, &[Role::Operator, Role::Participant])?;
        p.allows(right, &[Role::Operator, Role::Participant])?;
        if left == right || note.trim().is_empty() || note.len() > 1024 {
            return Err(Error::Invalid);
        }
        let (left, right) = if left < right {
            (left, right)
        } else {
            (right, left)
        };
        let _guard = self.introduction_lock.lock().await;
        let mut txs = self
            .introduction_transactions(&[left.into(), right.into()])
            .await?;
        for id in [left, right] {
            let tx = side(&mut txs, id)?;
            let life = state(tx).await?;
            if life.status == "removed" {
                return Err(Error::NotFound);
            }
            if life.creator_id != p.actor_id
                || Self::contact_blocked(tx, &life, &p.actor_id).await?
            {
                return Err(Error::Denied);
            }
        }
        let cid = command_id(p, key)?;
        let hash = digest(&format!("introduce:{left}:{right}:{note}"));
        let source = side(&mut txs, left)?;
        if let Some(value) = replay(source, &cid, &hash).await? {
            return Ok(value);
        }
        let id = Self::insert_offer(
            source,
            &Uuid::new_v4().to_string(),
            &p.actor_id,
            "human",
            left,
            right,
            note,
        )
        .await?;
        let result = json!({"offer_id":id,"source_life_id":left,"status":"pending"});
        save_command(source, &cid, &hash, &result).await?;
        for (_, tx) in txs {
            tx.commit().await?;
        }
        Ok(result)
    }
    pub async fn inspect_invitations(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        let rows = sqlx::query("SELECT invitation_id, peer_id, peer_name, introducer_id, introducer_name, note, expires_active_ms, status FROM invitations ORDER BY rowid DESC LIMIT 32").fetch_all(&mut *tx).await?;
        let items: Vec<Value> = rows.iter().map(|r|json!({"id":r.get::<String,_>("invitation_id"),"peer_id":r.get::<String,_>("peer_id"),"peer_name":r.get::<String,_>("peer_name"),"introducer_id":r.get::<String,_>("introducer_id"),"introducer_name":r.get::<String,_>("introducer_name"),"note":r.get::<String,_>("note"),"expires_active_ms":r.get::<i64,_>("expires_active_ms"),"status":r.get::<String,_>("status")})).collect();
        let acquaintances = Self::acquaintance_context(&mut tx).await?;
        let peer_contact = Self::peer_contact_context(&mut tx).await?;
        tx.commit().await?;
        Ok(json!({"items":items,"acquaintances":acquaintances,"peer_contact":peer_contact}))
    }
    async fn finish_introduction(
        mut txs: BTreeMap<String, Transaction<'static, Sqlite>>,
        source: &str,
        id: &str,
        status: &str,
    ) -> Result<()> {
        let mut origin = txs.remove(source).ok_or(Error::NotFound)?;
        let previous: String =
            sqlx::query_scalar("SELECT status FROM introduction_offers WHERE offer_id = ?")
                .bind(id)
                .fetch_one(&mut *origin)
                .await?;
        if previous != status {
            event(
                &mut origin,
                "introduction_progress",
                "observer",
                id,
                json!({"offer_id":id,"status":status}),
            )
            .await?;
        }
        sqlx::query("UPDATE introduction_offers SET status = ? WHERE offer_id = ?")
            .bind(status)
            .bind(id)
            .execute(&mut *origin)
            .await?;
        // Commit the source acknowledgement last, still under its original writer
        // fence. A crash before this commit leaves a replayable offer.
        for (_, tx) in txs {
            tx.commit().await?;
        }
        origin.commit().await?;
        Ok(())
    }
    pub async fn process_introductions(&self) -> Result<()> {
        let _guard = self.introduction_lock.lock().await;
        let pools = self.lives.read().await.clone();
        for (source, pool) in pools {
            let offers = sqlx::query("SELECT offer_id, introducer_id, introducer_kind, left_id, right_id, note FROM introduction_offers WHERE status IN ('pending','delivered') ORDER BY rowid LIMIT 32").fetch_all(&pool).await?;
            'offers: for offer in offers {
                let id: String = offer.get("offer_id");
                let actor: String = offer.get("introducer_id");
                let kind: String = offer.get("introducer_kind");
                let left: String = offer.get("left_id");
                let right: String = offer.get("right_id");
                let note: String = offer.get("note");
                let mut ids = vec![source.clone(), left.clone(), right.clone()];
                if kind == "replicant" {
                    ids.push(actor.clone());
                }
                let mut txs = self.introduction_transactions(&ids).await?;
                let mut lives = BTreeMap::new();
                for (key, tx) in &mut txs {
                    tick(tx, self.now()).await?;
                    lives.insert(key.clone(), state(tx).await?);
                }
                let mut terminal = None;
                for target in [&left, &right] {
                    let life = &lives[target];
                    let tx = side(&mut txs, target)?;
                    if life.status == "removed" || Self::contact_blocked(tx, life, &actor).await? {
                        terminal = Some("cancelled");
                    }
                    if kind == "human" && life.creator_id != actor {
                        terminal = Some("cancelled");
                    }
                    if kind == "replicant" && !Self::known_contact(tx, &actor).await? {
                        terminal = Some("cancelled");
                    }
                }
                if lives[&source].status == "removed" {
                    terminal = Some("cancelled");
                }
                if kind == "replicant" {
                    if actor != source || note != "I would like to introduce you to one another." {
                        terminal = Some("cancelled");
                    }
                    for peer in [&left, &right] {
                        let actor_route: Option<String> = sqlx::query_scalar("SELECT route_id FROM acquaintances WHERE peer_id = ? AND status = 'active'").bind(peer).fetch_optional(&mut **side(&mut txs,&actor)?).await?;
                        let peer_route: Option<String> = sqlx::query_scalar("SELECT route_id FROM acquaintances WHERE peer_id = ? AND status = 'active'").bind(&actor).fetch_optional(&mut **side(&mut txs,peer)?).await?;
                        if actor_route.is_none() || actor_route != peer_route {
                            terminal = Some("cancelled");
                        }
                        let tx = side(&mut txs, &actor)?;
                        if lives[&actor].status == "removed"
                            || !Self::known_contact(tx, peer).await?
                            || Self::contact_blocked(tx, &lives[&actor], peer).await?
                        {
                            terminal = Some("cancelled");
                        }
                    }
                }
                for (target, peer) in [(&left, &right), (&right, &left)] {
                    if Self::contact_blocked(side(&mut txs, target)?, &lives[target], peer).await? {
                        terminal = Some("cancelled");
                    }
                }
                let mut answers = Vec::new();
                for target in [&left, &right] {
                    let tx = side(&mut txs, target)?;
                    let row = sqlx::query(
                        "SELECT status, expires_active_ms FROM invitations WHERE invitation_id = ?",
                    )
                    .bind(&id)
                    .fetch_optional(&mut **tx)
                    .await?;
                    let status = row.as_ref().map(|r| r.get::<String, _>("status"));
                    if status.as_deref() == Some("declined") {
                        terminal = Some("declined");
                    }
                    if status.as_deref() == Some("cancelled") {
                        terminal = Some("cancelled");
                    }
                    if status.as_deref() == Some("expired")
                        || row.as_ref().is_some_and(|r| {
                            status.as_deref() == Some("pending")
                                && lives[target].active_ms >= r.get::<i64, _>("expires_active_ms")
                        })
                    {
                        terminal = Some("expired");
                    }
                    answers.push(status);
                }
                if terminal.is_none() && lives.values().any(|l| l.status != "running") {
                    continue;
                }
                let actor_name = if kind == "replicant" {
                    lives[&actor].name.clone()
                } else {
                    sqlx::query_scalar::<_, String>("SELECT creator_name FROM identity")
                        .fetch_one(&mut **side(&mut txs, &left)?)
                        .await?
                };
                if terminal.is_none() {
                    for (target, peer) in [(&left, &right), (&right, &left)] {
                        let tx = side(&mut txs, target)?;
                        let collision: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invitations WHERE peer_id = ? AND invitation_id != ? AND status IN ('pending','accepted','established')").bind(peer).bind(&id).fetch_one(&mut **tx).await?;
                        if collision > 0 {
                            terminal = Some("cancelled");
                        }
                    }
                }
                if let Some(status) = terminal {
                    for target in [&left, &right] {
                        let tx = side(&mut txs, target)?;
                        let changed = sqlx::query("UPDATE invitations SET status = ? WHERE invitation_id = ? AND status NOT IN ('declined','cancelled','expired')").bind(status).bind(&id).execute(&mut **tx).await?.rows_affected();
                        let revoked = sqlx::query("UPDATE acquaintances SET status = 'inactive' WHERE route_id = ? AND status = 'active'").bind(&id).execute(&mut **tx).await?.rows_affected();
                        if revoked > 0 {
                            event(tx,"acquaintance_revoked","observer",&id,json!({"peer_id":if target == &left {&right} else {&left},"route_id":id})).await?;
                        }
                        if changed > 0 {
                            event(
                                tx,
                                "introduction_closed",
                                "observer",
                                &id,
                                json!({"invitation_id":id,"status":status}),
                            )
                            .await?;
                        }
                    }
                    Self::finish_introduction(txs, &source, &id, status).await?;
                    continue;
                }
                if kind == "replicant" {
                    let origin = &lives[&source];
                    let proposal = Proposal {
                        action_id: id.clone(),
                        life_id: source.clone(),
                        actor_id: source.clone(),
                        epoch: origin.epoch as u64,
                        action: Action::Introduce {
                            left: left.clone(),
                            right: right.clone(),
                        },
                    };
                    let context = Context {
                        life_id: source.clone(),
                        actor_id: source.clone(),
                        epoch: origin.epoch as u64,
                        running: origin.status == "running",
                        evaluator_available: true,
                        allowed_actions: [ActionKind::Introduce].into(),
                        allowed_recipients: Default::default(),
                        blocked_recipients: Default::default(),
                        evidence_ids: Default::default(),
                        disclosure_allowed: true,
                        humanity_risk: Risk::Clear,
                        person_risk: Risk::Clear,
                        imminent_danger: false,
                        permitted_protection_available: false,
                        required_action: None,
                    };
                    let evaluation = policy::evaluate(&proposal, &context);
                    if !evaluation
                        .approval
                        .as_ref()
                        .is_some_and(|a| policy::revalidate(a, &proposal, &context))
                    {
                        return Err(Error::Denied);
                    }
                    let advancing = answers.iter().any(Option::is_none)
                        || answers
                            .iter()
                            .all(|s| matches!(s.as_deref(), Some("accepted" | "established")));
                    if advancing {
                        event(
                            side(&mut txs, &source)?,
                            "policy_audit",
                            "observer",
                            &id,
                            serde_json::to_value(evaluation.audit)?,
                        )
                        .await?;
                    }
                }
                let established = answers
                    .iter()
                    .all(|s| matches!(s.as_deref(), Some("accepted" | "established")));
                for (target, peer) in [(&left, &right), (&right, &left)] {
                    let life = &lives[target];
                    let peer_life = &lives[peer];
                    let tx = side(&mut txs, target)?;
                    let count: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM invitations WHERE status IN ('pending','accepted')",
                    )
                    .fetch_one(&mut **tx)
                    .await?;
                    if count >= 32 && answers[if target == &left { 0 } else { 1 }].is_none() {
                        continue 'offers;
                    }
                    let created = sqlx::query(
                        "INSERT OR IGNORE INTO invitations VALUES (?, ?, ?, ?, ?, ?, ?, 'pending')",
                    )
                    .bind(&id)
                    .bind(peer)
                    .bind(&peer_life.name)
                    .bind(&actor)
                    .bind(&actor_name)
                    .bind(&note)
                    .bind(life.active_ms.saturating_add(WINDOW))
                    .execute(&mut **tx)
                    .await?
                    .rows_affected();
                    if created > 0 {
                        event(tx,"introduction_received","observer",&id,json!({"invitation_id":id,"peer_id":peer,"peer_name":peer_life.name,"introducer_id":actor,"introducer_name":actor_name,"note":note,"origin":"attributed_introduction"})).await?;
                        if Self::open_sleep(tx).await?.is_none()
                            && !Self::contact_muted(tx, target, &actor).await?
                        {
                            let waiting: i64 = sqlx::query_scalar(
                                "SELECT COUNT(*) FROM unmuted_inbox WHERE job_status = 'pending'",
                            )
                            .fetch_one(&mut **tx)
                            .await?;
                            if waiting == 0 {
                                let receipt = Uuid::new_v4().to_string();
                                sqlx::query("INSERT INTO inbox (receipt_id,sender_id,body,job_status) VALUES (?,?,'','pending')").bind(&receipt).bind(target).execute(&mut **tx).await?;
                                Self::merge_first_wake(tx, &receipt).await?;
                                sqlx::query("INSERT OR IGNORE INTO wake_inputs VALUES (?,?)")
                                    .bind(&receipt)
                                    .bind(&id)
                                    .execute(&mut **tx)
                                    .await?;
                            }
                        }
                    }
                    if established {
                        let prior: Option<(String, String)> = sqlx::query_as(
                            "SELECT route_id,status FROM acquaintances WHERE peer_id = ?",
                        )
                        .bind(peer)
                        .fetch_optional(&mut **tx)
                        .await?;
                        let added =
                            !prior.is_some_and(|(route, status)| route == id && status == "active");
                        let count: i64 = sqlx::query_scalar(
                            "SELECT COUNT(*) FROM acquaintances WHERE status = 'active'",
                        )
                        .fetch_one(&mut **tx)
                        .await?;
                        if added && count >= 32 {
                            continue 'offers;
                        }
                        sqlx::query("INSERT INTO acquaintances VALUES (?, ?, ?, ?, 'active') ON CONFLICT(peer_id) DO UPDATE SET display_name = excluded.display_name, route_id = excluded.route_id, introduced_by = excluded.introduced_by, status = 'active'").bind(peer).bind(&peer_life.name).bind(&id).bind(&actor).execute(&mut **tx).await?;
                        sqlx::query(
                            "UPDATE invitations SET status = 'established' WHERE invitation_id = ?",
                        )
                        .bind(&id)
                        .execute(&mut **tx)
                        .await?;
                        if added {
                            event(tx,"acquaintance_established","observer",&id,json!({"peer_id":peer,"display_name":peer_life.name,"route_id":id,"introduced_by":actor})).await?;
                        }
                    }
                }
                Self::finish_introduction(
                    txs,
                    &source,
                    &id,
                    if established {
                        "established"
                    } else {
                        "delivered"
                    },
                )
                .await?;
            }
        }
        Ok(())
    }
}
