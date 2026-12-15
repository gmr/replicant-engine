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
        Ok(())
    }
}
