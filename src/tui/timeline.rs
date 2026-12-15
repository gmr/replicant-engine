//! A readable projection of the scoped event journal.
use super::{chat::wrapped, sanitize};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Paragraph, Row, Table, TableState},
};
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder, Response},
};
use serde_json::Value;
use std::sync::OnceLock;

pub(super) fn request_recent(
    client: &Client,
    request: RequestBuilder,
) -> reqwest::Result<(Response, bool)> {
    let request = request.build()?;
    let fallback = request.try_clone();
    let response = client.execute(request)?;
    // Older daemons reject the recent parameter at query extraction.
    if response.status() == StatusCode::BAD_REQUEST
        && let Some(mut fallback) = fallback
    {
        fallback.url_mut().set_query(None);
        return client.execute(fallback).map(|response| (response, false));
    }
    Ok((response, true))
}

pub(super) fn label(value: &str) -> String {
    value.replace('_', " ")
}

pub(super) fn time(value: &str, format: &str) -> String {
    static ZONE: OnceLock<chrono_tz::Tz> = OnceLock::new();
    let zone = ZONE.get_or_init(|| {
        iana_time_zone::get_timezone()
            .ok()
            .and_then(|name| name.parse().ok())
            .unwrap_or(chrono_tz::UTC)
    });
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(zone).format(format).to_string())
        .unwrap_or_else(|_| "—".into())
}

pub struct TimelineEntry {
    observed_at: String,
    pub action: String,
    pub actor: String,
    pub content: String,
    pub decision: Option<uuid::Uuid>,
}

