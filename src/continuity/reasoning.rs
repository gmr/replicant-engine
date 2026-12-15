//! Encrypted private model output, one row per provider attempt. Reasoning is
//! kept under the reasoning policy. Output of an attempt that did not commit
//! is kept unless the operator sets `[reasoning] capture_rejected_decision = false`.
//! Operators and reasoning credentials can read both; every read is audited.
use super::*;
use crate::inference::{InferenceError, ReasoningSegment, RejectedOutput};

/// One attempt to store. `failure` is the safe reason code and field path.
pub(super) struct AttemptRecord<'a> {
    pub(super) outcome: &'static str,
    pub(super) revision: &'a str,
    pub(super) template: &'a str,
    pub(super) reasoning: Option<&'a ReasoningSegment>,
    pub(super) rejected: Option<&'a ReasoningSegment>,
    pub(super) failure: (Option<&'a str>, Option<&'a str>),
}

/// The values every ciphertext of an attempt is bound to.
struct Binding<'a> {
    life: &'a str,
    decision: &'a str,
    attempt: &'a str,
    outcome: &'a str,
    revision: &'a str,
    template: &'a str,
    version: i64,
}

impl Binding<'_> {
    /// Version 1 is the retired `reasoning` table's AAD. Version 2 adds the
    /// attempt, its outcome and which text the ciphertext holds.
    fn aad(&self, part: &str, status: &str) -> String {
        let Binding {
            life,
            decision,
            attempt,
            outcome,
            revision,
            template,
            version,
        } = self;
        if *version == 1 {
            format!("{life}:{decision}:{revision}:{template}:{status}")
        } else {
            format!(
                "v2:{part}:{life}:{decision}:{attempt}:{outcome}:{revision}:{template}:{status}"
            )
        }
    }
}

fn status(segment: &ReasoningSegment) -> &'static str {
    if segment.truncated {
        "truncated"
    } else {
        "complete"
    }
}

