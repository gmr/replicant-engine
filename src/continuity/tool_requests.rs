//! Requests of a life for an ability it does not have, and the answers.
use super::notebook::excerpt;
use super::*;

pub(super) const MAX_TEXT_BYTES: usize = 1024;

impl Store {
    pub(super) async fn tool_request_waits(
        tx: &mut Transaction<'_, Sqlite>,
        capability: &str,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tool_requests
             WHERE status='waiting' AND lower(trim(capability))=lower(trim(?)))",
        )
        .bind(capability)
        .fetch_one(&mut **tx)
        .await?)
    }

    pub(super) async fn commit_tool_request(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        [capability, reason, example]: [&str; 3],
    ) -> Result<()> {
        sqlx::query("INSERT INTO tool_requests (request_id,capability,reason,example,active_ms) VALUES (?,?,?,?,?)")
            .bind(receipt).bind(capability).bind(reason).bind(example).bind(life.active_ms)
            .execute(&mut **tx).await?;
        event(
            tx,
            "tool_requested",
            "observer",
            receipt,
            json!({"request_id":receipt,"capability":capability}),
        )
        .await
    }

    /// Waiting requests first, then the newest ones.
    async fn tool_request_records(
        tx: &mut Transaction<'_, Sqlite>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let rows = sqlx::query(
            "SELECT * FROM tool_requests ORDER BY status='waiting' DESC, rowid DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                json!({
                    "request_id": r.get::<String,_>("request_id"),
                    "capability": r.get::<String,_>("capability"),
                    "reason": r.get::<String,_>("reason"),
                    "example": r.get::<String,_>("example"),
                    "status": r.get::<String,_>("status"),
                    "answer": r.get::<Option<String>,_>("answer"),
                })
            })
            .collect())
    }

    pub(super) async fn tool_requests_context(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT capability, status, answer FROM tool_requests
             ORDER BY COALESCE((SELECT MAX(e.event_seq) FROM events e WHERE e.event_kind='tool_request_answered'
                 AND json_extract(e.payload,'$.request_id')=request_id), 0) DESC, rowid DESC LIMIT 5",
        )
        .fetch_all(&mut **tx)
        .await?;
        Ok(json!({
            "instructions": "If something you want to do needs an ability you do not have, ask your creator for it. First check that no action you have can do it. A request adds nothing by itself. approved means that your creator agrees and will try to add it: you have it only when it appears in your context. waiting means no answer yet. Do not ask for control of the engine, credentials or access to other lives.",
            "action": {"kind":"notebook","operation":{"kind":"request_tool","capability":"What you want to be able to do","reason":"What you want it for, and why your present actions are not enough","example":"One example of what you would put in and get back"}},
            "requests": rows.into_iter().map(|(capability, status, answer)| json!({
                "capability": excerpt(&capability, 300), "status": status, "answer": answer
            })).collect::<Vec<_>>(),
        }))
    }

    pub async fn inspect_tool_requests(&self, p: &Principal, id: &str) -> Result<Value> {
        p.allows(id, &[Role::Operator, Role::Observer])?;
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        Ok(json!(Self::tool_request_records(&mut tx, 50).await?))
    }

    /// Answer a waiting request. The life gets a turn for it when it is awake.
    /// `request` can be the first 8 or more characters of the ID.
    pub async fn answer_tool_request(
        &self,
        p: &Principal,
        id: &str,
        key: &str,
        request: &str,
        approved: bool,
        answer: &str,
    ) -> Result<Value> {
        p.allows(id, &[Role::Operator])?;
        let answer = answer.trim();
        if answer.len() > MAX_TEXT_BYTES
            || request.len() < 8
            || !request.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        {
            return Err(Error::Invalid);
        }
        let cid = command_id(p, key)?;
        let hash = digest(&serde_json::to_string(&(
            "tool_request",
            request,
            approved,
            answer,
        ))?);
        let pool = self.pool(id).await?;
        let mut tx = pool.begin().await?;
        if let Some(value) = replay(&mut tx, &cid, &hash).await? {
            return Ok(value);
        }
        if state(&mut tx).await?.status == "removed" {
            return Err(Error::NotFound);
        }
        tick(&mut tx, self.now()).await?;
        let matches: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT request_id, capability, status FROM tool_requests WHERE request_id LIKE ? || '%' LIMIT 2",
        )
        .bind(request)
        .fetch_all(&mut *tx)
        .await?;
        let [(full, capability, status)] = matches.as_slice() else {
            return Err(Error::NotFound);
        };
        if status != "waiting" {
            return Err(Error::Conflict);
        }
        let status = if approved { "approved" } else { "declined" };
        sqlx::query("UPDATE tool_requests SET status=?, answer=? WHERE request_id=?")
            .bind(status)
            .bind((!answer.is_empty()).then_some(answer))
            .bind(full)
            .execute(&mut *tx)
            .await?;
        event(
            &mut tx,
            "tool_request_answered",
            "observer",
            &cid,
            json!({"request_id":full,"capability":capability,"status":status}),
        )
        .await?;
        Self::observe_effect(&mut tx, id, &cid).await?;
        let result = json!({"request_id":full,"capability":capability,"status":status});
        save_command(&mut tx, &cid, &hash, &result).await?;
        tx.commit().await?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TestClock;
    use crate::policy::NotebookAction;

    #[tokio::test]
    async fn a_life_asks_for_a_tool_and_gets_a_turn_with_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(TestClock::default());
        let store = Store::with_clock(dir.path(), clock.clone()).await.unwrap();
        let owner = Principal {
            actor_id: "creator".into(),
            display_name: "Creator".into(),
            role: Role::Operator,
            life_scope: "*".into(),
        };
        let seed = include_str!("../../examples/mara.toml");
        let id = store.create(&owner, "life", seed, "UTC").await.unwrap().id;
        let turn = async |action: Action| {
            let job = store.claim().await.unwrap().unwrap();
            let request = store.inference_request(&job).await.unwrap();
            let prompt: Value = serde_json::from_str(&request.prompt).unwrap();
            let mut decision = crate::inference::fixture_decision("creator");
            decision.action = action;
            let response = crate::inference::Response {
                life_id: job.life_id.clone(),
                epoch: job.epoch as u64,
                decision,
                usage: crate::inference::Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                },
            };
            store.finish_response(&job, response).await.unwrap();
            (job.receipt_id, prompt)
        };
        let ask = || Action::Notebook {
            operation: NotebookAction::RequestTool {
                capability: "Look at a picture".into(),
                reason: "I read about paintings and cannot see them.".into(),
                example: "A picture address in, a description back.".into(),
            },
        };
        let (request, prompt) = turn(ask()).await;
        serde_json::from_value::<Action>(prompt["tool_requests"]["action"].clone()).unwrap();
        let waiting = async || {
            store.inspect_status(&owner, &id).await.unwrap()["tool_requests_waiting"].clone()
        };
        assert_eq!(waiting().await, 1);
        // The same request again is refused while the first one waits.
        store.deliver(&owner, &id, "hello", "Hello").await.unwrap();
        turn(ask()).await;
        assert_eq!(waiting().await, 1);

        let observer = Principal {
            role: Role::Observer,
            ..owner.clone()
        };
        let answer = async |who: &Principal, key: &str| {
            store
                .answer_tool_request(who, &id, key, &request[..8], true, "I will add it.")
                .await
        };
        assert!(matches!(answer(&observer, "no").await, Err(Error::Denied)));
        let first = answer(&owner, "yes").await.unwrap();
        assert_eq!(first, answer(&owner, "yes").await.unwrap());
        assert!(matches!(
            answer(&owner, "twice").await,
            Err(Error::Conflict)
        ));
        assert_eq!(waiting().await, 0);
        let (_, prompt) = turn(Action::Wait {}).await;
        assert_eq!(prompt["wake"]["kind"], "tool_request_answered");
        assert!(prompt["tool_request_focus"].is_string());
        let shown = &prompt["tool_requests"]["requests"][0];
        assert_eq!(shown["status"], "approved");
        assert_eq!(shown["answer"], "I will add it.");
        assert!(store.claim().await.unwrap().is_none());
    }
}
