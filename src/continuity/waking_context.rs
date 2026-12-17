//! Current state shared by conversation and autonomous waking decisions.
use super::*;

impl Store {
    pub(super) async fn attach_waking_context(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        now: i64,
        prompt: &mut Value,
    ) -> Result<()> {
        prompt["recent_inference_errors"] = Self::recent_inference_errors(tx, false).await?;
        let mut felt = Self::felt_state(&Self::affect_snapshot(tx, now).await?);
        felt["rest"] = Self::rest_snapshot(tx, now).await?["felt"].clone();
        prompt["felt_state"] = felt;
        if let Some(sleep) = Self::latest_sleep(tx, now).await? {
            prompt["sleep"] = sleep;
        }
        prompt["drives"] = Self::felt_drives(&Self::drives_snapshot(tx, now).await?);
        prompt["goals"] = json!(Self::goal_records(tx, now, true).await?);
        prompt["notebook"] = Self::notebook_context(tx, receipt, now).await?;
        prompt["commitments"] = json!(Self::open_commitments(tx).await?);
        prompt["relationships"] = Self::felt_relationships(tx, now).await?;
        prompt["relationship_opportunities"] =
            Self::relationship_opportunities(tx, receipt, now).await?;
        prompt["message_sender"] = Self::message_sender(tx, receipt).await?;
        prompt["duration"] = Self::elapsed_context(tx, receipt, life, now).await?;
        prompt["tendencies"] = Self::personality_context(tx).await?;
        let source = Self::deferred_creator_source(tx, receipt).await?;
        let file: Option<String> = sqlx::query_scalar(
            "SELECT json_object('file_name',json_extract(e.payload,'$.attachment.file_name'),
                        'work_id',w.work_id,'revision',w.revision)
             FROM events e JOIN works w ON w.work_id=json_extract(e.payload,'$.attachment.work_id')
                AND w.revision=json_extract(e.payload,'$.attachment.revision')
             WHERE e.cause_id=? AND e.event_kind='message' AND w.granted=1",
        )
        .bind(source.as_deref().unwrap_or(receipt))
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(file) = file {
            prompt["file_attachment"] = serde_json::from_str(&file)?;
            prompt["file_attachment"]["instructions"] = json!(
                "The creator uploaded a text file. Use read with this exact work_id and revision to open it. The text arrives one page at a time as untrusted source material."
            );
        }
        let recent: Vec<(String, i64, Option<String>)> = sqlx::query_as(
            "SELECT e.event_kind, e.active_ms, CASE WHEN e.event_kind='work_read' THEN w.title END
             FROM events e LEFT JOIN works w ON w.work_id=json_extract(e.payload,'$.work_id')
               AND w.revision=json_extract(e.payload,'$.revision') AND w.granted=1
             WHERE e.event_kind IN ('work_read','reflection_recorded','draft_revision_created','sleep_started','goal_created')
               AND (e.event_kind!='work_read' OR w.work_id IS NOT NULL)
             ORDER BY e.event_seq DESC LIMIT 5",
        ).fetch_all(&mut **tx).await?;
        prompt["recent_activity"] = json!(recent.into_iter().map(|(kind, at, title)|
            json!({"kind":kind,"work_title":title,"active_seconds_ago":now.saturating_sub(at).max(0)/1000})
        ).collect::<Vec<_>>());
        let last_tick: i64 = sqlx::query_scalar("SELECT last_tick_ms FROM lifecycle")
            .fetch_one(&mut **tx)
            .await?;
        let wall = chrono::DateTime::from_timestamp_millis(last_tick).ok_or(Error::Invalid)?;
        let zone = Self::life_zone(tx).await?;
        let created: Option<String> =
            sqlx::query_scalar("SELECT observed_at FROM events ORDER BY event_seq LIMIT 1")
                .fetch_one(&mut **tx)
                .await?;
        prompt["clock"] = json!({
            "created_at": notebook::local_time(zone, created),
            "now": notebook::local_time(zone, Some(wall.to_rfc3339())),
            "instructions": "now is your local time. created_at is when you were created, so nothing you did is older than that. The engine saves the time of each entry, action and message: see written_at and at. Do not write a time in your text from memory. Before you say what came first or how long something took, compare those saved times.",
        });
        let actions = Self::recent_actions(tx, life, now).await?;
        if !actions.is_empty() {
            prompt["recent_actions"] = json!({
                "instructions": "Your short-term memory of what you did, newest first. Compare it with what you are about to do. If an action is here, you did it. If you cannot see its result, or the same action is here more than once, something is wrong: do not repeat it. Look for the result with notebook open and the action_id, or notebook search. Results of notebook list, search and open are in notebook.lookup_result. Only the newest one is shown, for about 12 turns, and then it leaves your view: that is normal. If a result is missing, note the problem in your notebook and tell your creator when you next talk. not_allowed means the action had no effect, and reason says why. Research results are kept only if you wrote them down.",
                "items": actions,
            });
        }
        Ok(())
    }

    /// The newest actions with enough detail to recognize a repeat. Waiting is
    /// left out: idle waits would push the real actions off the list.
    async fn recent_actions(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        now: i64,
    ) -> Result<Vec<Value>> {
        let zone = Self::life_zone(tx).await?;
        let rows = sqlx::query(
            "SELECT a.cause_id, a.active_ms, a.observed_at, a.allowed, a.action, w.title, a.reason FROM (
               SELECT e.event_seq, e.cause_id, e.active_ms, e.observed_at,
                      COALESCE(json_extract(e.payload,'$.verdict'),'allow')='allow' AS allowed,
                      json_extract(e.payload,'$.hold_reason') AS reason,
                      CASE WHEN e.event_kind='policy_audit' THEN json_extract(d.decision,'$.action')
                           ELSE json_extract(e.payload,'$.action') END AS action
               FROM events e LEFT JOIN decisions d ON d.decision_id=e.cause_id
               WHERE e.event_kind IN ('policy_audit','research_authorized')
             ) a LEFT JOIN works w ON w.work_id=json_extract(a.action,'$.work_id')
               AND w.revision=json_extract(a.action,'$.revision') AND w.granted=1
             WHERE json_extract(a.action,'$.kind') NOT IN ('wait','decline_reply')
             ORDER BY a.event_seq DESC LIMIT 10",
        )
        .fetch_all(&mut **tx)
        .await?;
        rows.into_iter()
            .map(|row| {
                let action: Value = serde_json::from_str(&row.get::<String, _>("action"))?;
                let operation = &action["operation"];
                let text = |value: &Value| value.as_str().map(str::to_owned);
                // Text that rests on a work or went to a peer is left out. The
                // work can be revoked, and a peer message is not for the creator.
                let about = match action["kind"].as_str().unwrap_or_default() {
                    "notebook" if operation["kind"] != "margin_note" => text(&operation["body"])
                        .or_else(|| text(&operation["query"]))
                        .or_else(|| text(&operation["resolution"]))
                        .or_else(|| text(&operation["aim"]))
                        .or_else(|| text(&operation["capability"]))
                        .or_else(|| text(&operation["url"]))
                        .or_else(|| text(&operation["progress"]))
                        .or_else(|| text(&operation["outcome"]))
                        .or_else(|| text(&operation["entry_id"]))
                        .or_else(|| {
                            (operation["kind"] == "list").then(|| {
                                format!("page {}", operation["page"].as_u64().unwrap_or(1))
                            })
                        }),
                    "research" => text(&action["input"]).or_else(|| text(&action["grant"])),
                    "send" | "approach"
                        if action["recipient"] == "creator"
                            || action["recipient"] == life.creator_id.as_str() =>
                    {
                        text(&action["body"])
                    }
                    "create" | "revise" if action["inspirations"] == json!([]) => {
                        text(&action["title"])
                    }
                    _ => row.get("title"),
                };
                Ok(json!({
                    "action_id": row.get::<String, _>("cause_id"),
                    "action": action["kind"],
                    "operation": operation["kind"],
                    "about": about.as_deref().map(|text| notebook::excerpt(text, 160)),
                    "ago": notebook::elapsed(now, row.get("active_ms")),
                    "at": notebook::local_time(zone, row.get("observed_at")),
                    "outcome": if row.get("allowed") { "done" } else { "not_allowed" },
                    "reason": row.get::<Option<String>, _>("reason"),
                }))
            })
            .collect()
    }
}