impl Store {
    fn seal(&self, aad: &str, text: &str) -> Result<(Vec<u8>, Vec<u8>)> {
        let mut nonce = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let ciphertext = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|_| Error::Crypto)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: text.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| Error::Crypto)?;
        Ok((nonce.to_vec(), ciphertext))
    }

    fn unseal(
        &self,
        aad: &str,
        status: Option<&str>,
        nonce: Option<Vec<u8>>,
        ciphertext: Option<Vec<u8>>,
    ) -> Result<Option<String>> {
        match (nonce, ciphertext) {
            (Some(nonce), Some(ciphertext)) if nonce.len() == 12 => {
                let bytes = Aes256Gcm::new_from_slice(&self.key)
                    .map_err(|_| Error::Crypto)?
                    .decrypt(
                        Nonce::from_slice(&nonce),
                        Payload {
                            msg: &ciphertext,
                            aad: aad.as_bytes(),
                        },
                    )
                    .map_err(|_| Error::Crypto)?;
                Ok(Some(String::from_utf8(bytes).map_err(|_| Error::Crypto)?))
            }
            (None, None) if matches!(status, None | Some("unavailable" | "deleted")) => Ok(None),
            _ => Err(Error::Crypto),
        }
    }

    /// Store one attempt. A second committed row for a receipt is ignored.
    pub(super) async fn record_attempt(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        job: &Job,
        record: AttemptRecord<'_>,
    ) -> Result<String> {
        if record.reasoning.is_some_and(|s| s.text.len() > 65536)
            || record
                .rejected
                .is_some_and(|s| s.text.len() > crate::inference::MAX_REJECTED_OUTPUT_BYTES)
        {
            return Err(Error::Invalid);
        }
        let attempt = Uuid::new_v4().to_string();
        let binding = Binding {
            life: &job.life_id,
            decision: &job.receipt_id,
            attempt: &attempt,
            outcome: record.outcome,
            revision: record.revision,
            template: record.template,
            version: 2,
        };
        let reasoning_status = record.reasoning.map_or("unavailable", status);
        let reasoning = record
            .reasoning
            .map(|s| self.seal(&binding.aad("reasoning", reasoning_status), &s.text))
            .transpose()?;
        let rejected = record
            .rejected
            .map(|s| self.seal(&binding.aad("rejected_output", status(s)), &s.text))
            .transpose()?;
        let (nonce, ciphertext) = reasoning.unzip();
        let (rejected_nonce, rejected_ciphertext) = rejected.unzip();
        sqlx::query(
            "INSERT INTO reasoning_attempts (attempt_id, decision_id, outcome, checkpoint_revision,
                template_version, aad_version, segment_status, nonce, ciphertext, failure_code,
                failure_field, rejected_status, rejected_nonce, rejected_ciphertext)
             VALUES (?, ?, ?, ?, ?, 2, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(&attempt)
        .bind(&job.receipt_id)
        .bind(record.outcome)
        .bind(record.revision)
        .bind(record.template)
        .bind(reasoning_status)
        .bind(nonce)
        .bind(ciphertext)
        .bind(record.failure.0)
        .bind(record.failure.1)
        .bind(record.rejected.map(status))
        .bind(rejected_nonce)
        .bind(rejected_ciphertext)
        .execute(&mut **tx)
        .await?;
        Ok(attempt)
    }

    /// Store the output of a failed attempt when the operator opted in.
    /// Returns the attempt ID for the `inference_failed` event.
    pub(super) async fn record_failed_attempt(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        job: &Job,
        error: &InferenceError,
        output: Option<RejectedOutput>,
    ) -> Result<Option<String>> {
        let Some(output) = output.filter(|_| self.config.reasoning.capture_rejected_decision)
        else {
            return Ok(None);
        };
        let (outcome, failure) = match error {
            InferenceError::RejectedDecision { rejection, .. } => (
                "rejected",
                (rejection.map(|r| r.code), rejection.map(|r| r.field)),
            ),
            InferenceError::DecodeFailed(code) => ("decode_failed", (Some(code.as_str()), None)),
            _ => ("decode_failed", (None, None)),
        };
        let (_, revision, template) = self.inference_identity();
        let record = AttemptRecord {
            outcome,
            revision,
            template,
            reasoning: output.reasoning.as_ref(),
            rejected: Some(&output.answer),
            failure,
        };
        self.record_attempt(tx, job, record).await.map(Some)
    }

    /// The committed attempt's reasoning, for the original endpoint. A
    /// separate grant is required even for the owner/operator. Reads are audited.
    pub async fn read_reasoning(&self, p: &Principal, id: &str, decision: &str) -> Result<Value> {
        let mut value = self.read_attempt_row(p, id, decision, None).await?;
        let object = value.as_object_mut().ok_or(Error::Crypto)?;
        for key in [
            "attempt_id",
            "outcome",
            "failure_code",
            "failure_field",
            "rejected_output",
        ] {
            object.remove(key);
        }
        Ok(value)
    }

    /// One attempt with its reasoning and any rejected output.
    pub async fn read_attempt(
        &self,
        p: &Principal,
        id: &str,
        decision: &str,
        attempt: &str,
    ) -> Result<Value> {
        self.read_attempt_row(p, id, decision, Some(attempt)).await
    }

    async fn read_attempt_row(
        &self,
        p: &Principal,
        id: &str,
        decision: &str,
        attempt: Option<&str>,
    ) -> Result<Value> {
        p.allows(id, &[Role::Reasoning, Role::Operator])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let row = sqlx::query(
            "SELECT * FROM reasoning_attempts WHERE decision_id = ?
             AND (attempt_id = ? OR (? IS NULL AND outcome = 'committed'))",
        )
        .bind(decision)
        .bind(attempt)
        .bind(attempt)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
        let attempt_id: String = row.get("attempt_id");
        let outcome: String = row.get("outcome");
        let revision: String = row.get("checkpoint_revision");
        let template: String = row.get("template_version");
        let binding = Binding {
            life: id,
            decision,
            attempt: &attempt_id,
            outcome: &outcome,
            revision: &revision,
            template: &template,
            version: row.get("aad_version"),
        };
        let status: String = row.get("segment_status");
        let text = self.unseal(
            &binding.aad("reasoning", &status),
            Some(&status),
            row.get("nonce"),
            row.get("ciphertext"),
        )?;
        let rejected_status: Option<String> = row.get("rejected_status");
        let rejected = match &rejected_status {
            None => Value::Null,
            Some(st) => json!({"status": st, "text": self.unseal(
                &binding.aad("rejected_output", st),
                Some(st),
                row.get("rejected_nonce"),
                row.get("rejected_ciphertext"),
            )?}),
        };
        event(
            &mut tx,
            "reasoning_access",
            "observer",
            decision,
            json!({"actor_id": p.actor_id, "attempt_id": attempt}),
        )
        .await?;
        tx.commit().await?;
        Ok(
            json!({"attempt_id": attempt_id, "outcome": outcome, "status": status, "text": text,
            "checkpoint_revision": revision, "template_version": template,
            "failure_code": row.get::<Option<String>, _>("failure_code"),
            "failure_field": row.get::<Option<String>, _>("failure_field"),
            "rejected_output": rejected}),
        )
    }

    /// Clear reasoning and rejected output of every attempt for a decision.
    pub async fn delete_reasoning(
        &self,
        p: &Principal,
        id: &str,
        decision: &str,
        key: &str,
    ) -> Result<Value> {
        self.delete_attempts(p, id, decision, None, key).await
    }

    /// Clear reasoning and rejected output of one attempt.
    pub async fn delete_attempt(
        &self,
        p: &Principal,
        id: &str,
        decision: &str,
        attempt: &str,
        key: &str,
    ) -> Result<Value> {
        self.delete_attempts(p, id, decision, Some(attempt), key)
            .await
    }

    async fn delete_attempts(
        &self,
        p: &Principal,
        id: &str,
        decision: &str,
        attempt: Option<&str>,
        key: &str,
    ) -> Result<Value> {
        p.allows(id, &[Role::Reasoning, Role::Operator])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        let cid = command_id(p, key)?;
        let hash = digest(&format!(
            "delete-reasoning:{decision}:{}",
            attempt.unwrap_or("")
        ));
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        let rows = sqlx::query(
            "UPDATE reasoning_attempts SET nonce = NULL, ciphertext = NULL, segment_status = 'deleted',
                rejected_nonce = NULL, rejected_ciphertext = NULL,
                rejected_status = CASE WHEN rejected_status IS NULL THEN NULL ELSE 'deleted' END
             WHERE decision_id = ? AND (? IS NULL OR attempt_id = ?)",
        )
        .bind(decision)
        .bind(attempt)
        .bind(attempt)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if rows == 0 {
            return Err(Error::NotFound);
        }
        event(
            &mut tx,
            "reasoning_deleted",
            "observer",
            decision,
            json!({"actor_id": p.actor_id, "attempt_id": attempt}),
        )
        .await?;
        let value = json!({"status":"deleted"});
        save_command(&mut tx, &cid, &hash, &value).await?;
        tx.commit().await?;
        Ok(value)
    }

    /// Trusted adapter-only capture; never an HTTP mutation or model tool.
    pub async fn capture_reasoning(
        &self,
        job: &Job,
        revision: &str,
        template: &str,
        text: &str,
    ) -> Result<()> {
        let pool = self.pool(&job.life_id).await?;
        let mut tx = pool.begin().await?;
        let life = state(&mut tx).await?;
        if life.status != "running" || life.epoch != job.epoch {
            return Err(Error::Stale);
        }
        let current: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inbox_attempts AS a JOIN inbox AS i USING (receipt_id) WHERE a.receipt_id = ? AND a.reservation_id = ? AND i.job_status = 'processing' AND i.claim_epoch = ?")
            .bind(&job.receipt_id).bind(&job.reservation_id).bind(job.epoch).fetch_one(&mut *tx).await?;
        if current != 1 {
            return Err(Error::Stale);
        }
        let segment = ReasoningSegment {
            text: text.to_owned(),
            truncated: false,
        };
        let record = AttemptRecord {
            outcome: "committed",
            revision,
            template,
            reasoning: Some(&segment),
            rejected: None,
            failure: (None, None),
        };
        self.record_attempt(&mut tx, job, record).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        clock::TestClock,
        inference::{Rejection, capped_output},
    };

    const SEED: &str = include_str!("../../examples/mara.toml");

    fn principal(scope: &str, role: Role) -> Principal {
        Principal {
            actor_id: "creator".into(),
            display_name: "Creator".into(),
            role,
            life_scope: scope.into(),
        }
    }

    async fn fixture(capture: bool) -> (tempfile::TempDir, Arc<Store>, Arc<TestClock>, String) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("engine.toml"), format!(
            "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n[basalt]\naddress='127.0.0.1:18080'\nmodel='fixture'\nrevision='fixture-v1'\n[reasoning]\ncapture_rejected_decision={capture}\n"
        )).unwrap();
        let clock = Arc::new(TestClock::default());
        let store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
        let owner = principal("*", Role::Operator);
        let id = store.create(&owner, "life", SEED, "UTC").await.unwrap().id;
        store
            .deliver(&owner, &id, "m", "Hello there")
            .await
            .unwrap();
        (dir, store, clock, id)
    }

    fn output(answer: &str, reasoning: Option<&str>) -> RejectedOutput {
        RejectedOutput {
            answer: capped_output(answer, false),
            reasoning: reasoning.map(|text| ReasoningSegment {
                text: text.into(),
                truncated: false,
            }),
        }
    }

    /// Fail the claimed job and return the stored attempt ID, if any.
    async fn fail(
        store: &Store,
        id: &str,
        error: InferenceError,
        captured: RejectedOutput,
    ) -> Value {
        let job = store.claim().await.unwrap().unwrap();
        store
            .fail_inference_with_details(&job, &error, Value::Null, json!({}), Some(captured))
            .await
            .unwrap();
        let events = store
            .events(&principal("*", Role::Operator), id, 0)
            .await
            .unwrap();
        events
            .iter()
            .rfind(|e| e.kind == "inference_failed")
            .unwrap()
            .payload["attempt_id"]
            .clone()
    }

    #[tokio::test]
    async fn rejected_output_is_audited_and_absent_everywhere_else() {
        let (_dir, store, clock, id) = fixture(true).await;
        // A decode failure is retried; its raw text must stay out of the retry.
        let raw = fail(
            &store,
            &id,
            InferenceError::DecodeFailed("trailing_text".into()),
            output("{} RAW_CANARY", Some("THOUGHT_CANARY")),
        )
        .await;
        clock.advance(Duration::from_secs(10));
        let retry = store.claim().await.unwrap().unwrap();
        let prompt = store.inference_request(&retry).await.unwrap().prompt;
        assert!(prompt.contains("trailing_text"));
        let rejection = InferenceError::RejectedDecision {
            reason: "action failed validation",
            rejection: Some(Rejection {
                code: "review.cycle_mismatch",
                field: "review.cycle_id",
            }),
        };
        let decision = r#"{"action":{"kind":"wait"},"note":"REJECTED_CANARY"}"#;
        store
            .fail_inference_with_details(
                &retry,
                &rejection,
                Value::Null,
                json!({}),
                Some(output(decision, None)),
            )
            .await
            .unwrap();
        let events = store
            .events(&principal("*", Role::Operator), &id, 0)
            .await
            .unwrap();
        let attempt = events
            .iter()
            .rfind(|e| e.kind == "inference_failed")
            .unwrap()
            .payload["attempt_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let attempt = attempt.as_str();
        assert_ne!(raw.as_str(), Some(attempt));

        for role in [Role::Observer, Role::Participant] {
            let reader = principal(&id, role);
            let events = store.events(&reader, &id, 0).await.unwrap_or_default();
            let status = store.inspect_status(&reader, &id).await.ok();
            let seen = format!(
                "{prompt}{}{status:?}",
                serde_json::to_string(&events).unwrap()
            );
            assert!(!seen.contains("CANARY"));
            assert!(matches!(
                store
                    .read_attempt(&reader, &id, &retry.receipt_id, attempt)
                    .await,
                Err(Error::Denied)
            ));
        }
        let reader = principal(&id, Role::Reasoning);
        let first = store
            .read_attempt(&reader, &id, &retry.receipt_id, raw.as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(first["rejected_output"]["text"], "{} RAW_CANARY");
        assert_eq!(first["text"], "THOUGHT_CANARY");

        let reader = principal(&id, Role::Reasoning);
        let read = store
            .read_attempt(&reader, &id, &retry.receipt_id, attempt)
            .await
            .unwrap();
        assert_eq!(read["outcome"], "rejected");
        assert_eq!(read["failure_code"], "review.cycle_mismatch");
        assert_eq!(read["failure_field"], "review.cycle_id");
        assert_eq!(read["rejected_output"]["text"], decision);
        assert_eq!(read["rejected_output"]["status"], "complete");
        let events = store
            .events(&principal("*", Role::Operator), &id, 0)
            .await
            .unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "reasoning_access" && e.payload["attempt_id"] == attempt)
        );

        // Deleting the attempt clears reasoning and rejected output together.
        store
            .delete_attempt(&reader, &id, &retry.receipt_id, attempt, "delete-attempt-1")
            .await
            .unwrap();
        let read = store
            .read_attempt(&reader, &id, &retry.receipt_id, attempt)
            .await
            .unwrap();
        assert_eq!(
            (read["status"].as_str(), read["text"].as_str()),
            (Some("deleted"), None)
        );
        assert_eq!(
            read["rejected_output"],
            json!({"status": "deleted", "text": null})
        );
        store.close().await;
    }

    #[tokio::test]
    async fn decode_failures_keep_raw_text_in_attempt_order_with_truncation() {
        let (_dir, store, clock, id) = fixture(true).await;
        let fenced = "```json\n{\"action\":{\"kind\":\"wait\"}}\n```\nI chose to wait.";
        let first = fail(
            &store,
            &id,
            InferenceError::DecodeFailed("code_fence".into()),
            output(fenced, None),
        )
        .await;
        clock.advance(Duration::from_secs(10));
        let second = fail(
            &store,
            &id,
            InferenceError::DecodeFailed("output_limit".into()),
            output(&"Y".repeat(60_000), None),
        )
        .await;
        assert_ne!(first, second);
        let reader = principal(&id, Role::Reasoning);
        let receipt: String =
            sqlx::query_scalar("SELECT decision_id FROM reasoning_attempts LIMIT 1")
                .fetch_one(&store.pool(&id).await.unwrap())
                .await
                .unwrap();
        let read = |attempt: Value| {
            let (store, reader, id, receipt) = (&store, &reader, &id, &receipt);
            async move {
                store
                    .read_attempt(reader, id, receipt, attempt.as_str().unwrap())
                    .await
                    .unwrap()
            }
        };
        let one = read(first).await;
        assert_eq!(one["outcome"], "decode_failed");
        assert_eq!(one["failure_code"], "code_fence");
        assert_eq!(one["rejected_output"]["text"], fenced);
        assert_eq!(one["status"], "unavailable");
        let two = read(second).await;
        assert_eq!(two["rejected_output"]["status"], "truncated");
        assert_eq!(
            two["rejected_output"]["text"].as_str().unwrap().len(),
            crate::inference::MAX_REJECTED_OUTPUT_BYTES
        );
        // The original endpoint still reads only a committed attempt.
        assert!(matches!(
            store.read_reasoning(&reader, &id, &receipt).await,
            Err(Error::NotFound)
        ));
        store.close().await;
    }

    #[tokio::test]
    async fn nothing_is_stored_when_capture_is_off() {
        let (_dir, store, _clock, id) = fixture(false).await;
        let attempt = fail(
            &store,
            &id,
            InferenceError::DecodeFailed("not_json".into()),
            output("RAW_CANARY", None),
        )
        .await;
        assert!(attempt.is_null());
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM reasoning_attempts")
            .fetch_one(&store.pool(&id).await.unwrap())
            .await
            .unwrap();
        assert_eq!(rows, 0);
        store.close().await;
    }

    #[tokio::test]
    async fn legacy_reasoning_rows_migrate_and_still_decrypt_and_delete() {
        let (dir, store, _clock, id) = fixture(false).await;
        let job = store.claim().await.unwrap().unwrap();
        store.finish_scripted(&job).await.unwrap();
        let legacy = Binding {
            life: &id,
            decision: &job.receipt_id,
            attempt: "",
            outcome: "",
            revision: "old-revision",
            template: "old-template",
            version: 1,
        };
        let (nonce, ciphertext) = store
            .seal(&legacy.aad("reasoning", "complete"), "LEGACY_REASONING")
            .unwrap();
        store.close().await;
        drop(store);
        let path = dir.path().join("lives").join(&id).join("life.sqlite");
        let pool = sqlx::SqlitePool::connect(&format!("sqlite:{}", path.display()))
            .await
            .unwrap();
        // Rebuild the schema 34 shape: one reasoning row per receipt.
        for statement in [
            "DROP TABLE reasoning_attempts",
            "CREATE TABLE reasoning (decision_id TEXT PRIMARY KEY, captured_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')), checkpoint_revision TEXT NOT NULL, template_version TEXT NOT NULL, segment_status TEXT NOT NULL, nonce BLOB, ciphertext BLOB)",
            "INSERT INTO reasoning (decision_id, checkpoint_revision, template_version, segment_status) VALUES ('legacy-unavailable', 'r', 't', 'unavailable')",
            "PRAGMA user_version = 34",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO reasoning (decision_id, checkpoint_revision, template_version, segment_status, nonce, ciphertext) VALUES (?, 'old-revision', 'old-template', 'complete', ?, ?)")
            .bind(&job.receipt_id).bind(nonce).bind(ciphertext).execute(&pool).await.unwrap();
        pool.close().await;

        let store = Store::open(dir.path()).await.unwrap();
        let pool = store.pool(&id).await.unwrap();
        let tables: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'reasoning'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(tables, 0);
        let counts: (i64, i64, i64) = sqlx::query_as(
            "SELECT COUNT(*), SUM(aad_version = 1),
                COUNT(rejected_status) + COUNT(rejected_nonce) + COUNT(rejected_ciphertext)
             FROM reasoning_attempts",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // Both legacy rows moved with version 1 AAD and null rejected columns.
        assert_eq!(counts, (2, 2, 0));

        let reader = principal(&id, Role::Reasoning);
        let read = store
            .read_reasoning(&reader, &id, &job.receipt_id)
            .await
            .unwrap();
        assert_eq!(read["text"], "LEGACY_REASONING");
        assert_eq!(read["checkpoint_revision"], "old-revision");
        let other = store
            .read_reasoning(&reader, &id, "legacy-unavailable")
            .await
            .unwrap();
        assert_eq!(other["status"], "unavailable");
        store
            .delete_reasoning(&reader, &id, &job.receipt_id, "delete-legacy-1")
            .await
            .unwrap();
        let read = store
            .read_reasoning(&reader, &id, &job.receipt_id)
            .await
            .unwrap();
        assert_eq!(
            (read["status"].as_str(), read["text"].as_str()),
            (Some("deleted"), None)
        );
        store.close().await;
    }
}
