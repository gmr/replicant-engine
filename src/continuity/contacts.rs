//! Directional boundaries. Only the owner can change its own block.
use super::*;
impl Store {
    pub(super) async fn contact_blocked(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        peer: &str,
    ) -> Result<bool> {
        let blocked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM contact_boundaries WHERE blocked = 1 AND ((owner_id = ? AND peer_id = ?) OR (owner_id = ? AND peer_id = ?))")
            .bind(&life.id).bind(peer).bind(peer).bind(&life.id).fetch_one(&mut **tx).await?;
        Ok(blocked != 0)
    }
    pub(super) async fn contact_context(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<Value> {
        let own: i64 = sqlx::query_scalar("SELECT COALESCE((SELECT blocked FROM contact_boundaries WHERE owner_id = ? AND peer_id = ?), 0)")
            .bind(&life.id).bind(&life.creator_id).fetch_one(&mut **tx).await?;
        let muted = Self::contact_muted(tx, &life.id, &life.creator_id).await?;
        Ok(
            json!({"own_mute": muted, "creator_id": life.creator_id, "own_block": own != 0, "contact_available": !Self::contact_blocked(tx, life, &life.creator_id).await?, "scope": "established_creator_only"}),
        )
    }
    pub(super) async fn change_boundary(
        tx: &mut Transaction<'_, Sqlite>,
        owner: &str,
        peer: &str,
        blocked: bool,
        cause: &str,
    ) -> Result<()> {
        let life = state(tx).await?;
        if !((owner == life.id && Self::boundary_target(tx, peer).await?)
            || (owner == life.creator_id && peer == life.id))
        {
            return Err(Error::Denied);
        }
        let old: i64 = sqlx::query_scalar("SELECT COALESCE((SELECT blocked FROM contact_boundaries WHERE owner_id = ? AND peer_id = ?), 0)")
            .bind(owner).bind(peer).fetch_one(&mut **tx).await?;
        if (old != 0) == blocked {
            return Ok(());
        }
        sqlx::query("INSERT INTO contact_boundaries (owner_id, peer_id, blocked) VALUES (?, ?, ?) ON CONFLICT(owner_id, peer_id) DO UPDATE SET blocked = excluded.blocked")
            .bind(owner).bind(peer).bind(blocked).execute(&mut **tx).await?;
        // Invalidate all old provider snapshots. Unrelated internal work can retry;
        // blocked input is cancelled, never resurrected by an unblock.
        sqlx::query("UPDATE lifecycle SET epoch = epoch + 1")
            .execute(&mut **tx)
            .await?;
        sqlx::query("UPDATE inbox SET job_status = 'pending', claim_epoch = NULL WHERE job_status = 'processing'").execute(&mut **tx).await?;
        if blocked {
            let contact = if owner == life.id { peer } else { owner };
            sqlx::query("INSERT INTO contact_revisions(peer_id,block_revision) VALUES (?,1) ON CONFLICT(peer_id) DO UPDATE SET block_revision = block_revision + 1").bind(contact).execute(&mut **tx).await?;
            let invitations: Vec<String> = sqlx::query_scalar("SELECT invitation_id FROM invitations WHERE (peer_id = ? OR introducer_id = ?) AND status IN ('pending','accepted')").bind(contact).bind(contact).fetch_all(&mut **tx).await?;
            for invitation in invitations {
                sqlx::query("UPDATE invitations SET status = 'cancelled' WHERE invitation_id = ?")
                    .bind(&invitation)
                    .execute(&mut **tx)
                    .await?;
                event(
                    tx,
                    "introduction_closed",
                    "observer",
                    cause,
                    json!({"invitation_id":invitation,"status":"cancelled"}),
                )
                .await?;
            }
            sqlx::query("UPDATE contact_outbox SET status = 'cancelled' WHERE recipient_id = ? AND status = 'pending'").bind(contact).execute(&mut **tx).await?;
            sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE sender_id = ? AND job_status = 'pending'")
                .bind(contact).execute(&mut **tx).await?;
        }
        event(
            tx,
            "contact_boundary_changed",
            "observer",
            cause,
            json!({"owner_id": owner, "peer_id": peer, "blocked": blocked}),
        )
        .await?;
        Ok(())
    }
    /// Participant controls its own side. Operator status grants no social override.
    pub async fn set_contact_boundary(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        blocked: bool,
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
        let hash = digest(&format!("contact-boundary:{blocked}"));
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        tick(&mut tx, self.now()).await?;
        Self::change_boundary(&mut tx, &p.actor_id, id, blocked, &cid).await?;
        let value = json!({"owner_id": p.actor_id, "peer_id": id, "blocked": blocked});
        save_command(&mut tx, &cid, &hash, &value).await?;
        let life = state(&mut tx).await?;
        tx.commit().await?;
        self.project(&life).await?;
        Ok(value)
    }
    pub async fn inspect_contacts(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(
            id,
            &[
                Role::Operator,
                Role::Observer,
                Role::Participant,
                Role::Agent,
            ],
        )?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status == "removed" {
            return Err(Error::NotFound);
        }
        if matches!(p.role, Role::Participant | Role::Agent) && p.actor_id != life.creator_id {
            return Err(Error::Denied);
        }
        let rows = sqlx::query("SELECT p.owner_id, p.peer_id, COALESCE(b.blocked, 0) AS blocked, COALESCE(m.muted, 0) AS muted FROM (SELECT owner_id, peer_id FROM contact_boundaries UNION SELECT owner_id, peer_id FROM contact_mutes) p LEFT JOIN contact_boundaries b USING(owner_id, peer_id) LEFT JOIN contact_mutes m USING(owner_id, peer_id) WHERE (? = 0 OR p.owner_id = ?) ORDER BY p.owner_id, p.peer_id LIMIT 65")
            .bind(matches!(p.role, Role::Participant | Role::Agent)).bind(&p.actor_id).fetch_all(&mut *tx).await?;
        let items: Vec<Value> = rows.iter().take(64).map(|r| json!({"owner_id":r.get::<String,_>("owner_id"), "peer_id":r.get::<String,_>("peer_id"), "blocked":r.get::<bool,_>("blocked"), "muted":r.get::<bool,_>("muted")})).collect();
        tx.commit().await?;
        Ok(json!({"items": items, "scope": "known_contacts", "limit":64,"truncated":rows.len()>64}))
    }
}
