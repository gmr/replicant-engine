//! Explicit deterministic acceptance scenario. This is not a model adapter.
use crate::{
    continuity::WorkInput,
    inference::{
        self, Decision, InferenceError, Provider, Request, Response, Script, ScriptedProvider,
    },
    policy::Action,
};
use serde_json::Value;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub const STORY: &str = include_str!("../examples/library/lantern.json");
pub fn story() -> WorkInput {
    serde_json::from_str(STORY).expect("bundled work")
}

pub struct ReadingProvider {
    pub delay: Duration,
}
impl Provider for ReadingProvider {
    fn capabilities(&self) -> inference::Capabilities {
        ScriptedProvider::new([]).capabilities()
    }
    fn count_tokens(&self, text: &str) -> usize {
        text.len()
    }
    async fn generate(
        &self,
        request: Request,
        cancellation: CancellationToken,
    ) -> Result<Response, InferenceError> {
        let context: Value =
            serde_json::from_str(&request.prompt).map_err(|_| InferenceError::InvalidRequest)?;
        let work = story();
        let revision = work.revision();
        let permitted = context["reading"]["catalog"]
            .as_array()
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|i| i["work_id"] == work.work_id && i["revision"] == revision)
            });
        let opinions = context["reading"]["memories"]
            .as_array()
            .map_or(0, |items| {
                items
                    .iter()
                    .filter(|m| {
                        m["work_id"] == work.work_id
                            && m["revision"] == revision
                            && m["origin"] == "opinion"
                    })
                    .count()
            });
        let read = &context["reading"]["read_result"];
        let mut decision = Decision {
            relationship: None,
            goal: None,
            appraisal: None,
            interruption: None,
            review: None,
            request_dream: false,
            recall_plan: None,
            dream: None,
            action: Action::Wait {},
            note: String::new(),
            next_wake_seconds: None,
            relationship_dropped: None,
        };
        if context.get("message").is_some() {
            decision = inference::fixture_decision(
                context["creator_id"]
                    .as_str()
                    .ok_or(InferenceError::InvalidRequest)?,
            );
        } else if permitted && read["work_id"] == work.work_id && read["revision"] == revision {
            let encounter_id = read["encounter_id"]
                .as_str()
                .ok_or(InferenceError::InvalidRequest)?;
            if opinions == 0 {
                decision.goal = Some(inference::GoalChange::SetReading {
                    encounter_id: encounter_id.into(),
                    intention: "Reread the ending and reconsider my first impression.".into(),
                    expires_after_seconds: 3600,
                });
            } else if let Some(goal) = context["goals"].as_array().and_then(|goals| {
                goals
                    .iter()
                    .find(|g| g["work_id"] == work.work_id && g["revision"] == revision)
            }) {
                decision.goal = Some(inference::GoalChange::Complete {
                    goal_id: goal["goal_id"]
                        .as_str()
                        .ok_or(InferenceError::InvalidRequest)?
                        .into(),
                    encounter_id: encounter_id.into(),
                });
            }
            decision.appraisal = Some(inference::Appraisal {
                encounter_id: read["encounter_id"]
                    .as_str()
                    .ok_or(InferenceError::InvalidRequest)?
                    .into(),
                valence_impulse: if opinions == 0 { -0.2 } else { 0.2 },
                arousal_impulse: if opinions == 0 { 0.2 } else { -0.1 },
                curiosity_delta: if opinions == 0 { 0.2 } else { -0.25 },
            });
            decision.action = Action::Opinion {
                work_id: work.work_id, revision,
                encounter_id: read["encounter_id"].as_str().ok_or(InferenceError::InvalidRequest)?.into(),
                assessment: if opinions == 0 { "My first impression is that Iona's lantern represents a solitary habit. I like the spare ending, but I am uncertain whether her departure resolves anything." } else { "On rereading, the box of matches changes my view: Iona passes responsibility to someone else. I now read the final lantern as shared care, not merely solitary habit. The unknown keeper makes the ending stronger for me." }.into(),
            };
            decision.next_wake_seconds = Some(if opinions == 0 { 10 } else { 5 });
        } else if permitted && opinions < 2 {
            decision.action = Action::Read {
                work_id: work.work_id,
                revision,
            };
        } else if permitted && opinions >= 2 {
            let memories = context["reading"]["memories"]
                .as_array()
                .ok_or(InferenceError::InvalidRequest)?;
            if !memories.iter().any(|m| m["origin"] == "reflection") {
                let evidence_ids = memories
                    .iter()
                    .filter(|m| {
                        m["origin"] == "opinion"
                            && m["work_id"] == work.work_id
                            && m["revision"] == revision
                    })
                    .filter_map(|m| m["encounter_id"].as_str().map(str::to_owned))
                    .take(8)
                    .collect();
                decision.action = Action::Reflect {
                    evidence_ids,
                    body: "I changed my interpretation when I paid attention to the matches. My first impression was incomplete; I want to leave room for another reading. This is a reflection on my two encounters, not new evidence about the story.".into(),
                };
                decision.next_wake_seconds = Some(5);
            }
        }
        let output =
            serde_json::to_string(&decision).map_err(|_| InferenceError::InvalidDecision)?;
        ScriptedProvider::new([Script {
            life_id: request.life_id.clone(),
            prompt: request.prompt.clone(),
            output,
            delay: self.delay,
        }])
        .generate(request, cancellation)
        .await
    }
}

