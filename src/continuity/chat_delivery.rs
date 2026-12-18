//! Journal-sequence fencing and factual queue context for creator replies.
use super::*;

pub(super) const BACKGROUND_AGING_MS: i64 = 30_000;

impl Store {
    pub(super) async fn deferred_creator_source(
        tx: &mut Transaction<'_, Sqlite>,
        receipt: &str,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT w.cause_id FROM wake_inputs w JOIN inbox i ON i.receipt_id=w.receipt_id
             WHERE w.receipt_id=? AND i.body='' AND i.sender_id=(SELECT creator_id FROM identity)",
        )
        .bind(receipt)
        .fetch_optional(&mut **tx)
        .await?)
    }

    pub(super) async fn schedule_creator_followup(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        source: &str,
        receipt: &str,
        delay_seconds: u64,
    ) -> Result<()> {
        let next = Uuid::new_v4().to_string();
        let due = life.active_ms.saturating_add((delay_seconds * 1000) as i64);
        sqlx::query(
            "INSERT INTO inbox (receipt_id,sender_id,body,job_status) VALUES (?,?,'','pending')",
        )
        .bind(&next)
        .bind(&life.creator_id)
        .execute(&mut **tx)
        .await?;
        sqlx::query("INSERT INTO wake_inputs VALUES (?,?)")
            .bind(&next)
            .bind(source)
            .execute(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO inbox_attempts (receipt_id,reservation_id,retry_after_active_ms) VALUES (?, ?, ?)")
            .bind(&next).bind(&next).bind(due).execute(&mut **tx).await?;
        event(
            tx,
            "wake_scheduled",
            "observer",
            receipt,
            json!({"kind":"creator_reply_followup","due_active_ms":due}),
        )
        .await?;
        Ok(())
    }

    pub(super) async fn record_creator_reply_context(
        tx: &mut Transaction<'_, Sqlite>,
        job: &Job,
    ) -> Result<()> {
        let source = Self::deferred_creator_source(tx, &job.receipt_id).await?;
        let through =
            super::compaction::source_cutoff(tx, source.as_deref().unwrap_or(&job.receipt_id))
                .await?;
        sqlx::query("INSERT OR IGNORE INTO creator_reply_contexts VALUES (?,?)")
            .bind(&job.reservation_id)
            .bind(through)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    pub(super) async fn creator_queue_context(
        tx: &mut Transaction<'_, Sqlite>,
        job: &Job,
    ) -> Result<Value> {
        let (arrived, ahead, claimed, received_at, started_at): (i64, i64, i64, String, String) = sqlx::query_as(
            "SELECT i.enqueued_active_ms,
               COALESCE(json_extract(e.payload,'$.queued_behind'),0),
               COALESCE((SELECT w.active_ms FROM events w WHERE w.cause_id=e.cause_id AND w.event_kind='work_reserved'
                 ORDER BY w.event_seq DESC LIMIT 1),e.active_ms), e.observed_at,
               COALESCE((SELECT w.observed_at FROM events w WHERE w.cause_id=e.cause_id AND w.event_kind='work_reserved'
                 ORDER BY w.event_seq DESC LIMIT 1),e.observed_at)
             FROM inbox_active_time i JOIN events e ON e.cause_id=i.receipt_id
             WHERE i.receipt_id=? AND e.event_kind='message'",
        ).bind(&job.receipt_id).fetch_one(&mut **tx).await?;
        let wall_wait = chrono::DateTime::parse_from_rfc3339(&started_at)
            .ok()
            .zip(chrono::DateTime::parse_from_rfc3339(&received_at).ok())
            .map_or(0, |(started, received)| {
                (started - received).num_milliseconds().max(0)
            });
        Ok(json!({
            "queued_behind_at_delivery":ahead,
            "queue_wait_ms":claimed.saturating_sub(arrived).max(0).max(wall_wait),
            "cause":if ahead>0 {"Other work was already pending or processing at delivery."} else {"The engine queued this input until a worker and inference resources were available."},
            "instructions":"Queue time is operational. Do not describe this delay as a personal choice to be silent. A deliberate wait is recorded separately when you choose that action."
        }))
    }

    pub(super) async fn invalidate_stale_creator_reply(
        &self,
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        job: &Job,
    ) -> Result<bool> {
        let Some(through): Option<i64> = sqlx::query_scalar(
            "SELECT through_seq FROM creator_reply_contexts WHERE reservation_id=?",
        )
        .bind(&job.reservation_id)
        .fetch_optional(&mut **tx)
        .await?
        else {
            return Ok(false);
        };
        let deferred = Self::deferred_creator_source(tx, &job.receipt_id)
            .await?
            .is_some();
        let latest: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(e.event_seq) FROM events e JOIN unmuted_inbox i ON i.receipt_id=e.cause_id
             WHERE e.event_kind='message' AND e.audience='participant'
               AND i.sender_id=? AND (i.job_status='pending' OR ?) AND e.event_seq>?",
        )
        .bind(&life.creator_id)
        .bind(deferred)
        .bind(through)
        .fetch_one(&mut **tx)
        .await?;
        let Some(latest) = latest else {
            return Ok(false);
        };
        if deferred {
            sqlx::query("UPDATE inbox SET job_status='done',claim_epoch=NULL WHERE receipt_id=?")
                .bind(&job.receipt_id)
                .execute(&mut **tx)
                .await?;
            event(tx, "creator_reply_superseded", "observer", &job.receipt_id,
                json!({"saw_through_sequence":through,"newer_creator_sequence":latest,"deferred_followup":true})).await?;
            return Ok(true);
        }
        let previous: Option<(i64, i64)> =
            sqlx::query_as("SELECT stale_attempts,retry_after_active_ms FROM creator_reply_state")
                .fetch_optional(&mut **tx)
                .await?;
        let attempts = previous
            .filter(|(_, after)| *after == 0)
            .map_or(1, |(n, _)| n + 1);
        let retry_at = if attempts >= i64::from(self.config.max_inference_attempts) {
            life.active_ms
                .saturating_add(self.config.retry_backoff_ms.max(1_000) as i64)
        } else {
            0
        };
        sqlx::query("INSERT INTO creator_reply_state VALUES (1,?,?) ON CONFLICT(singleton)
            DO UPDATE SET stale_attempts=excluded.stale_attempts,retry_after_active_ms=excluded.retry_after_active_ms")
            .bind(attempts).bind(retry_at).execute(&mut **tx).await?;
        sqlx::query("UPDATE inbox SET job_status='pending',claim_epoch=NULL WHERE receipt_id=?")
            .bind(&job.receipt_id)
            .execute(&mut **tx)
            .await?;
        event(tx, "creator_reply_superseded", "observer", &job.receipt_id, json!({
            "saw_through_sequence":through,"newer_creator_sequence":latest,"retry_after_active_ms":retry_at
        })).await?;
        Ok(true)
    }

    pub(super) async fn complete_creator_burst(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        job: &Job,
    ) -> Result<Option<i64>> {
        let Some(through): Option<i64> = sqlx::query_scalar(
            "SELECT through_seq FROM creator_reply_contexts WHERE reservation_id=?",
        )
        .bind(&job.reservation_id)
        .fetch_optional(&mut **tx)
        .await?
        else {
            return Ok(None);
        };
        sqlx::query(
            "UPDATE inbox SET job_status='done',claim_epoch=NULL WHERE job_status='pending' AND sender_id=?
             AND receipt_id IN (SELECT e.cause_id FROM events e JOIN unmuted_inbox i ON i.receipt_id=e.cause_id
               WHERE e.event_kind='message' AND e.audience='participant' AND e.event_seq<=?)",
        ).bind(&life.creator_id).bind(through).execute(&mut **tx).await?;
        sqlx::query("DELETE FROM creator_reply_state")
            .execute(&mut **tx)
            .await?;
        Ok(Some(through))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        clock::TestClock,
        inference::{Provider, Script, ScriptedProvider, fixture_decision},
        policy::NotebookAction,
    };

    const SEED: &str = include_str!("../../examples/mara.toml");

    fn owner() -> Principal {
        Principal {
            actor_id: "creator".into(),
            display_name: "Creator".into(),
            role: Role::Operator,
            life_scope: "*".into(),
        }
    }

    async fn fixture(budget: u32) -> (tempfile::TempDir, Arc<Store>, Arc<TestClock>, String) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("engine.toml"), format!(
            "context_tokens=32768\nmax_output_tokens=1024\nlife_tokens_per_active_hour={budget}\nhost_tokens_per_wall_hour=4194304\n[basalt]\naddress='127.0.0.1:18080'\nmodel='fixture'\nrevision='fixture-v1'\n"
        )).unwrap();
        let clock = Arc::new(TestClock::default());
        let store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
        let id = store
            .create(&owner(), "life", SEED, "UTC")
            .await
            .unwrap()
            .id;
        (dir, store, clock, id)
    }

    async fn say(store: &Store, life: &str, name: &str, body: &str) -> String {
        store.deliver(&owner(), life, name, body).await.unwrap()["receipt_id"]
            .as_str()
            .unwrap()
            .into()
    }

    async fn choose(
        job: &Job,
        request: crate::inference::Request,
        action: Action,
    ) -> crate::inference::Response {
        let mut decision = fixture_decision(&job.creator_id);
        decision.action = action;
        scripted(job, request, decision).await
    }

    async fn scripted(
        job: &Job,
        request: crate::inference::Request,
        decision: crate::inference::Decision,
    ) -> crate::inference::Response {
        ScriptedProvider::new([Script {
            life_id: job.life_id.clone(),
            prompt: request.prompt.clone(),
            output: serde_json::to_string(&decision).unwrap(),
            delay: Duration::ZERO,
        }])
        .generate(request, tokio_util::sync::CancellationToken::new())
        .await
        .unwrap()
    }

    fn reply(text: &str) -> Action {
        Action::Send {
            recipient: "creator".into(),
            body: text.into(),
        }
    }

    #[tokio::test]
    async fn chat_and_autonomy_share_state_and_chat_sees_new_appraisal_and_goal() {
        use crate::inference::{Appraisal, GoalChange};
        let (_dir, store, _clock, id) = fixture(4194304).await;
        let work = crate::reading_demo::story();
        store
            .grant_work(&owner(), &id, "short-work", &work)
            .await
            .unwrap();
        let first = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&first).await.unwrap();
        let read = Action::Read {
            work_id: work.work_id.clone(),
            revision: work.revision(),
        };
        store
            .finish_response(&first, choose(&first, request, read).await)
            .await
            .unwrap();

        let observation = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&observation).await.unwrap();
        let autonomous: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(
            autonomous["appraisal_opportunity"]["encounter_id"],
            first.receipt_id
        );
        store.release(&observation).await.unwrap();
        say(&store, &id, "before", "How are you doing?").await;
        let chat = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&chat).await.unwrap();
        let before: Value = serde_json::from_str(&request.prompt).unwrap();
        for key in [
            "identity",
            "felt_state",
            "drives",
            "goals",
            "notebook",
            "relationships",
            "commitments",
            "recent_activity",
            "tendencies",
        ] {
            assert_eq!(autonomous[key], before[key], "{key}");
        }
        for key in [
            "expanded_seed",
            "baseline_valence",
            "reactivity",
            "sensitivity",
            "reasoning",
            "experiment",
        ] {
            assert!(!request.prompt.contains(&format!(r#""{key}""#)));
        }
        store
            .finish_response(&chat, choose(&chat, request, Action::DeclineReply {}).await)
            .await
            .unwrap();

        let observation = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&observation).await.unwrap();
        let mut decision = fixture_decision("creator");
        decision.action = Action::Wait {};
        decision.appraisal = Some(Appraisal {
            encounter_id: first.receipt_id.clone(),
            valence_impulse: -0.25,
            arousal_impulse: 0.25,
            curiosity_delta: 0.0,
        });
        decision.goal = Some(GoalChange::SetReading {
            encounter_id: first.receipt_id,
            intention: "Revisit the ending".into(),
            expires_after_seconds: 3600,
        });
        store
            .finish_response(
                &observation,
                scripted(&observation, request, decision).await,
            )
            .await
            .unwrap();
        say(&store, &id, "after", "And now?").await;
        let chat = store.claim().await.unwrap().unwrap();
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&chat).await.unwrap().prompt).unwrap();
        assert_ne!(
            before["felt_state"]["arousal"],
            prompt["felt_state"]["arousal"]
        );
        assert_eq!(prompt["goals"][0]["intention"], "Revisit the ending");
        assert_eq!(prompt["recent_activity"][0]["kind"], "goal_created");

        let events = store.events(&owner(), &id, 0).await.unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "policy_audit" && e.payload["creator_response"] == "declined")
        );
        assert!(
            !events
                .iter()
                .any(|e| e.kind == "message" && e.payload["sender_id"] == id)
        );
    }

    #[tokio::test]
    async fn creator_relationship_opportunities_and_bounds_apply_even_without_a_reply() {
        use crate::inference::{RelationshipAppraisal, RelationshipEvidence};
        let (_dir, store, _clock, id) = fixture(4194304).await;
        let earlier = say(&store, &id, "earlier", "Another moment in the same burst.").await;
        for n in 0..3 {
            say(
                &store,
                &id,
                &format!("chat-{n}"),
                "This changes how I see things.",
            )
            .await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let source = if n == 0 { &earlier } else { &job.receipt_id };
            assert!(
                prompt["relationship_opportunities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|o| o["evidence"]["receipt_id"] == *source)
            );
            let mut decision = fixture_decision("creator");
            decision.action = Action::Wait {};
            decision.relationship = Some(RelationshipAppraisal {
                participant_id: "creator".into(),
                evidence: RelationshipEvidence::Message {
                    receipt_id: source.clone(),
                },
                trust_delta: -0.1,
                affection_delta: 0.05,
                attachment_delta: 0.05,
                reason: "I appreciated hearing that.".into(),
            });
            store
                .finish_response(&job, scripted(&job, request, decision).await)
                .await
                .unwrap();
        }
        let events = store.events(&owner(), &id, 0).await.unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "relationship_appraised")
                .count(),
            2
        );
        assert!(
            events
                .iter()
                .any(|e| e.kind == "relationship_appraisal_rejected"
                    && e.payload["reason"] == "daily_delta_limit")
        );
        let current = store.inspect_status(&owner(), &id).await.unwrap();
        let relationship = &current["relationships"]["items"][0];
        assert!((relationship["trust"].as_f64().unwrap() - 0.55).abs() < 1e-9);
        assert_eq!(relationship["attachment"], 0.1);
    }

    #[tokio::test]
    async fn deferred_replies_keep_the_original_input_and_respect_new_messages_pause_mute_and_block()
     {
        for case in ["deliver", "pause", "mute", "block", "newer"] {
            let (_dir, store, clock, id) = fixture(4194304).await;
            let original = format!("Original message for {case}");
            say(&store, &id, case, &original).await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let mut decision = fixture_decision("creator");
            decision.action = Action::Wait {};
            decision.next_wake_seconds = Some(60);
            store
                .finish_response(&job, scripted(&job, request, decision).await)
                .await
                .unwrap();
            let status = store.inspect_status(&owner(), &id).await.unwrap();
            assert_eq!(
                status["last_creator_turn"]["creator_response"], "deferred",
                "{case}"
            );
            assert_eq!(status["work_state"], "awaiting_followup");
            assert!(store.claim().await.unwrap().is_none());
            clock.advance(Duration::from_secs(61));
            let followup = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&followup).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            assert_eq!(prompt["message"], original);
            assert!(prompt["creator_reply_followup"].is_string());
            assert!(
                prompt["relationship_opportunities"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            match case {
                "pause" => {
                    store
                        .transition(&owner(), &id, "pause-followup", "paused")
                        .await
                        .unwrap();
                }
                "mute" => {
                    store
                        .set_contact_mute(&owner(), &id, "mute-followup", true)
                        .await
                        .unwrap();
                }
                "block" => {
                    store
                        .set_contact_boundary(&owner(), &id, "block-followup", true)
                        .await
                        .unwrap();
                }
                "newer" => {
                    say(
                        &store,
                        &id,
                        "new-arrival",
                        "New message before the delayed reply",
                    )
                    .await;
                }
                _ => {}
            }
            let summary = format!("Follow-up for {case}");
            let result = store
                .finish_response(&followup, choose(&followup, request, reply(&summary)).await)
                .await;
            if case == "pause" {
                assert!(matches!(result, Err(Error::Stale)));
                store
                    .transition(&owner(), &id, "resume-followup", "running")
                    .await
                    .unwrap();
                let resumed = store.claim().await.unwrap().unwrap();
                let request = store.inference_request(&resumed).await.unwrap();
                store
                    .finish_response(
                        &resumed,
                        choose(&resumed, request, Action::DeclineReply {}).await,
                    )
                    .await
                    .unwrap();
            }
            if case == "mute" {
                store
                    .set_contact_mute(&owner(), &id, "unmute-followup", false)
                    .await
                    .unwrap();
            }
            if case == "block" {
                store
                    .set_contact_boundary(&owner(), &id, "unblock-followup", false)
                    .await
                    .unwrap();
            }
            let events = store.events(&owner(), &id, 0).await.unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|e| e.kind == "message" && e.payload["body"] == summary)
                    .count(),
                usize::from(case == "deliver"),
                "{case}"
            );
        }
    }

    #[tokio::test]
    async fn a_life_sees_safe_diagnostics_for_its_own_decision_failure() {
        use crate::{continuity::inference_feedback, inference::InferenceError};
        let (_dir, store, _clock, id) = fixture(4194304).await;
        say(
            &store,
            &id,
            "failed",
            "A private user message about the river",
        )
        .await;
        let failed = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&failed).await.unwrap();
        let response = choose(&failed, request.clone(), reply("Personal proposed text")).await;
        store
            .fail_inference_with_details(
                &failed,
                &InferenceError::RejectedDecision {
                    reason: "action failed validation",
                    rejection: Some(crate::inference::Rejection {
                        code: "review.cycle_mismatch",
                        field: "review.cycle_id",
                    }),
                },
                inference_feedback::prompt_shape(&request),
                inference_feedback::decision_shape(&response.decision),
                None,
            )
            .await
            .unwrap();
        say(&store, &id, "after-failure", "Try something else").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        let failure = &prompt["recent_inference_errors"][0];
        assert_eq!(failure["stage"], "decision_validation");
        assert_eq!(failure["output"]["action"], "send");
        assert_eq!(failure["rejection_code"], "review.cycle_mismatch");
        assert_eq!(failure["rejection_field"], "review.cycle_id");
        assert!(failure["decode_reason"].is_null());
        assert_eq!(failure["output"]["has_note"], false);
        assert!(failure["output"]["rating_count"].is_null());
        assert!(failure["prompt"]["task_instructions"]["creator_chat"].is_string());
        assert!(!failure.to_string().contains("Personal proposed text"));
        assert!(!failure.to_string().contains("message about the river"));
    }

    #[tokio::test]
    async fn malformed_creator_generation_gets_one_retry_with_failure_context() {
        use crate::inference::InferenceError;
        let (_dir, store, clock, id) = fixture(4194304).await;
        let receipt = say(&store, &id, "malformed", "Could you answer my question?").await;
        let first = store.claim().await.unwrap().unwrap();
        assert_eq!(first.receipt_id, receipt);
        store
            .fail_inference(&first, &InferenceError::DecodeFailed("code_fence".into()))
            .await
            .unwrap();
        assert!(store.claim().await.unwrap().is_none());
        clock.advance(Duration::from_secs(10));
        let retry = store.claim().await.unwrap().unwrap();
        assert_eq!(retry.receipt_id, receipt);
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&retry).await.unwrap().prompt).unwrap();
        assert_eq!(prompt["message"], "Could you answer my question?");
        assert_eq!(
            prompt["recent_inference_errors"][0]["retry_scheduled"],
            true
        );
        store
            .fail_inference(&retry, &InferenceError::InvalidDecision)
            .await
            .unwrap();
        clock.advance(Duration::from_secs(60));
        assert!(store.claim().await.unwrap().is_none());
        let events = store.events(&owner(), &id, 0).await.unwrap();
        let failures: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "inference_failed")
            .collect();
        assert_eq!(failures.len(), 2);
        assert_eq!(failures[1].payload["retry_scheduled"], false);
        assert_eq!(failures[0].payload["decode_reason"], "code_fence");
    }

    async fn reviewable_exchange(store: &Store, id: &str) {
        say(store, id, "opening", "I have a project.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let reply = choose(&job, request, reply("Why are you building it?")).await;
        store.finish_response(&job, reply).await.unwrap();
        say(
            store,
            id,
            "answer",
            "To see whether a point of view develops.",
        )
        .await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let wait = choose(&job, request, Action::Wait {}).await;
        store.finish_response(&job, wait).await.unwrap();
    }

    #[tokio::test]
    async fn review_waits_for_pending_creator_messages_and_backs_off_after_deadlines() {
        use crate::inference::InferenceError;
        let (_dir, store, clock, id) = fixture(4194304).await;
        reviewable_exchange(&store, &id).await;
        // A creator message on retry backoff still blocks the review.
        say(&store, &id, "later", "One more thing.").await;
        let job = store.claim().await.unwrap().unwrap();
        store
            .fail_inference(&job, &InferenceError::InvalidDecision)
            .await
            .unwrap();
        assert!(
            store.claim().await.unwrap().is_none(),
            "message is on backoff"
        );
        assert!(store.claim_conversation_review().await.unwrap().is_none());
        clock.advance(Duration::from_secs(10));
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let wait = choose(&job, request, Action::Wait {}).await;
        store.finish_response(&job, wait).await.unwrap();

        // Review uses the profile limits by default.
        let review = store.claim_conversation_review().await.unwrap().unwrap();
        let request = store.inference_request(&review).await.unwrap();
        assert_eq!(request.profile.max_output_tokens, 1024);
        assert_eq!(request.profile.timeout_ms, 61000);
        // Consecutive deadline failures wait 60 s, then 120 s.
        let mut current = review.clone();
        for wait_s in [60, 120] {
            store
                .fail_inference(&current, &InferenceError::Timeout)
                .await
                .unwrap();
            clock.advance(Duration::from_secs(wait_s - 2));
            assert!(
                store.claim_conversation_review().await.unwrap().is_none(),
                "{wait_s}"
            );
            clock.advance(Duration::from_secs(3));
            let next = store.claim_conversation_review().await.unwrap().unwrap();
            assert_eq!(next.receipt_id, review.receipt_id);
            current = next;
        }
        let request = store.inference_request(&current).await.unwrap();
        let decision = choose(&current, request, Action::Wait {}).await;
        store.finish_response(&current, decision).await.unwrap();
        store.close().await;
    }

    #[tokio::test]
    async fn review_limits_come_from_configuration() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("engine.toml"),
            "life_tokens_per_active_hour=4194304\nhost_tokens_per_wall_hour=4194304\n[basalt]\naddress='127.0.0.1:18080'\nmodel='fixture'\nrevision='fixture-v1'\n[conversation_memory_review]\ntimeout_ms=90000\nmax_output_tokens=2048\n",
        ).unwrap();
        let store = Store::with_clock(dir.path(), Arc::new(TestClock::default()))
            .await
            .unwrap();
        let id = store
            .create(&owner(), "life", SEED, "UTC")
            .await
            .unwrap()
            .id;
        reviewable_exchange(&store, &id).await;
        let review = store.claim_conversation_review().await.unwrap().unwrap();
        let request = store.inference_request(&review).await.unwrap();
        assert_eq!(request.profile.max_output_tokens, 2048);
        assert_eq!(request.profile.timeout_ms, 90000);
        store.close().await;
    }

    #[tokio::test]
    async fn stale_reply_is_discarded_and_three_messages_get_one_reply() {
        let (_dir, store, _clock, id) = fixture(4194304).await;
        say(&store, &id, "one", "FIRST of the burst").await;
        let old = store.claim().await.unwrap().unwrap();
        let old_request = store.inference_request(&old).await.unwrap();
        say(&store, &id, "two", "SECOND of the burst").await;
        let newest = say(&store, &id, "three", "THIRD of the burst").await;
        store
            .finish_response(&old, choose(&old, old_request, reply("Stale reply")).await)
            .await
            .unwrap();
        let next = store.claim().await.unwrap().unwrap();
        assert_eq!(next.receipt_id, newest);
        let request = store.inference_request(&next).await.unwrap();
        assert!(
            request.prompt.contains("FIRST of the burst")
                && request.prompt.contains("SECOND of the burst")
                && request.prompt.contains("THIRD of the burst")
        );
        store
            .finish_response(&next, choose(&next, request, reply("Combined reply")).await)
            .await
            .unwrap();
        assert!(store.claim().await.unwrap().is_none());
        let events = store.events(&owner(), &id, 0).await.unwrap();
        let replies: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "message" && e.payload["sender_id"] == id)
            .collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].payload["body"], "Combined reply");
        assert_eq!(
            replies[0].payload["creator_thread_sequence"],
            events
                .iter()
                .find(|e| e.kind == "message" && e.cause == newest)
                .unwrap()
                .sequence
        );
        assert!(events.iter().any(|e| e.kind == "creator_reply_superseded"));
    }

    #[tokio::test]
    async fn restart_during_reply_regeneration_reclaims_the_newest_receipt() {
        let (dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "one", "Earlier message").await;
        let old = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&old).await.unwrap();
        let newest = say(&store, &id, "two", "Newest message").await;
        store
            .finish_response(&old, choose(&old, request, reply("Stale reply")).await)
            .await
            .unwrap();
        let unfinished = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&unfinished).await.unwrap();
        store.close().await;
        drop(store);
        let store = Store::with_clock(dir.path(), clock).await.unwrap();
        let retry = store.claim().await.unwrap().unwrap();
        assert_eq!(retry.receipt_id, newest);
        assert_ne!(retry.reservation_id, unfinished.reservation_id);
        assert!(matches!(
            store
                .finish_response(
                    &unfinished,
                    choose(&unfinished, request, reply("From old process")).await
                )
                .await,
            Err(Error::Stale)
        ));
        let request = store.inference_request(&retry).await.unwrap();
        assert!(
            request.prompt.contains("Earlier message") && request.prompt.contains("Newest message")
        );
        store
            .finish_response(
                &retry,
                choose(&retry, request, reply("After restart")).await,
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn budget_exhaustion_preserves_pending_creator_input_after_stale_completion() {
        let (_dir, store, clock, id) = fixture(32768).await;
        say(&store, &id, "one", "Before budget exhausted").await;
        let old = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&old).await.unwrap();
        let newest = say(&store, &id, "two", "Needs fresh budget").await;
        store
            .finish_response(&old, choose(&old, request, reply("Stale reply")).await)
            .await
            .unwrap();
        assert!(store.claim().await.unwrap().is_none());
        assert_eq!(
            store.inspect_status(&owner(), &id).await.unwrap()["work_state"],
            "budget_exhausted"
        );
        clock.advance(Duration::from_secs(3601));
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(job.receipt_id, newest);
        assert!(
            store
                .inference_request(&job)
                .await
                .unwrap()
                .prompt
                .contains("Before budget exhausted")
        );
    }

    #[tokio::test]
    async fn human_input_precedes_next_page_and_queue_wait_differs_from_chosen_silence() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        let mut work = crate::reading_demo::story();
        work.body = "The library page. ".repeat(1500);
        store
            .grant_work(&owner(), &id, "long-work", &work)
            .await
            .unwrap();
        let read = Action::Read {
            work_id: work.work_id.clone(),
            revision: work.revision(),
        };
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        store
            .finish_response(&job, choose(&job, request, read.clone()).await)
            .await
            .unwrap();
        let page = store.claim().await.unwrap().unwrap();
        let page_request = store.inference_request(&page).await.unwrap();
        let human = say(&store, &id, "during-page", "How is the reading going?").await;
        clock.advance(Duration::from_secs(7));
        store
            .finish_response(&page, choose(&page, page_request, read).await)
            .await
            .unwrap();
        let next = store.claim().await.unwrap().unwrap();
        assert_eq!(next.receipt_id, human);
        let request = store.inference_request(&next).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(prompt["delivery_context"]["queued_behind_at_delivery"], 1);
        assert!(
            prompt["delivery_context"]["queue_wait_ms"]
                .as_u64()
                .unwrap()
                >= 7000
        );
        assert!(
            prompt["delivery_context"]["instructions"]
                .as_str()
                .unwrap()
                .contains("operational")
        );
        store
            .finish_response(&next, choose(&next, request, Action::Wait {}).await)
            .await
            .unwrap();
        let status = store.inspect_status(&owner(), &id).await.unwrap();
        assert_eq!(status["last_creator_turn"]["action_kind"], "wait");
        assert!(crate::tui::status::summarize(&status).contains("Chose to wait"));
    }

    #[tokio::test]
    async fn reply_can_ask_for_another_turn_and_new_messages_come_first() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        let original = "Write the notes, then tell me.";
        say(&store, &id, "notes", original).await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let mut decision = fixture_decision(&job.creator_id);
        decision.action = Action::Send {
            recipient: job.creator_id.clone(),
            body: "On it; that's next.".into(),
        };
        decision.next_wake_seconds = Some(1);
        store
            .finish_response(&job, scripted(&job, request, decision).await)
            .await
            .unwrap();
        // A new creator message arrives before the turn is due and goes first.
        let newer = say(&store, &id, "newer", "Also, good morning.").await;
        clock.advance(Duration::from_secs(2));
        let next = store.claim().await.unwrap().unwrap();
        assert_eq!(next.receipt_id, newer);
        let request = store.inference_request(&next).await.unwrap();
        store
            .finish_response(&next, choose(&next, request, Action::Wait {}).await)
            .await
            .unwrap();
        // Then the requested turn runs on the original message.
        let turn = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&turn).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert!(prompt["creator_reply_followup"].is_string());
        assert_eq!(prompt["message"], original);
    }

    #[tokio::test]
    async fn chat_read_gets_a_reply_turn_after_its_result() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        let work = crate::reading_demo::story();
        store
            .grant_work(&owner(), &id, "work", &work)
            .await
            .unwrap();
        say(&store, &id, "read-it", "Read the story, then tell me.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let read = Action::Read {
            work_id: work.work_id.clone(),
            revision: work.revision(),
        };
        store
            .finish_response(&job, choose(&job, request, read).await)
            .await
            .unwrap();
        // The read result comes first, as a background wake.
        let result = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&result).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert!(prompt["reading"]["read_result"].is_object());
        assert!(prompt.get("creator_chat").is_none());
        store
            .finish_response(&result, choose(&result, request, Action::Wait {}).await)
            .await
            .unwrap();
        // Then a creator turn on the original message, which can send.
        clock.advance(Duration::from_secs(2));
        let reply = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&reply).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert!(prompt["creator_reply_followup"].is_string());
        assert_eq!(prompt["message"], "Read the story, then tell me.");
        let send = Action::Send {
            recipient: reply.creator_id.clone(),
            body: "I read it.".into(),
        };
        store
            .finish_response(&reply, choose(&reply, request, send).await)
            .await
            .unwrap();
        let sent: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE event_kind='message' AND cause_id=?",
        )
        .bind(&reply.receipt_id)
        .fetch_one(&store.pool(&id).await.unwrap())
        .await
        .unwrap();
        assert_eq!(sent, 1);
    }

    #[tokio::test]
    async fn open_commitments_get_agenda_turns_by_priority() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        // Two commitments in one chat: a low one, then a high one.
        for (name, body, priority) in [
            ("low", "Tidy the notebook.", crate::policy::Priority::Low),
            (
                "high",
                "Write the trope notes.",
                crate::policy::Priority::High,
            ),
        ] {
            say(&store, &id, name, "Please keep this.").await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let action = Action::Notebook {
                operation: NotebookAction::SetCommitment {
                    body: body.into(),
                    priority: Some(priority),
                },
            };
            store
                .finish_response(&job, choose(&job, request, action).await)
                .await
                .unwrap();
            // Pass on the reply turn that follows a notebook action.
            clock.advance(Duration::from_secs(2));
            let turn = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&turn).await.unwrap();
            store
                .finish_response(&turn, choose(&turn, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
        // Idle, but no turn is due yet.
        assert!(store.claim().await.unwrap().is_none());
        clock.advance(Duration::from_secs(120));
        let wake = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&wake).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(prompt["wake"]["kind"], "agenda");
        assert_eq!(prompt["agenda_focus"]["body"], "Write the trope notes.");
        assert_eq!(prompt["agenda_focus"]["priority"], "high");
        assert_eq!(prompt["commitments"][0]["priority"], "high");
        let high = prompt["agenda_focus"]["commitment_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let close = Action::Notebook {
            operation: NotebookAction::CloseCommitment {
                commitment_id: high,
            },
        };
        store
            .finish_response(&wake, choose(&wake, request, close).await)
            .await
            .unwrap();
        // The low one waits for its own 1 hour interval. Meanwhile the life is
        // not left idle: an idle wake comes after 5 minutes without input.
        clock.advance(Duration::from_secs(1800));
        let idle = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&idle).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(prompt["wake"]["kind"], "idle");
        assert!(prompt.get("agenda_focus").is_none());
        store
            .finish_response(&idle, choose(&idle, request, Action::Wait {}).await)
            .await
            .unwrap();
        clock.advance(Duration::from_secs(1800));
        let wake = store.claim().await.unwrap().unwrap();
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&wake).await.unwrap().prompt).unwrap();
        assert_eq!(prompt["agenda_focus"]["body"], "Tidy the notebook.");
    }

    #[tokio::test]
    async fn a_rule_commitment_gets_no_agenda_turns() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "rule", "Please keep this.").await;
        // Longer than the old 512-byte excerpt: the life sees all of it.
        let rule = "Say goodbye before going quiet. ".repeat(20);
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let action = Action::Notebook {
            operation: NotebookAction::SetCommitment {
                body: rule.clone(),
                priority: Some(crate::policy::Priority::Rule),
            },
        };
        store
            .finish_response(&job, choose(&job, request, action).await)
            .await
            .unwrap();
        for _ in 0..4 {
            clock.advance(Duration::from_secs(1800));
            let turn = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&turn).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            assert_ne!(prompt["wake"]["kind"], "agenda");
            assert_eq!(prompt["commitments"][0]["priority"], "rule");
            assert_eq!(prompt["commitments"][0]["body"], rule.as_str());
            store
                .finish_response(&turn, choose(&turn, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_project_gets_turns_until_the_life_finishes_it() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        let act = async |operation: NotebookAction| {
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let action = Action::Notebook { operation };
            store
                .finish_response(&job, choose(&job, request, action).await)
                .await
                .unwrap();
            (job.receipt_id, prompt)
        };
        let (project, before) = act(NotebookAction::StartProject {
            aim: "Write a story about a window.".into(),
            done_when: "A draft has an ending.".into(),
            next_step: "Choose the window.".into(),
            priority: None,
        })
        .await;
        assert_eq!(before["projects"]["open"], json!([]));
        // The shapes that the life sees are valid actions.
        for shape in before["projects"]["actions"].as_array().unwrap() {
            serde_json::from_value::<Action>(shape.clone()).unwrap();
        }
        clock.advance(Duration::from_secs(120));
        // A short ID works here too.
        let (_, turn) = act(NotebookAction::ProjectStep {
            project_id: project[..8].into(),
            progress: "It is the kitchen window.".into(),
            next_step: "Write the first page.".into(),
            priority: None,
        })
        .await;
        let focus = &turn["agenda_focus"]["project"];
        assert_eq!(turn["wake"]["kind"], "agenda");
        assert_eq!(focus["project_id"], project.as_str());
        assert_eq!(focus["next_step"], "Choose the window.");
        assert_eq!(turn["commitments"], json!([]));
        clock.advance(Duration::from_secs(120));
        let (_, turn) = act(NotebookAction::FinishProject {
            project_id: project.clone(),
            outcome: "The story has an ending.".into(),
        })
        .await;
        let focus = &turn["agenda_focus"]["project"];
        assert_eq!(focus["next_step"], "Write the first page.");
        assert_eq!(
            focus["steps_done"][0]["progress"],
            "It is the kitchen window."
        );
        assert!(focus["steps_done"][0]["at"].is_string());
        // It is finished: no more turns, and a later step is refused.
        clock.advance(Duration::from_secs(1800));
        let (late, turn) = act(NotebookAction::ProjectStep {
            project_id: project.clone(),
            progress: "More.".into(),
            next_step: "More.".into(),
            priority: None,
        })
        .await;
        assert_eq!(turn["wake"]["kind"], "idle");
        assert_eq!(turn["projects"]["open"], json!([]));
        assert_eq!(
            turn["projects"]["recently_finished"][0]["outcome"],
            "The story has an ending."
        );
        let steps: Vec<String> = sqlx::query_scalar("SELECT step_id FROM project_steps")
            .fetch_all(&store.pool(&id).await.unwrap())
            .await
            .unwrap();
        assert_eq!(steps.len(), 3);
        assert!(!steps.contains(&late));
    }

    #[tokio::test]
    async fn a_life_shows_the_exact_text_of_its_draft() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        let act = async |action: Action| {
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            store
                .finish_response(&job, choose(&job, request, action).await)
                .await
                .unwrap();
            (job.receipt_id, prompt)
        };
        let body = "x".repeat(200);
        let (draft, _) = act(Action::Create {
            title: "The Window".into(),
            body: body.clone(),
            inspirations: vec![],
        })
        .await;
        let show = |draft_id: String| Action::Notebook {
            operation: NotebookAction::ShowDraft {
                draft_id,
                note: Some("What do you think?".into()),
            },
        };
        clock.advance(Duration::from_secs(1));
        let (shown, prompt) = act(show(draft[..8].into())).await;
        serde_json::from_value::<Action>(prompt["draft_sharing"]["action"].clone()).unwrap();
        clock.advance(Duration::from_secs(1800));
        act(show(Uuid::new_v4().to_string())).await;
        let sent: Vec<(String, String)> = sqlx::query_as(
            "SELECT cause_id, json_extract(payload,'$.body') FROM events WHERE event_kind='message'",
        )
        .fetch_all(&store.pool(&id).await.unwrap())
        .await
        .unwrap();
        assert_eq!(
            sent,
            [(shown, format!("What do you think?\n\nThe Window\n\n{body}"))]
        );
    }

    #[test]
    fn the_local_worker_shows_the_same_action_shapes() {
        let worker =
            include_str!("../../scripts/probes/swift-mlx/Sources/ReplicantMLXWorker/Worker.swift");
        for line in include_str!("../basalt_prompt.txt").lines() {
            if line.starts_with("{\"kind\"") {
                assert!(worker.contains(line), "Worker.swift does not have: {line}");
            }
        }
    }

    #[tokio::test]
    async fn a_distant_wake_or_deferred_reply_does_not_stop_idle_turns() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "ask", "What do you want to learn?").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let send = Action::Send {
            recipient: "creator".into(),
            body: "How a bridge holds a load.".into(),
        };
        let mut response = choose(&job, request, send).await;
        // A deferred creator follow-up, one day later.
        response.decision.next_wake_seconds = Some(86400);
        store.finish_response(&job, response).await.unwrap();
        assert!(store.claim().await.unwrap().is_none());
        for _ in 0..2 {
            clock.advance(Duration::from_secs(300));
            let wake = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&wake).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            assert_eq!(prompt["wake"]["kind"], "idle");
            assert!(prompt["idle_focus"].is_string());
            assert!(prompt["conversation"].to_string().contains("bridge"));
            let mut response = choose(&wake, request, Action::Wait {}).await;
            // The life's own scheduled wake, also one day later.
            response.decision.next_wake_seconds = Some(86400);
            store.finish_response(&wake, response).await.unwrap();
            assert!(store.claim().await.unwrap().is_none());
        }
        // The idle turns did not replace the first scheduled wake.
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM scheduled_wakes")
            .fetch_one(&store.pool(&id).await.unwrap())
            .await
            .unwrap();
        assert_eq!(kept, 1);
    }

    #[tokio::test]
    async fn the_next_turn_shows_the_notebook_entry_just_written() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "ask", "Will you write that entry?").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let write = Action::Notebook {
            operation: NotebookAction::Write {
                body: "Entry one: evenness is a position.".into(),
            },
        };
        store
            .finish_response(&job, choose(&job, request, write).await)
            .await
            .unwrap();
        // The reply turn, then an idle turn.
        for _ in 0..2 {
            let turn = match store.claim().await.unwrap() {
                Some(turn) => turn,
                None => {
                    clock.advance(Duration::from_secs(300));
                    store.claim().await.unwrap().unwrap()
                }
            };
            let request = store.inference_request(&turn).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let entry = &prompt["notebook"]["recent_entries"][0];
            assert_eq!(entry["body"], "Entry one: evenness is a position.");
            assert_eq!(entry["kind"], "note");
            // The wait of the reply turn does not hide the write.
            let action = &prompt["recent_actions"]["items"][0];
            assert_eq!(action["action_id"], entry["entry_id"]);
            assert_eq!(action["operation"], "write");
            assert_eq!(action["about"], entry["body"]);
            assert_eq!(action["outcome"], "done");
            store
                .finish_response(&turn, choose(&turn, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_held_action_tells_the_life_why() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "ask", "Hello.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        store
            .finish_response(&job, choose(&job, request, Action::Wait {}).await)
            .await
            .unwrap();
        // The scripted provider counts bytes as tokens, which an 8 KiB note
        // exceeds, so this test makes its responses directly.
        let answer = |job: &Job, action: Action| {
            let mut decision = fixture_decision(&job.creator_id);
            decision.action = action;
            crate::inference::Response {
                life_id: job.life_id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: crate::inference::Usage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
            }
        };
        let write = |bytes: usize| Action::Notebook {
            operation: NotebookAction::Write {
                body: "n".repeat(bytes),
            },
        };
        for (action, outcome, reason) in [
            (write(8192), "done", None),
            (write(8193), "not_allowed", Some("8193 bytes")),
            (reply("Goodnight."), "done", None),
            (
                reply(&"g".repeat(crate::continuity::chat::MAX_CHAT_BYTES + 1)),
                "not_allowed",
                Some("did not get"),
            ),
        ] {
            clock.advance(Duration::from_secs(300));
            let turn = store.claim().await.unwrap().unwrap();
            store
                .finish_response(&turn, answer(&turn, action))
                .await
                .unwrap();
            clock.advance(Duration::from_secs(300));
            let next = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&next).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let newest = &prompt["recent_actions"]["items"][0];
            assert_eq!(newest["outcome"], outcome);
            match reason {
                Some(text) => assert!(newest["reason"].as_str().unwrap().contains(text)),
                None => assert!(newest["reason"].is_null()),
            }
            store
                .finish_response(&next, answer(&next, Action::Wait {}))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn commitments_survive_restart_and_elapsed_time_and_close_cleanly() {
        let (dir, store, clock, id) = fixture(4194304).await;
        let commitment = say(&store, &id, "commit", "Please tell me when you're blocked.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let promise = "Tell the creator when an intended action is blocked.";
        let action = Action::Notebook {
            operation: NotebookAction::SetCommitment {
                body: promise.into(),
                priority: None,
            },
        };
        store
            .finish_response(&job, choose(&job, request, action).await)
            .await
            .unwrap();
        store.close().await;
        drop(store);
        clock.advance(Duration::from_secs(14 * 24 * 3600));
        let store = Store::with_clock(dir.path(), clock).await.unwrap();
        // The commitment turn earned a reply turn after its result.
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert!(prompt["creator_reply_followup"].is_string());
        store
            .finish_response(&job, choose(&job, request, Action::Wait {}).await)
            .await
            .unwrap();
        say(&store, &id, "close", "We can close that commitment.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(prompt["commitments"][0]["body"], promise);
        let action = Action::Notebook {
            operation: NotebookAction::CloseCommitment {
                commitment_id: commitment,
            },
        };
        store
            .finish_response(&job, choose(&job, request, action).await)
            .await
            .unwrap();
        say(&store, &id, "after", "What is still open?").await;
        let job = store.claim().await.unwrap().unwrap();
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert_eq!(prompt["commitments"], json!([]));
    }

    #[tokio::test]
    async fn creator_tool_list_rechecks_configuration_after_restart_and_live_quota() {
        let (dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "tools-off", "Can you search?").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(
            prompt["capabilities"]["tools"]["brave_search"]["status"],
            "unconfigured"
        );
        assert_eq!(prompt["web_tools"], json!(["download_reading"]));
        store
            .finish_response(&job, choose(&job, request, Action::Wait {}).await)
            .await
            .unwrap();
        store.close().await;
        drop(store);
        let path = dir.path().join("engine.toml");
        let config = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            path,
            format!("{config}\n[brave_search]\napi_key='fixture-key'\n"),
        )
        .unwrap();
        let store = Store::with_clock(dir.path(), clock).await.unwrap();
        say(&store, &id, "tools-on", "What tools can you use?").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        assert_eq!(
            prompt["capabilities"]["tools"]["brave_search"]["status"],
            "enabled"
        );
        assert_eq!(
            prompt["capabilities"]["tools"]["openai_fetch"]["status"],
            "unconfigured"
        );
        assert!(!request.prompt.contains("fixture-key"));
        sqlx::query(
            "WITH RECURSIVE counts(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM counts WHERE n<60)
                     INSERT INTO brave_calls SELECT 'quota-'||n,?,0,0,'ok' FROM counts",
        )
        .bind(&id)
        .execute(&store.host)
        .await
        .unwrap();
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert_eq!(
            prompt["capabilities"]["tools"]["brave_search"]["status"],
            "over_quota"
        );
        assert!(prompt.get("web_tools").is_none());
    }

    #[tokio::test]
    async fn question_and_answer_form_a_source_linked_memory_recalled_after_restart() {
        use crate::policy::ConversationMemory;
        let (dir, store, clock, id) = fixture(4194304).await;
        say(&store, &id, "opening", "I have a project.").await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        store
            .finish_response(
                &job,
                choose(&job, request, reply("Why are you building this system?")).await,
            )
            .await
            .unwrap();
        say(
            &store,
            &id,
            "answer",
            "I wanted to see whether a private individual could develop a point of view over time.",
        )
        .await;
        let job = store.claim().await.unwrap().unwrap();
        let request = store.inference_request(&job).await.unwrap();
        store
            .finish_response(&job, choose(&job, request, Action::Wait {}).await)
            .await
            .unwrap();

        let review = store.claim_conversation_review().await.unwrap().unwrap();
        let request = store.inference_request(&review).await.unwrap();
        let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
        let pair = &prompt["exchanges"][1];
        assert_eq!(pair["replicant_turn"], "Why are you building this system?");
        assert!(
            pair["creator_answer"]
                .as_str()
                .unwrap()
                .starts_with("I wanted")
        );
        let answer_sequence = pair["answer_sequence"].as_i64().unwrap();
        let memory = ConversationMemory {
            answer_sequence,
            statement: "Creator said they are testing whether a point of view develops over time."
                .into(),
            evidence_quote: "private individual could develop a point of view".into(),
            cues: "motivation purpose experiment creating the project".into(),
            supersedes: None,
        };
        let mut invented = memory.clone();
        invented.evidence_quote = "I wanted a chatbot for customer support".into();
        let action = Action::RememberConversation {
            memories: vec![invented, memory],
        };
        store
            .finish_response(&review, choose(&review, request, action).await)
            .await
            .unwrap();
        let events = store.events(&owner(), &id, 0).await.unwrap();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "conversation_memory_candidate_rejected"
                    && e.payload["reason"] == "quote_not_in_creator_answer_or_invalid_length")
        );
        assert!(
            events
                .iter()
                .any(|e| e.kind == "conversation_memory_reviewed"
                    && e.payload["retained"] == 1
                    && e.payload["rejected"] == 1)
        );
        assert!(store.claim_conversation_review().await.unwrap().is_none());
        assert!(
            !serde_json::to_string(&store.events(&owner(), &id, 0).await.unwrap())
                .unwrap()
                .contains("testing whether a point of view")
        );
        store.close().await;
        drop(store);
        clock.advance(Duration::from_secs(25 * 60));
        let store = Store::with_clock(dir.path(), clock).await.unwrap();
        for index in 0..14 {
            say(
                &store,
                &id,
                &format!("filler-{index}"),
                "We can discuss the current weather.",
            )
            .await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            store
                .finish_response(&job, choose(&job, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
        say(
            &store,
            &id,
            "recall",
            "What is my motivation for starting this experiment?",
        )
        .await;
        let job = store.claim().await.unwrap().unwrap();
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert!(
            !prompt["conversation"]
                .to_string()
                .contains("private individual")
        );
        let recalled = &prompt["recall"]["conversation_memories"][0];
        assert_eq!(recalled["answer_sequence"], answer_sequence);
        assert_eq!(
            recalled["creator_quote"],
            "private individual could develop a point of view"
        );
        assert!(recalled["question_sequence"].is_i64());
    }

    #[tokio::test]
    async fn compaction_preserves_a_recent_answer_beyond_the_turn_and_byte_windows() {
        let (_dir, store, clock, id) = fixture(4194304).await;
        for index in 0..8 {
            say(
                &store,
                &id,
                &format!("old-{index}"),
                "An older unrelated topic.",
            )
            .await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            store
                .finish_response(&job, choose(&job, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
        clock.advance(Duration::from_secs(21 * 60));
        let answer = format!("The exact recent answer {} END-OF-ANSWER", "a".repeat(900));
        for index in 0..16 {
            let body = if index == 0 {
                answer.clone()
            } else {
                format!("Recent filler {index} {}", "b".repeat(550))
            };
            say(&store, &id, &format!("recent-{index}"), &body).await;
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            store
                .finish_response(&job, choose(&job, request, Action::Wait {}).await)
                .await
                .unwrap();
        }
        clock.advance(Duration::from_secs(15 * 60));
        say(&store, &id, "ask-recent", "What was the recent answer?").await;
        let job = store.claim().await.unwrap().unwrap();
        let plan = store.plan_chat_compaction(&job).await.unwrap().unwrap();
        assert!(!plan.request.prompt.contains("The exact recent answer"));
        let response = choose(
            &job,
            plan.request.clone(),
            Action::Create {
                title: "Summary".into(),
                body: "Earlier unrelated discussion.".into(),
                inspirations: vec![],
            },
        )
        .await;
        assert!(
            store
                .publish_chat_compaction(&job, &plan, response)
                .await
                .unwrap()
        );
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert_eq!(prompt["conversation"][0]["text"], answer);
        assert_eq!(prompt["conversation"].as_array().unwrap().len(), 16);
    }

    #[tokio::test]
    async fn schema_31_upgrade_preserves_existing_creator_input() {
        let (dir, store, clock, id) = fixture(4194304).await;
        let receipt = say(
            &store,
            &id,
            "before-upgrade",
            "A creator message from schema 31.",
        )
        .await;
        store.close().await;
        drop(store);
        let path = dir.path().join("lives").join(&id).join("life.sqlite");
        let pool = SqlitePool::connect(&format!("sqlite:{}", path.display()))
            .await
            .unwrap();
        sqlx::raw_sql(
            "DROP TRIGGER inbox_record_active_time; DROP TABLE inbox_active_time;
            DROP TABLE creator_reply_contexts; DROP TABLE creator_reply_state;
            DROP TABLE conversation_memory_review_jobs; DROP TABLE conversation_memory_cursor;
            DROP TABLE conversation_memories; DROP TABLE conversation_commitments;
            PRAGMA user_version=31;",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;
        let store = Store::with_clock(dir.path(), clock).await.unwrap();
        let job = store.claim().await.unwrap().unwrap();
        assert_eq!(job.receipt_id, receipt);
        let prompt: Value =
            serde_json::from_str(&store.inference_request(&job).await.unwrap().prompt).unwrap();
        assert_eq!(prompt["message"], "A creator message from schema 31.");
        assert!(prompt["delivery_context"]["queue_wait_ms"].is_u64());
    }
}
