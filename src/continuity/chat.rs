//! Direct creator chat sees only the two-party conversation.
use super::*;

pub(super) async fn creator_turn(
    tx: &mut Transaction<'_, Sqlite>,
    life: &Life,
    receipt: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM unmuted_inbox
         WHERE receipt_id = ? AND sender_id = ? AND body <> ''
         AND EXISTS (SELECT 1 FROM events WHERE cause_id = unmuted_inbox.receipt_id
                     AND event_kind = 'message' AND audience = 'participant'
                     AND json_extract(payload, '$.sender_id') = unmuted_inbox.sender_id))",
    )
    .bind(receipt)
    .bind(&life.creator_id)
    .fetch_one(&mut **tx)
    .await?)
}

pub(super) async fn transcript(
    tx: &mut Transaction<'_, Sqlite>,
    life: &Life,
    receipt: Option<&str>,
) -> Result<Vec<Value>> {
    let zone = Store::life_zone(tx).await?;
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT json_extract(payload, '$.sender_id'), json_extract(payload, '$.body'), observed_at
         FROM events WHERE event_kind = 'message' AND audience = 'participant'
         AND json_extract(payload, '$.sender_id') IN (?, ?)
         AND event_seq < COALESCE((SELECT event_seq FROM events WHERE event_kind = 'message'
                          AND audience = 'participant' AND cause_id = ? LIMIT 1), 9223372036854775807)
         ORDER BY event_seq DESC LIMIT 12",
    )
    .bind(&life.creator_id)
    .bind(&life.id)
    .bind(receipt)
    .fetch_all(&mut **tx)
    .await?;
    let mut used = 0;
    let mut messages = Vec::new();
    for (sender, body, at) in rows {
        used += body.len();
        if used > 8192 {
            break;
        }
        let role = if sender == life.id {
            "replicant"
        } else {
            "creator"
        };
        messages
            .push(json!({"role": role, "text": body, "at": super::notebook::local_time(zone, at)}));
    }
    messages.reverse();
    Ok(messages)
}

const CONTACT_INTERVAL_MS: i64 = 86_400_000;

impl Store {
    pub(super) fn creator_approach_enabled(&self, id: &str) -> bool {
        self.creator_chat_enabled()
            && self
                .config
                .proactive_creator_chat
                .iter()
                .any(|allowed| allowed == id)
    }

    pub(super) async fn creator_contact_available(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<bool> {
        Ok(!Self::contact_blocked(tx, life, &life.creator_id).await?
            && !Self::contact_muted(tx, &life.id, &life.creator_id).await?
            && !Self::contact_muted(tx, &life.creator_id, &life.id).await?)
    }

    pub(super) async fn creator_approach_turn(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM wake_inputs w JOIN events e ON e.cause_id = w.cause_id
             WHERE w.receipt_id = ? AND e.event_kind = 'creator_contact_opportunity')",
        )
        .bind(receipt)
        .fetch_one(&mut **tx)
        .await?)
    }

    pub(super) async fn offer_creator_approach(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
    ) -> Result<bool> {
        if !self.creator_approach_enabled(&life.id)
            || !Self::creator_contact_available(tx, life).await?
        {
            return Ok(false);
        }
        let last: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(active_ms) FROM events WHERE event_kind IN ('creator_contact_opportunity','creator_approached')",
        )
        .fetch_one(&mut **tx)
        .await?;
        if last.is_some_and(|at| life.active_ms.saturating_sub(at) < CONTACT_INTERVAL_MS) {
            return Ok(false);
        }
        let queued: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inbox WHERE job_status IN ('pending', 'processing')",
        )
        .fetch_one(&mut **tx)
        .await?;
        if queued != 0 {
            return Ok(false);
        }
        // A pending earlier wake gets its own decision first.
        let due: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM scheduled_wakes WHERE due_active_ms <= ?)",
        )
        .bind(life.active_ms)
        .fetch_one(&mut **tx)
        .await?;
        if due {
            return Ok(false);
        }

        let receipt = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO inbox (receipt_id,sender_id,body,job_status) VALUES (?,?,'','pending')",
        )
        .bind(&receipt)
        .bind(&life.id)
        .execute(&mut **tx)
        .await?;
        sqlx::query("INSERT INTO wake_inputs (receipt_id,cause_id) VALUES (?,?)")
            .bind(&receipt)
            .bind(&receipt)
            .execute(&mut **tx)
            .await?;
        event(
            tx,
            "creator_contact_opportunity",
            "observer",
            &receipt,
            json!({}),
        )
        .await?;
        Ok(true)
    }

    /// A message that the life starts itself. It can always do this on a waking
    /// turn of its own, as often as it wants. Only a mute or block stops it.
    pub(super) async fn creator_approach_allowed(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        action: &Action,
    ) -> Result<bool> {
        let (recipient, body) = match action {
            Action::Send { recipient, body } => (recipient, body),
            Action::Approach {
                recipient,
                body,
                reason,
            } if valid_chat_body(reason) && reason.len() <= 512 => (recipient, body),
            _ => return Ok(false),
        };
        Ok(recipient == &life.creator_id
            && valid_chat_body(body)
            && self.creator_chat_enabled()
            && Self::creator_contact_available(tx, life).await?)
    }
}

