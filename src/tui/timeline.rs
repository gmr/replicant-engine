//! A readable projection of the scoped event journal.
use super::{chat::wrapped, sanitize};
use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, Paragraph, Row, Table, TableState},
};
use reqwest::{
    StatusCode, Url,
    blocking::{Client, RequestBuilder, Response},
};
use serde_json::Value;
use std::{
    sync::{OnceLock, mpsc},
    time::Duration,
};

const LIVE_ROWS: usize = 500;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

pub(super) enum Update {
    Page(Value),
    Retrying,
    Unavailable,
}

pub(super) struct LiveFeed {
    stop: mpsc::Sender<()>,
    updates: mpsc::Receiver<Update>,
}

impl LiveFeed {
    pub(super) fn start(client: Client, url: Url, token: String, mut cursor: String) -> Self {
        let (stop, stopped) = mpsc::channel();
        let (send, updates) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut retrying = false;
            loop {
                let result = client
                    .get(url.clone())
                    .bearer_auth(&token)
                    .query(&[("cursor", &cursor)])
                    .send()
                    .and_then(Response::error_for_status)
                    .and_then(|response| response.json::<Value>())
                    .map(|page| {
                        let count = page["items"].as_array()?.len();
                        let next = page["next_cursor"].as_str()?.to_owned();
                        Some((page, next, count))
                    });
                let mut full_page = false;
                match result {
                    Ok(Some((page, next, count))) => {
                        full_page = count == 100;
                        if count > 0 {
                            cursor = next;
                        }
                        if (count > 0 || retrying) && send.send(Update::Page(page)).is_err() {
                            break;
                        }
                        retrying = false;
                    }
                    Err(ref error)
                        if matches!(
                            error.status(),
                            Some(
                                StatusCode::BAD_REQUEST
                                    | StatusCode::UNAUTHORIZED
                                    | StatusCode::FORBIDDEN
                                    | StatusCode::NOT_FOUND
                            )
                        ) =>
                    {
                        let _ = send.send(Update::Unavailable);
                        break;
                    }
                    _ => {
                        if !retrying && send.send(Update::Retrying).is_err() {
                            break;
                        }
                        retrying = true;
                    }
                }
                let delay = if full_page {
                    Duration::ZERO
                } else {
                    POLL_INTERVAL
                };
                if !matches!(
                    stopped.recv_timeout(delay),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self { stop, updates }
    }

    pub(super) fn take_update(&self) -> Option<Update> {
        self.updates.try_recv().ok()
    }
}

impl Drop for LiveFeed {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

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
    /// A stored failed attempt, when the operator captures rejected output.
    pub attempt: Option<uuid::Uuid>,
    detail_context: String,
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
                | "notebook_entry_changed"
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
            "inference_failed" => {
                // Reason codes name engine fields only, never model output.
                // The error text already names a decode code; do not repeat it.
                let code = [text("rejection_code"), text("decode_reason")]
                    .into_iter()
                    .find(|code| !code.is_empty() && !text("error").contains(code))
                    .map(|code| match text("rejection_field") {
                        "" => format!(" [{code}]"),
                        field => format!(" [{code} at {field}]"),
                    })
                    .unwrap_or_default();
                let error = format!("{}{code}", text("error"));
                (
                    "Inference failed".into(),
                    if p["retry_scheduled"] == true {
                        let task = label(text("task"));
                        if task.is_empty() {
                            format!("{error} · Retry scheduled")
                        } else {
                            format!("{task} · {error} · Retry scheduled")
                        }
                    } else {
                        error
                    },
                )
            }
            "inference_retried" => ("Asked again".into(), text("error").into()),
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
            "notebook_entry_changed" => ("Notebook".into(), label(text("change"))),
            "notebook_question_resolved" => ("Resolved question".into(), String::new()),
            "conversation_memory_reviewed" => (
                "Reviewed conversation".into(),
                format!("Saved {} memories", p["retained"].as_u64().unwrap_or(0)),
            ),
            "creator_reply_superseded" => (
                "Reply replaced".into(),
                "Newer creator input arrived before the decision committed.".into(),
            ),
            "feed_changed" => (format!("Feed {}", text("change")), text("url").into()),
            "feed_updated" => (
                format!("New in {}", text("title")),
                p["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" · "),
            ),
            "tool_requested" => ("Asked for a tool".into(), text("capability").into()),
            "tool_request_answered" => (
                format!("Tool request {}", text("status")),
                text("capability").into(),
            ),
            "project_changed" => (format!("Project {}", text("change")), text("text").into()),
            "commitment_changed" => ("Commitment".into(), label(text("change"))),
            "recall_planning" => ("Recall planning".into(), label(text("status"))),
            "sleep_started" => ("Fell asleep".into(), String::new()),
            "sleep_requested" => ("Put to sleep".into(), "by the creator".into()),
            "rest_refreshed" => ("Rested".into(), "by the creator".into()),
            "sleep_ended" | "wake" => ("Woke".into(), label(text("reason"))),
            _ => (label(kind), String::new()),
        };
        let attempt = p["attempt_id"]
            .as_str()
            .filter(|_| kind == "inference_failed")
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let decision = match kind {
            "policy_audit" => p["action_id"].as_str().or(event["cause"].as_str()),
            "inference_failed" if attempt.is_some() => event["cause"].as_str(),
            _ => None,
        }
        .and_then(|id| uuid::Uuid::parse_str(id).ok());
        let detail_context = match kind {
            "policy_audit" => {
                let mut lines = Vec::new();
                if text("verdict") == "hold_for_review" {
                    lines.push("The action was withheld and this decision is closed.".into());
                }
                let check = &p["assessment_check"];
                if let (Some(bytes), Some(limit)) =
                    (check["bytes"].as_u64(), check["max_bytes"].as_u64())
                {
                    let explanation = match check["issue"].as_str() {
                        Some("assessment_too_long") => "The assessment exceeded its size limit.",
                        Some("empty_assessment") => "The assessment contained no text.",
                        Some("reading_evidence_not_eligible") => {
                            "The reading encounter or prior assessment was ineligible."
                        }
                        _ => "The assessment passed the reading evidence check.",
                    };
                    lines.push(format!(
                        "{explanation}\nSubmitted {bytes} UTF-8 bytes. Limit at the time was {limit} bytes."
                    ));
                }
                if let Some(id) = decision {
                    lines.push(format!("Decision ID {id}"));
                }
                lines.join("\n\n")
            }
            "appraisal_skipped" if text("reason") == "action_denied_by_policy" => {
                let decision_id = event["cause"]
                    .as_str()
                    .and_then(|id| uuid::Uuid::parse_str(id).ok());
                let info = "The mood appraisal was part of an action that could not proceed. Open the policy decision to inspect the action.";
                decision_id.map_or_else(|| info.into(), |id| format!("{info}\n\nDecision ID {id}"))
            }
            _ => String::new(),
        };
        Self {
            observed_at: event["observed_at"].as_str().unwrap_or("").into(),
            action: sanitize(&action),
            actor: actor.into(),
            content: sanitize(&content).replace('\t', "    "),
            decision,
            attempt,
            detail_context,
        }
    }

    pub(super) fn detail(&self) -> String {
        let mut detail = format!(
            "{} · {} · {}\n\n{}",
            time(&self.observed_at, "%Y-%m-%d %H:%M:%S %Z"),
            self.action,
            self.actor,
            if self.content.is_empty() {
                "No content for this event."
            } else {
                &self.content
            },
        );
        if !self.detail_context.is_empty() {
            detail.push_str("\n\n");
            detail.push_str(&self.detail_context);
        }
        detail
    }
}

#[derive(Default)]
pub struct Timeline {
    pub entries: Vec<TimelineEntry>,
    pub(super) no_newer_events: bool,
    state: TableState,
    latest_sequence: Option<i64>,
    live: bool,
    retrying: bool,
}

impl Timeline {
    pub fn set_page(&mut self, page: &Value, operator: Option<&str>) {
        self.entries = page["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|event| TimelineEntry::from_event(event, operator))
            .collect();
        self.latest_sequence = page["items"]
            .as_array()
            .and_then(|items| items.last())
            .and_then(|event| event["sequence"].as_i64());
        self.state = TableState::default().with_selected((!self.entries.is_empty()).then_some(0));
    }

    pub(super) fn start_live(&mut self) {
        self.live = true;
        self.move_selection(isize::MAX);
    }

    pub(super) fn apply_update(
        &mut self,
        update: Update,
        operator: Option<&str>,
        details_open: bool,
    ) {
        let page = match update {
            Update::Page(page) => page,
            Update::Retrying => {
                self.retrying = true;
                return;
            }
            Update::Unavailable => return,
        };
        self.retrying = false;
        let following = !details_open && self.following_latest();
        for event in page["items"].as_array().into_iter().flatten() {
            if let Some(sequence) = event["sequence"].as_i64()
                && self.latest_sequence.is_none_or(|latest| sequence > latest)
            {
                self.entries
                    .push(TimelineEntry::from_event(event, operator));
                self.latest_sequence = Some(sequence);
            }
        }
        let removed = self.entries.len().saturating_sub(LIVE_ROWS);
        self.entries.drain(..removed);
        *self.state.offset_mut() = self.state.offset().saturating_sub(removed);
        let selected = if following || self.state.selected().is_none() {
            self.entries.len().checked_sub(1)
        } else {
            self.state
                .selected()
                .map(|index| index.saturating_sub(removed))
        };
        self.state.select(selected);
    }

    fn following_latest(&self) -> bool {
        self.state.selected() == self.entries.len().checked_sub(1)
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
        let title = if self.retrying {
            " Timeline · Reconnecting… · ↑↓ select · Enter details "
        } else if self.live && self.following_latest() {
            " Timeline · Live · Following latest · ↑↓ select · Enter details "
        } else if self.live {
            " Timeline · Live · End follows latest · ↑↓ select · Enter details "
        } else if self.no_newer_events {
            " Timeline · No newer events · ↑↓ select · Enter details "
        } else {
            " Timeline · ↑↓ select · Enter details · more loads next page "
        };
        let block = Block::bordered().title(title);
        if self.entries.is_empty() || area.width < 44 || area.height < 4 {
            let message = if self.live && self.entries.is_empty() {
                "Waiting for events."
            } else if self.entries.is_empty() {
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
            let end = entry.content.floor_char_boundary(width * 12);
            let lines = wrapped(&entry.content[..end], width);
            let last = lines.len().min(3);
            let content = if lines.len() > last {
                [lines[0].as_str(), lines[1].as_str(), "…"].join("\n")
            } else if end < entry.content.len() {
                lines
                    .iter()
                    .take(2)
                    .map(String::as_str)
                    .chain(["…"])
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                lines.join("\n")
            };
            let actions = wrapped(&entry.action, action as usize);
            let actors = wrapped(&entry.actor, actor as usize);
            let height = content
                .lines()
                .count()
                .max(1)
                .max(actions.len())
                .max(actors.len());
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
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    #[test]
    fn failed_inference_shows_reason_codes() {
        let rejected = TimelineEntry::from_event(
            &json!({"kind":"inference_failed","payload":{
                "error":"the engine rejected the proposed decision: action, evidence or decision fields failed validation",
                "rejection_code":"review.rating.reason_too_long","rejection_field":"review.ratings[].reason",
                "retry_scheduled":false}}),
            None,
        );
        assert!(
            rejected
                .content
                .contains("[review.rating.reason_too_long at review.ratings[].reason]")
        );
        let undecodable = TimelineEntry::from_event(
            &json!({"kind":"inference_failed","payload":{
                "error":"invalid structured decision (code_fence); output withheld",
                "decode_reason":"code_fence","retry_scheduled":true,"task":"waking_decision"}}),
            None,
        );
        assert!(undecodable.content.contains("(code_fence)"));
        assert!(!undecodable.content.contains("[code_fence]"));
        assert!(undecodable.content.ends_with("Retry scheduled"));
        assert!(undecodable.attempt.is_none() && undecodable.decision.is_none());
        let stored = TimelineEntry::from_event(
            &json!({"kind":"inference_failed","cause":"c9dc3733-d8c1-4fe7-8b04-d7c3b3347c4d",
                "payload":{"error":"x","attempt_id":"0b8c6a52-6f4e-4b51-9d3a-2a5d4c1e7f00"}}),
            None,
        );
        assert!(stored.attempt.is_some() && stored.decision.is_some());
    }

    #[test]
    fn held_assessment_details_explain_the_failed_check_without_showing_proposal_text() {
        let entry = TimelineEntry::from_event(
            &json!({
                "kind":"policy_audit",
                "payload":{
                    "action_kind":"assess_reading", "verdict":"hold_for_review", "reason":"risk needs evidence",
                    "action_id":"c9dc3733-d8c1-4fe7-8b04-d7c3b3347c4d",
                    "assessment_check":{"bytes":2275,"max_bytes":2048,"issue":"assessment_too_long"},
                    "assessment":"PRIVATE_PROPOSAL",
                }
            }),
            None,
        );
        let detail = entry.detail();
        assert!(detail.contains("Submitted 2275 UTF-8 bytes. Limit at the time was 2048 bytes."));
        assert!(detail.contains("Decision ID"));
        assert!(detail.contains("this decision is closed."));
        assert!(!detail.contains("PRIVATE_PROPOSAL"));
    }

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

    #[test]
    fn live_feed_resumes_from_its_cursor_and_keeps_the_selected_event() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!(
            "http://{}/timeline",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let page = |sequence, next| {
            json!({
                "next_cursor": next,
                "items": [{"sequence":sequence,"kind":"message","payload":{"body":format!("Row {sequence}")}}]
            })
        };
        let head = page(1, "one");
        let second = page(2, "two");
        let third = page(3, "three");
        let server = thread::spawn(move || {
            for (cursor, status, body) in [
                (
                    "one",
                    "200 OK",
                    json!({"items":[],"next_cursor":"same_position"}),
                ),
                ("one", "503 Service Unavailable", json!({})),
                ("one", "200 OK", second),
                ("two", "200 OK", third),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut request = BufReader::new(&stream);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                assert_eq!(
                    line.trim_end(),
                    format!("GET /timeline?cursor={cursor} HTTP/1.1")
                );
                loop {
                    line.clear();
                    assert_ne!(request.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                let body = body.to_string();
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
        let feed = LiveFeed::start(client, url, "fixture".into(), "one".into());
        let mut view = Timeline::default();
        view.set_page(&head, None);
        view.start_live();
        let update = feed.updates.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(matches!(update, Update::Retrying));
        view.apply_update(update, None, false);
        assert_eq!(view.selected().unwrap().content, "Row 1");
        view.apply_update(
            feed.updates.recv_timeout(Duration::from_secs(4)).unwrap(),
            None,
            false,
        );
        assert_eq!(view.selected().unwrap().content, "Row 2");
        assert!(!view.retrying);
        view.move_selection(-1);
        view.apply_update(
            feed.updates.recv_timeout(Duration::from_secs(4)).unwrap(),
            None,
            false,
        );
        assert_eq!(view.entries.len(), 3);
        assert_eq!(view.selected().unwrap().content, "Row 1");
        view.move_selection(isize::MAX);
        view.apply_update(Update::Page(page(4, "four")), None, false);
        assert_eq!(view.selected().unwrap().content, "Row 4");
        view.apply_update(Update::Page(page(4, "four")), None, false);
        assert_eq!(view.entries.len(), 4);
        server.join().unwrap();
    }
}