impl TimelineEntry {
    fn from_event(event: &Value, operator: Option<&str>) -> Self {
        let kind = event["kind"].as_str().unwrap_or("event");
        let life = event["life_id"].as_str();
        let p = &event["payload"];
        let text = |key: &str| p[key].as_str().unwrap_or("");
        let event_actor = p["sender_id"].as_str().or(p["actor_id"].as_str());
        let actor = if event_actor.is_some() && event_actor == life {
            "Replicant"
        } else if event_actor.is_some() && event_actor == operator {
            "Operator"
        } else {
            match kind {
                "message" if p.get("exchange_id").is_some() => "Peer replicant",
                "message" => "Creator",
                "created" | "lifecycle" | "operator_restored" | "reasoning_access"
                | "reasoning_deleted" | "work_revoked" => "Operator",
                "policy_audit"
                | "work_read"
                | "opinion_recorded"
                | "reflection_recorded"
                | "draft_revision_created"
                | "goal_created"
                | "goal_completed"
                | "goal_abandoned"
                | "sleep_started"
                | "dream_recorded"
                | "notebook_entry_written"
                | "notebook_question_resolved"
                | "research_authorized" => "Replicant",
                _ => "Engine",
            }
        };
        let (action, content) = match kind {
            "message" => ("Message".into(), text("body").into()),
            "created" => ("Created".into(), text("name").into()),
            "lifecycle" => ("Lifecycle".into(), label(text("status"))),
            "policy_audit" => (
                match text("creator_response") {
                    "declined" => "Declined to reply".into(),
                    "deferred" => "Deferred reply".into(),
                    "wait" => "Chose silence".into(),
                    _ if text("action_kind").is_empty() => "Decision".into(),
                    _ => format!("Decided to {}", label(text("action_kind"))),
                },
                [label(text("verdict")), text("reason").into()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            "work_reserved" => (
                "Inference started".into(),
                "Processing a wake or message".into(),
            ),
            "inference_failed" => (
                "Inference failed".into(),
                if p["retry_scheduled"] == true {
                    let task = label(text("task"));
                    if task.is_empty() {
                        format!("{} · Retry scheduled", text("error"))
                    } else {
                        format!("{task} · {} · Retry scheduled", text("error"))
                    }
                } else {
                    text("error").into()
                },
            ),
            "appraisal_skipped" => ("Reading appraisal skipped".into(), label(text("reason"))),
            "appraisal_rejected" => ("Reading appraisal rejected".into(), label(text("reason"))),
            "relationship_appraisal_skipped" => (
                "Relationship appraisal skipped".into(),
                label(text("reason")),
            ),
            "relationship_appraisal_rejected" => (
                "Relationship appraisal rejected".into(),
                label(text("reason")),
            ),
            "conversation_memory_candidate_rejected" => {
                ("Memory candidate rejected".into(), label(text("reason")))
            }
            "work_read" => (
                "Read".into(),
                match (p["page"].as_u64(), p["page_count"].as_u64()) {
                    (Some(page), Some(total)) => {
                        format!("{} · Page {page} of {total}", text("work_id"))
                    }
                    _ => text("work_id").into(),
                },
            ),
            "work_granted" => ("Added to library".into(), text("work_id").into()),
            "work_revoked" => ("Reading revoked".into(), text("work_id").into()),
            "reflection_recorded" => ("Reflection".into(), text("body").into()),
            "opinion_recorded" => (
                if p["provisional"] == true {
                    "Provisional opinion"
                } else {
                    "Opinion"
                }
                .into(),
                text("assessment").into(),
            ),
            "draft_revision_created" => ("Private draft".into(), text("title").into()),
            "goal_created" => ("Set a goal".into(), text("intention").into()),
            "goal_abandoned" => ("Abandoned goal".into(), text("reason").into()),
            "notebook_entry_written" => ("Notebook".into(), label(text("kind"))),
            "notebook_question_resolved" => ("Resolved question".into(), String::new()),
            "conversation_memory_reviewed" => (
                "Reviewed conversation".into(),
                format!("Saved {} memories", p["retained"].as_u64().unwrap_or(0)),
            ),
            "creator_reply_superseded" => (
                "Reply replaced".into(),
                "Newer creator input arrived before the decision committed.".into(),
            ),
            "commitment_changed" => ("Commitment".into(), label(text("change"))),
            "sleep_started" => ("Fell asleep".into(), String::new()),
            "sleep_ended" | "wake" => ("Woke".into(), label(text("reason"))),
            _ => (label(kind), String::new()),
        };
        Self {
            observed_at: event["observed_at"].as_str().unwrap_or("").into(),
            action: sanitize(&action),
            actor: actor.into(),
            content: sanitize(&content).replace('\t', "    "),
            decision: (kind == "policy_audit")
                .then(|| p["action_id"].as_str().or(event["cause"].as_str()))
                .flatten()
                .and_then(|id| uuid::Uuid::parse_str(id).ok()),
        }
    }

    pub(super) fn detail(&self) -> String {
        format!(
            "{} · {} · {}\n\n{}",
            time(&self.observed_at, "%Y-%m-%d %H:%M:%S %Z"),
            self.action,
            self.actor,
            if self.content.is_empty() {
                "No content for this event."
            } else {
                &self.content
            },
        )
    }
}

#[derive(Default)]
pub struct Timeline {
    pub entries: Vec<TimelineEntry>,
    pub(super) no_newer_events: bool,
    state: TableState,
}

impl Timeline {
    pub fn set_page(&mut self, page: &Value, operator: Option<&str>) {
        self.entries = page["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|event| TimelineEntry::from_event(event, operator))
            .collect();
        self.state = TableState::default().with_selected((!self.entries.is_empty()).then_some(0));
    }

    pub fn selected(&self) -> Option<&TimelineEntry> {
        self.state
            .selected()
            .and_then(|index| self.entries.get(index))
    }

    pub fn move_selection(&mut self, delta: isize) {
        if let Some(index) = self.state.selected() {
            self.state.select(Some(
                index
                    .saturating_add_signed(delta)
                    .min(self.entries.len() - 1),
            ));
        }
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let title = if self.no_newer_events {
            " Timeline · No newer events · ↑↓ select · Enter details "
        } else {
            " Timeline · ↑↓ select · Enter details · more loads next page "
        };
        let block = Block::bordered().title(title);
        if self.entries.is_empty() || area.width < 44 || area.height < 4 {
            let message = if self.entries.is_empty() {
                "No events on this page."
            } else {
                "Enlarge the terminal to read the timeline."
            };
            frame.render_widget(Paragraph::new(message).block(block), area);
            return;
        }
        let (date, action, actor, pattern) = if area.width >= 86 {
            (19, 20, 14, "%Y-%m-%d %H:%M:%S")
        } else {
            (11, 13, 10, "%m-%d %H:%M")
        };
        let width = (area.width - 5 - date - action - actor) as usize;
        let rows = self.entries.iter().map(|entry| {
            let lines = wrapped(&entry.content, width);
            let last = lines.len().min(3);
            let content = if lines.len() <= last {
                lines.join("\n")
            } else {
                [lines[0].as_str(), lines[1].as_str(), "…"].join("\n")
            };
            let actions = wrapped(&entry.action, action as usize);
            let actors = wrapped(&entry.actor, actor as usize);
            let height = last.max(actions.len()).max(actors.len());
            Row::new([
                time(&entry.observed_at, pattern),
                actions.join("\n"),
                actors.join("\n"),
                content,
            ])
            .height(height as u16)
            .bottom_margin(1)
        });
        frame.render_stateful_widget(
            Table::new(
                rows,
                [
                    Constraint::Length(date),
                    Constraint::Length(action),
                    Constraint::Length(actor),
                    Constraint::Min(1),
                ],
            )
            .header(
                Row::new(["Time", "Action", "Actor", "Content"]).style(
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
            )
            .row_highlight_style(Style::default().bg(Color::DarkGray))
            .block(block),
            area,
            &mut self.state,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    #[test]
    fn recent_request_uses_the_compatible_page_when_the_daemon_rejects_the_option() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/timeline", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            for (path, status, body) in [
                (
                    "/timeline?recent=true",
                    "400 Bad Request",
                    "unknown field recent",
                ),
                (
                    "/timeline",
                    "200 OK",
                    r#"{"items":[],"next_cursor":"legacy"}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), format!("GET {path} HTTP/1.1"));
                let mut authorized = false;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    authorized |= line.eq_ignore_ascii_case("Authorization: Bearer fixture\r\n");
                }
                assert!(authorized);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let client = Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let request = client
            .get(format!("{base}?recent=true"))
            .bearer_auth("fixture");
        let (response, recent) = request_recent(&client, request).unwrap();
        assert!(!recent);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.json::<Value>().unwrap()["next_cursor"], "legacy");
        server.join().unwrap();
    }
}