/// Room for a full draft, its title and a short note.
pub(super) const MAX_CHAT_BYTES: usize = draft::MAX_DRAFT_BYTES + 512;

pub(super) fn valid_chat_body(body: &str) -> bool {
    !body.trim().is_empty()
        && body.len() <= MAX_CHAT_BYTES
        && !body.chars().any(|c| c.is_control() && c != '\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn creator_opt_in_allows_a_first_message_without_a_creator_input() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let clock = Arc::new(crate::clock::TestClock::default());
        let owner = Principal {
            actor_id: "creator".into(),
            display_name: "Creator".into(),
            role: Role::Operator,
            life_scope: "*".into(),
        };
        let store = Store::with_clock(root, clock.clone()).await.unwrap();
        let life = store
            .create(
                &owner,
                "mara-proactive",
                include_str!("../../examples/mara.toml"),
                "UTC",
            )
            .await
            .unwrap();
        let startup = store.claim().await.unwrap().unwrap();
        let response = |job: &Job, action| {
            let mut decision = crate::inference::fixture_decision(&owner.actor_id);
            decision.action = action;
            crate::inference::Response {
                life_id: life.id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: crate::inference::Usage {
                    input_tokens: 3,
                    output_tokens: 5,
                },
            }
        };
        store
            .finish_response(&startup, response(&startup, Action::Wait {}))
            .await
            .unwrap();
        assert!(store.claim().await.unwrap().is_none());
        store.close().await;
        drop(store);
        let live = std::env::var_os("REPLICANT_PROACTIVE_LIVE_CONFIG");
        let mut config = if let Some(path) = &live {
            crate::config::EngineConfig::read(Path::new(path)).unwrap()
        } else {
            crate::config::EngineConfig {
                basalt: Some(crate::basalt::BasaltConfig {
                    address: "127.0.0.1:18080".parse().unwrap(),
                    model: "fixture".into(),
                    revision: "fixture-v1".into(),
                }),
                ..Default::default()
            }
        };
        config.proactive_creator_chat = vec![life.id.clone()];
        std::fs::write(root.join("engine.toml"), toml::to_string(&config).unwrap()).unwrap();
        let store = Store::with_clock(root, clock.clone()).await.unwrap();
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert!(prompt.get("creator_contact_opportunity").is_some());
        assert!(prompt.get("message").is_none());
        assert!(prompt.get("drafts").is_none());
        if live.is_some() {
            use crate::inference::Provider;
            let provider =
                crate::local_worker::LocalWorkerProvider::new(config.local_worker.unwrap())
                    .unwrap();
            let response = provider
                .generate(request, tokio_util::sync::CancellationToken::new())
                .await
                .unwrap();
            let initiated = matches!(response.decision.action, Action::Approach { .. });
            assert!(initiated || matches!(response.decision.action, Action::Wait {}));
            store.finish_response(&job, response).await.unwrap();
            let messages = store
                .events(&owner, &life.id, 0)
                .await
                .unwrap()
                .into_iter()
                .filter(|event| event.kind == "message" && event.payload["sender_id"] == life.id)
                .count();
            assert_eq!(messages, usize::from(initiated));
            eprintln!("Live model initiated a conversation: {initiated}");
            provider.shutdown().await;
            store.close().await;
            return;
        }
        store
            .finish_response(
                &job,
                response(
                    &job,
                    Action::Approach {
                        recipient: owner.actor_id.clone(),
                        body: "Would you like to talk about a book?".into(),
                        reason: "I want to share a reading interest.".into(),
                    },
                ),
            )
            .await
            .unwrap();
        let events = store.events(&owner, &life.id, 0).await.unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "message")
                .count(),
            1
        );
        assert!(events.iter().any(|event| event.kind == "message"
            && event.audience == "participant"
            && event.payload["sender_id"] == life.id
            && event.payload["body"] == "Would you like to talk about a book?"));
        assert!(
            !serde_json::to_string(&events)
                .unwrap()
                .contains("I want to share a reading interest.")
        );
        assert!(store.claim().await.unwrap().is_none());
        // Idle turns can also message the creator, as often as the life wants.
        for body in ["I'm here, I need time.", "I'm back."] {
            clock.advance(Duration::from_secs(300));
            let idle = store.claim().await.unwrap().unwrap();
            let prompt: Value =
                serde_json::from_str(&store.inference_request(&idle).await.unwrap().prompt)
                    .unwrap();
            assert_eq!(prompt["wake"]["kind"], "idle");
            assert!(prompt["creator_contact"].is_string());
            let send = Action::Send {
                recipient: owner.actor_id.clone(),
                body: body.into(),
            };
            store
                .finish_response(&idle, response(&idle, send))
                .await
                .unwrap();
            let events = store.events(&owner, &life.id, 0).await.unwrap();
            assert!(
                events
                    .iter()
                    .any(|event| event.kind == "message" && event.payload["body"] == body)
            );
        }
        store
            .transition(&owner, &life.id, "pause", "paused")
            .await
            .unwrap();
        clock.advance(Duration::from_secs(48 * 3600));
        assert!(store.claim().await.unwrap().is_none());
        store.close().await;
    }
}