/// A dedicated store and real loopback API; creation and granting use HTTP.
/// Existing demo stores resume, while arbitrary existing directories are refused.
pub async fn run(
    root: &std::path::Path,
    address: std::net::SocketAddr,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        continuity::{Principal, Role, Store},
        daemon::{App, router},
    };
    use std::{
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    if !address.ip().is_loopback() {
        return Err("demo requires loopback".into());
    }
    let marker = root.join("reading-demo.marker");
    if root.exists() && !marker.is_file() {
        return Err("refusing an existing non-demo directory; choose a new demo path".into());
    }
    if !root.exists() {
        std::fs::create_dir_all(root)?;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))?;
        std::fs::write(&marker, "scripted-reading-demo-v1\n")?;
        std::fs::write(
            root.join("engine.toml"),
            "# Dedicated interactive demonstration budget.\nlife_tokens_per_active_hour = 1048576\nhost_tokens_per_wall_hour = 1048576\n",
        )?;
    }
    let store = Store::open(root).await?;
    if store.local_worker().is_some() {
        return Err("scripted reading demo requires fixture configuration".into());
    }
    let token_path = root.join("operator.token");
    let token = if token_path.exists() {
        std::fs::read_to_string(&token_path)?
    } else {
        let token = store
            .issue_credential(&Principal {
                actor_id: "creator".into(),
                display_name: "Creator".into(),
                role: Role::Operator,
                life_scope: "*".into(),
            })
            .await?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&token_path)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        token
    };
    let listener = tokio::net::TcpListener::bind(address).await?;
    let address = listener.local_addr()?;
    let mut app = App::new(store.clone(), Duration::from_millis(500));
    app.reading_demo = true;
    let stop = app.shutdown.clone();
    let server_stop = stop.clone();
    let http_app = app.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(http_app))
            .with_graceful_shutdown(server_stop.cancelled_owned())
            .await
    });
    let url = format!("http://{address}");
    let setup_url = url.clone();
    let initialized = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "cannot create demo client")?;
        let life: Value = client
            .post(format!("{setup_url}/v1/replicants"))
            .bearer_auth(token.trim())
            .header("Idempotency-Key", "reading-demo-create-v1")
            .json(&serde_json::json!({"seed": include_str!("../examples/mara.toml")}))
            .send()
            .map_err(|_| "demo create request failed")?
            .error_for_status()
            .map_err(|_| "demo create rejected")?
            .json()
            .map_err(|_| "invalid create response")?;
        let id = life["id"].as_str().ok_or("missing life id")?.to_string();
        client
            .post(format!("{setup_url}/v1/replicants/{id}/library"))
            .bearer_auth(token.trim())
            .header("Idempotency-Key", "reading-demo-story-v1")
            .json(&story())
            .send()
            .map_err(|_| "demo grant request failed")?
            .error_for_status()
            .map_err(|_| "demo grant rejected")?;
        Ok(id)
    })
    .await;
    let id = match initialized {
        Ok(Ok(id)) => id,
        other => {
            stop.cancel();
            server.await??;
            store.close().await;
            return Err(format!("demo setup failed: {other:?}").into());
        }
    };
    let worker = tokio::spawn(app.worker());
    println!(
        "Scripted reading demo at {url} (no live model).\nToken file: {}\nLife: {id}\nIn the TUI: select {id}, then timeline, memories, decisions or status.\nThe story is read twice, the opinion changes, then the life reflects and waits.\nThis directory resumes on restart; use a new directory for a fresh run.\nCtrl-C stops the daemon.",
        token_path.display()
    );
    let result = tokio::signal::ctrl_c().await;
    stop.cancel();
    worker.await?;
    server.await??;
    store.close().await;
    result?;
    Ok(())
}
