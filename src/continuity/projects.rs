//! Work that a life chooses, continues over many turns, and ends.
use super::notebook::{excerpt, local_time};
use super::*;
use crate::policy::{NotebookAction, Priority};

const SHOWN_STEPS: i64 = 5;

impl Store {
    pub(super) async fn project_open(tx: &mut Transaction<'_, Sqlite>, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM projects p JOIN conversation_commitments c
             ON c.commitment_id=p.project_id WHERE p.project_id=? AND c.closed_active_ms IS NULL)",
        )
        .bind(id)
        .fetch_one(&mut **tx)
        .await?)
    }

    pub(super) async fn commit_project(
        tx: &mut Transaction<'_, Sqlite>,
        life: &Life,
        receipt: &str,
        action: &NotebookAction,
    ) -> Result<()> {
        let (id, change, progress, next_step) = match action {
            NotebookAction::StartProject {
                aim,
                done_when,
                next_step,
                priority,
            } => {
                sqlx::query("INSERT INTO conversation_commitments (commitment_id,body,created_active_ms,updated_active_ms) VALUES (?,?,?,?)")
                    .bind(receipt).bind(aim).bind(life.active_ms).bind(life.active_ms).execute(&mut **tx).await?;
                sqlx::query("INSERT INTO projects (project_id,done_when) VALUES (?,?)")
                    .bind(receipt)
                    .bind(done_when)
                    .execute(&mut **tx)
                    .await?;
                Self::set_priority(tx, receipt, Some(priority.unwrap_or(Priority::High))).await?;
                (receipt, "started", None, Some(next_step))
            }
            NotebookAction::ProjectStep {
                project_id,
                progress,
                next_step,
                priority,
            } => {
                Self::set_priority(tx, project_id, *priority).await?;
                (project_id.as_str(), "step", Some(progress), Some(next_step))
            }
            NotebookAction::FinishProject {
                project_id,
                outcome,
            } => (project_id.as_str(), "finished", Some(outcome), None),
            _ => return Err(Error::Invalid),
        };
        let rows = sqlx::query(
            "UPDATE conversation_commitments SET updated_active_ms=?1, closed_active_ms=CASE WHEN ?2 THEN ?1 END
             WHERE commitment_id=?3 AND closed_active_ms IS NULL",
        )
        .bind(life.active_ms)
        .bind(next_step.is_none())
        .bind(id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if rows != 1 {
            return Err(Error::Stale);
        }
        sqlx::query("INSERT INTO project_steps (step_id,project_id,progress,next_step,active_ms) VALUES (?,?,?,?,?)")
            .bind(receipt).bind(id).bind(progress).bind(next_step).bind(life.active_ms).execute(&mut **tx).await?;
        let text = match action {
            NotebookAction::StartProject { aim, .. } => Some(aim),
            _ => progress,
        };
        event(
            tx,
            "project_changed",
            "observer",
            receipt,
            json!({"project_id":id,"change":change,"text":text}),
        )
        .await
    }

    /// Open projects, or only the one with this ID, with their newest steps.
    pub(super) async fn open_projects(
        tx: &mut Transaction<'_, Sqlite>,
        id: Option<&str>,
    ) -> Result<Vec<Value>> {
        let zone = Self::life_zone(tx).await?;
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT p.project_id, c.body, p.done_when, COALESCE(a.priority,'normal')
             FROM projects p JOIN conversation_commitments c ON c.commitment_id=p.project_id
             LEFT JOIN commitment_agenda a ON a.commitment_id=p.project_id
             WHERE c.closed_active_ms IS NULL AND (?1 IS NULL OR p.project_id=?1)
             ORDER BY c.updated_active_ms DESC, c.rowid DESC LIMIT 8",
        )
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
        let mut projects = Vec::new();
        for (id, aim, done_when, priority) in rows {
            let steps: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
                "SELECT s.progress, s.next_step, d.created_at FROM project_steps s
                 LEFT JOIN decisions d ON d.decision_id=s.step_id
                 WHERE s.project_id=? ORDER BY s.rowid DESC LIMIT ?",
            )
            .bind(&id)
            .bind(SHOWN_STEPS)
            .fetch_all(&mut **tx)
            .await?;
            let next = steps.first().and_then(|step| step.1.as_deref());
            projects.push(json!({
                "project_id": id,
                "aim": excerpt(&aim, 512),
                "done_when": excerpt(&done_when, 512),
                "next_step": next.map(|text| excerpt(text, 512)),
                "priority": priority,
                "steps_done": steps.iter().filter_map(|(progress, _, at)| progress.as_ref().map(|text|
                    json!({"progress": excerpt(text, 400), "at": local_time(zone, at.clone())}))).collect::<Vec<_>>(),
            }));
        }
        Ok(projects)
    }

    /// The action shapes are here and not in the provider instructions, because
    /// each provider has its own copy of those.
    pub(super) async fn projects_context(tx: &mut Transaction<'_, Sqlite>) -> Result<Value> {
        let open = Self::open_projects(tx, None).await?;
        let finished: Vec<(String, String)> = sqlx::query_as(
            "SELECT c.body, s.progress FROM project_steps s
             JOIN conversation_commitments c ON c.commitment_id=s.project_id
             WHERE s.next_step IS NULL ORDER BY s.rowid DESC LIMIT 3",
        )
        .fetch_all(&mut **tx)
        .await?;
        Ok(json!({
            "instructions": "A project is something you want to make, learn or find out that takes more than one turn. You choose it, and nobody assigns it. An open project gets its own turns: priority high (the default, every 2 minutes), normal (every 30 minutes) or low (hourly). Finish one when done_when is true, or when you no longer want it, and say why. Your creator can see the aim, progress and outcome.",
            "actions": [
                {"kind":"notebook","operation":{"kind":"start_project","aim":"What you want to make, learn or find out","done_when":"How you will know that it is done","next_step":"The first small action"}},
                {"kind":"notebook","operation":{"kind":"project_step","project_id":"ID","progress":"What you did and what came of it","next_step":"The next small action"}},
                {"kind":"notebook","operation":{"kind":"finish_project","project_id":"ID","outcome":"What came of it"}}
            ],
            "open": open,
            "recently_finished": finished.into_iter().map(|(aim, outcome)|
                json!({"aim":excerpt(&aim,300),"outcome":excerpt(&outcome,300)})).collect::<Vec<_>>(),
        }))
    }
}
