//! Operator filesystem recovery. No backup/restore capability is offered to models.
use super::*;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
const MAGIC: &[u8; 8] = b"REBACK01";
const MAX_BYTES: u64 = 512 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    config: EngineConfig,
    life_id: String,
    epoch: i64,
    sequence: i64,
    policy_id: String,
    database_sha256: String,
    reasoning_key_sha256: String,
}
fn backup_config(config: &EngineConfig) -> EngineConfig {
    let mut config = config.clone();
    config.proactive_creator_chat.clear();
    if let Some(search) = &mut config.brave_search {
        search.autonomous.clear();
    }
    if let Some(fetch) = &mut config.openai_fetch {
        fetch.autonomous.clear();
    }
    config
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Error::Overloaded);
    }
    Ok(bytes)
}
fn read_key(path: &Path) -> Result<[u8; 32]> {
    read_bounded(path, 32)?
        .try_into()
        .map_err(|_| Error::Crypto)
}
fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
/// Local operator command; keep this key separately from archives and reasoning.key.
pub fn create_backup_key(path: &Path) -> Result<()> {
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    private_write(path, &key)
}
impl Store {
    /// Capture one paused life. Credentials, other lives, graph and keys are excluded.
    pub async fn backup_life(
        &self,
        p: &Principal,
        id: &str,
        archive: &Path,
        key_file: &Path,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let key = read_key(key_file)?;
        let pool = self.pool(id).await?;
        let temp = tempfile::tempdir_in(&self.root)?;
        let snapshot = temp.path().join("life.sqlite");
        // VACUUM INTO is a transactionally consistent SQLite snapshot, including WAL.
        // Hold the one writer connection until the snapshot is complete, not inference.
        let mut connection = pool.acquire().await?;
        let status: String = sqlx::query_scalar("SELECT lifecycle_status FROM lifecycle")
            .fetch_one(&mut *connection)
            .await?;
        if status != "paused" {
            return Err(Error::Conflict);
        }
        sqlx::query("VACUUM INTO ?")
            .bind(snapshot.to_str().ok_or(Error::Invalid)?)
            .execute(&mut *connection)
            .await?;
        drop(connection);
        let copy = connect(
            &snapshot,
            include_str!("life.sql"),
            LIFE_SCHEMA_VERSION,
            LIFE_MIGRATIONS,
        )
        .await?;
        let life = Self::snapshot(&copy).await?;
        close_pool(&copy).await;
        if life.id != id || life.status != "paused" {
            return Err(Error::Conflict);
        }
        let database = read_bounded(&snapshot, MAX_BYTES)?;
        let manifest = Manifest {
            format: 1,
            config: backup_config(&self.config),
            life_id: id.into(),
            epoch: life.epoch,
            sequence: life.sequence,
            policy_id: policy::policy_id(),
            database_sha256: hash(&database),
            reasoning_key_sha256: hash(&self.key),
        };
        let metadata = serde_json::to_vec(&manifest)?;
        let mut plain = (metadata.len() as u32).to_le_bytes().to_vec();
        plain.extend(metadata);
        plain.extend(database);
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let encrypted = Aes256Gcm::new_from_slice(&key)
            .map_err(|_| Error::Crypto)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: MAGIC,
                },
            )
            .map_err(|_| Error::Crypto)?;
        let parent = archive
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut output = tempfile::NamedTempFile::new_in(parent)?;
        output.write_all(MAGIC)?;
        output.write_all(&nonce)?;
        output.write_all(&encrypted)?;
        output.as_file().sync_all()?;
        output
            .persist_noclobber(archive)
            .map_err(|e| Error::Io(e.error))?;
        std::fs::File::open(parent)?.sync_all()?;
        Ok(
            json!({"life_id": id, "epoch": life.epoch, "sequence": life.sequence, "format": 1, "encrypted": true}),
        )
    }
}
/// Explicit local operator restore into a NEW store. Never overwrites a live store.
/// A separately held reasoning key is required; it is never embedded in an archive.
pub async fn restore_backup(
    archive: &Path,
    key_file: &Path,
    reasoning_key_file: &Path,
    destination: &Path,
) -> Result<Value> {
    if destination.exists() {
        return Err(Error::Conflict);
    }
    let key = read_key(key_file)?;
    let reasoning_key = read_key(reasoning_key_file)?;
    let bytes = read_bounded(archive, MAX_BYTES + 65536)?;
    if bytes.len() < 36 || &bytes[..8] != MAGIC {
        return Err(Error::Crypto);
    }
    let plain = Aes256Gcm::new_from_slice(&key)
        .map_err(|_| Error::Crypto)?
        .decrypt(
            Nonce::from_slice(&bytes[8..20]),
            Payload {
                msg: &bytes[20..],
                aad: MAGIC,
            },
        )
        .map_err(|_| Error::Crypto)?;
    if plain.len() < 4 {
        return Err(Error::Invalid);
    }
    let length = u32::from_le_bytes(plain[..4].try_into().map_err(|_| Error::Invalid)?) as usize;
    if length > 65536 || length + 4 >= plain.len() {
        return Err(Error::Invalid);
    }
    let manifest: Manifest = serde_json::from_slice(&plain[4..4 + length])?;
    let database = &plain[4 + length..];
    if manifest.format != 1
        || Uuid::parse_str(&manifest.life_id).is_err()
        || hash(database) != manifest.database_sha256
        || hash(&reasoning_key) != manifest.reasoning_key_sha256
    {
        return Err(Error::Invalid);
    }
    manifest.config.validate().map_err(|_| Error::Invalid)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = tempfile::tempdir_in(parent)?;
    let life_dir = staging.path().join("lives").join(&manifest.life_id);
    std::fs::create_dir_all(&life_dir)?;
    std::fs::set_permissions(
        staging.path().join("lives"),
        std::fs::Permissions::from_mode(0o700),
    )?;
    std::fs::set_permissions(&life_dir, std::fs::Permissions::from_mode(0o700))?;
    private_write(&life_dir.join("life.sqlite"), database)?;
    private_write(&staging.path().join("reasoning.key"), &reasoning_key)?;
    private_write(
        &staging.path().join("engine.toml"),
        toml::to_string(&backup_config(&manifest.config))
            .map_err(|_| Error::Invalid)?
            .as_bytes(),
    )?;
    let pool = connect(
        &life_dir.join("life.sqlite"),
        include_str!("life.sql"),
        LIFE_SCHEMA_VERSION,
        LIFE_MIGRATIONS,
    )
    .await?;
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&pool)
        .await?;
    let foreign = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await?;
    if integrity != "ok" || !foreign.is_empty() {
        return Err(Error::Invalid);
    }
    let mut tx = pool.begin().await?;
    let identity_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM identity")
        .fetch_one(&mut *tx)
        .await?;
    let lifecycle_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM lifecycle")
        .fetch_one(&mut *tx)
        .await?;
    let life = state(&mut tx).await?;
    let (event_count, last_sequence): (i64, i64) =
        sqlx::query_as("SELECT COUNT(*), COALESCE(MAX(event_seq), 0) FROM events")
            .fetch_one(&mut *tx)
            .await?;
    if identity_count != 1
        || lifecycle_count != 1
        || event_count != life.sequence
        || last_sequence != life.sequence
    {
        return Err(Error::Invalid);
    }
    if life.id != manifest.life_id
        || life.epoch != manifest.epoch
        || life.sequence != manifest.sequence
        || life.status != "paused"
    {
        return Err(Error::Invalid);
    }
    let epoch = life.epoch.checked_add(1).ok_or(Error::Invalid)?;
    sqlx::query("UPDATE lifecycle SET lifecycle_status = 'paused', epoch = ?")
        .bind(epoch)
        .execute(&mut *tx)
        .await?;
    // Restoring is not renewed delivery consent. Retain history, cancel unfinished
    // dispatch and require explicit operator source regrants and a later resume.
    sqlx::query("UPDATE inbox SET job_status = 'cancelled', claim_epoch = NULL WHERE job_status IN ('pending', 'processing')").execute(&mut *tx).await?;
    sqlx::query("UPDATE contact_outbox SET status = 'cancelled' WHERE status = 'pending'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM scheduled_wakes")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE sleep_reviews SET status = 'deferred' WHERE status = 'pending'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE dream_jobs SET status = 'cancelled' WHERE status = 'pending'")
        .execute(&mut *tx)
        .await?;
    // Anchor rest before closing a sleeping interval without advancing active time.
    let rest = Store::rest_snapshot(&mut tx, life.active_ms).await?;
    sqlx::query("UPDATE rest SET pressure = ?, updated_active_ms = ?")
        .bind(rest["pressure"].as_f64().ok_or(Error::Invalid)?)
        .bind(life.active_ms)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE sleep_cycles SET ended_active_ms = ?, ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), wake_reason = 'operator_restore' WHERE ended_active_ms IS NULL").bind(life.active_ms).execute(&mut *tx).await?;
    let revoked: Vec<String> =
        sqlx::query_scalar("SELECT work_id FROM works WHERE granted = 1 ORDER BY work_id")
            .fetch_all(&mut *tx)
            .await?;
    for work_id in revoked {
        event(
            &mut tx,
            "work_revoked",
            "observer",
            "operator_restore",
            json!({"work_id": work_id, "reason": "operator_restore"}),
        )
        .await?;
    }
    sqlx::query("UPDATE works SET granted = 0")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE introduction_offers SET status = 'cancelled' WHERE status IN ('pending', 'delivered')").execute(&mut *tx).await?;
    let invitations: Vec<String> = sqlx::query_scalar("SELECT invitation_id FROM invitations WHERE status IN ('pending', 'accepted', 'established')").fetch_all(&mut *tx).await?;
    for invitation in invitations {
        event(
            &mut tx,
            "introduction_closed",
            "observer",
            "operator_restore",
            json!({"invitation_id":invitation,"status":"cancelled"}),
        )
        .await?;
    }
    sqlx::query(
        "UPDATE invitations SET status = 'cancelled' WHERE status IN ('pending', 'accepted', 'established')",
    )
    .execute(&mut *tx)
    .await?;
    let peers: Vec<(String, String)> =
        sqlx::query_as("SELECT peer_id, route_id FROM acquaintances WHERE status = 'active'")
            .fetch_all(&mut *tx)
            .await?;
    for (peer, route) in peers {
        event(
            &mut tx,
            "acquaintance_revoked",
            "observer",
            "operator_restore",
            json!({"peer_id":peer,"route_id":route}),
        )
        .await?;
    }
    sqlx::query("UPDATE share_permissions SET active = 0")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE contact_proactive SET enabled = 0")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE acquaintances SET status = 'inactive'")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM semantic_generation")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM graph_checkpoint")
        .execute(&mut *tx)
        .await?;
    event(&mut tx, "operator_restored", "observer", &Uuid::new_v4().to_string(), json!({"backup_sequence": manifest.sequence, "backup_policy_id": manifest.policy_id, "policy_id": policy::policy_id(), "unfinished_work_cancelled": true, "source_grants_revoked": true, "credentials_restored": false})).await?;
    tx.commit().await?;
    close_pool(&pool).await;
    // Create fresh host state and projections, never restore host credentials.
    let restored = Store::open(staging.path()).await?;
    restored.close().await;
    drop(restored);
    // Publish the complete directory atomically without replacing an existing path.
    for entry in std::fs::read_dir(&life_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::File::open(entry.path())?.sync_all()?;
        }
    }
    std::fs::File::open(&life_dir)?.sync_all()?;
    std::fs::File::open(staging.path().join("lives"))?.sync_all()?;
    std::fs::File::open(staging.path())?.sync_all()?;
    publish_directory(staging.path(), destination)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(
        json!({"life_id": manifest.life_id, "lifecycle_status": "paused", "backup_sequence": manifest.sequence, "source_grants_revoked": true, "credentials_restored": false}),
    )
}

fn publish_directory(source: &Path, destination: &Path) -> Result<()> {
    let source =
        std::ffi::CString::new(source.as_os_str().as_bytes()).map_err(|_| Error::Invalid)?;
    let destination =
        std::ffi::CString::new(destination.as_os_str().as_bytes()).map_err(|_| Error::Invalid)?;
    // SAFETY: both pointers are valid NUL-terminated paths for the duration of
    // the call; AT_FDCWD and the exclusive flag are platform constants.
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    return Err(Error::Io(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic restore requires macOS or Linux",
    )));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if result != 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_closed_store_file_has_no_open_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.sqlite");
        let pool = connect(&path, "CREATE TABLE t(a);", 0, &[]).await.unwrap();
        sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&pool)
            .await
            .unwrap();
        // Let the connection start its way back to the pool.
        tokio::task::yield_now().await;
        close_pool(&pool).await;
        assert!(!dir.path().join("x.sqlite-wal").exists());
    }
}
