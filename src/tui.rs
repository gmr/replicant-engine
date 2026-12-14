//! Basic creator/management client. Every operation goes through HTTP.
pub mod chat;
pub mod requests;

pub fn run(url: &str, token_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    chat::run(url, token_file)
}
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use std::{io, path::Path, time::Duration};
use uuid::Uuid;

pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}
struct TerminalGuard;
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            LeaveAlternateScreen
        );
    }
}
pub fn run_commands(
    url: &str,
    token_file: &Path,
    initial_selection: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let parsed = reqwest::Url::parse(url)?;
    if parsed.scheme() != "http"
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
    {
        return Err("client requires a loopback HTTP URL".into());
    }
    let token = std::fs::read_to_string(token_file)?;
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let identity: Value = client
        .get(format!("{}/v1/me", url.trim_end_matches('/')))
        .bearer_auth(token.trim())
        .send()?
        .error_for_status()?
        .json()?;
    let health: Value = client
        .get(format!("{}/v1/health", url.trim_end_matches('/')))
        .send()?
        .error_for_status()?
        .json()?;
    let identity = format!(
        "role={} actor={} provider={}",
        identity["role"].as_str().unwrap_or("unknown"),
        identity["actor_id"].as_str().unwrap_or("unknown"),
        health["provider"].as_str().unwrap_or("unknown")
    );
    enable_raw_mode()?;
    let _guard = TerminalGuard;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut input = String::new();
    let mut history = requests::RequestHistory::default();
    let mut scroll = 0u16;
    let mut next_cursor = String::new();
    let mut page_kind = "timeline";
    let mut selected = initial_selection.to_owned();
    let mut output = "Use list to select by name, or create <seed-path>.".to_string();
    let mut picker: Option<(Vec<chat::Life>, ListState)> = None;
    loop {
        terminal.draw(|frame| {
            let regions = Layout::vertical([Constraint::Length(6), Constraint::Min(2), Constraint::Length(3)]).split(frame.area());
            frame.render_widget(Paragraph::new(format!("replicant-engine · {identity}\nSelected: {}\nlist | select <id> | say <text> | timeline | status | decisions | library | goals | self | graph | contacts | invitations | introduce <other-id> <note> | block | unblock | mute | unmute | drafts | memories | search <text> | help | quit · PgUp/PgDn", sanitize(&selected))).wrap(Wrap { trim: true }).block(Block::bordered()), regions[0]);
            if let Some((lives, state)) = picker.as_mut() {
                let rows = lives.iter().map(|life| ListItem::new(format!("{} · {}", life.name, life.status))).collect::<Vec<_>>();
                frame.render_stateful_widget(
                    List::new(rows).block(Block::bordered().title(" Replicants · ↑↓ move · Enter selects · Esc cancels "))
                        .highlight_symbol("› ").highlight_style(Style::default().fg(Color::Cyan)),
                    regions[1], state,
                );
            } else {
                frame.render_widget(Paragraph::new(sanitize(&output)).wrap(Wrap { trim: false }).scroll((scroll, 0)).block(Block::bordered().title("Authorized API response")), regions[1]);
            }
            frame.render_widget(Paragraph::new(sanitize(&input)).block(Block::bordered().title("Advanced command · Esc returns to chat")), regions[2]);
        })?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if let Some((lives, state)) = picker.as_mut() {
                match key.code {
                    KeyCode::Up => {
                        state.select(Some(state.selected().unwrap_or(0).saturating_sub(1)))
                    }
                    KeyCode::Down => state.select(Some(
                        (state.selected().unwrap_or(0) + 1).min(lives.len() - 1),
                    )),
                    KeyCode::Enter => {
                        if let Some(life) = state.selected().and_then(|index| lives.get(index)) {
                            selected.clone_from(&life.id);
                            next_cursor.clear();
                            output = format!(
                                "Selected {}. Use status, timeline, or Esc to return to chat.",
                                life.name
                            );
                        }
                        picker = None;
                    }
                    KeyCode::Esc => picker = None,
                    _ => {}
                }
                continue;
            }
            match key.code {
                KeyCode::Esc => break,
                KeyCode::PageDown => scroll = scroll.saturating_add(10),
                KeyCode::PageUp => scroll = scroll.saturating_sub(10),
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) if input.len() < 16384 => input.push(c),
                KeyCode::Enter => {
                    scroll = 0;
                    let line = std::mem::take(&mut input);
                    let (cmd, arg) = line.split_once(' ').unwrap_or((&line, ""));
                    if cmd == "quit" {
                        break;
                    }
                    if cmd == "select" {
                        if Uuid::parse_str(arg).is_ok() {
                            selected = arg.into();
                            next_cursor.clear();
                            output =
                                "Life selected. Use status, timeline or decisions to inspect it."
                                    .into();
                        } else {
                            output = "Invalid life ID.".into();
                        }
                        continue;
                    }
                    if cmd == "help" {
                        output = "list | host | create <seed.toml> | select <id>\nsay <text> | timeline | decisions | more | status\nlibrary | import <work.json> | revoke <work-id>\nshare-permissions | approve-share <peer> <work> <revision> | revoke-share <permission>\ngoals | self | graph | contacts | invitations | introduce <other-id> <note> | block | unblock | mute | unmute | drafts | draft <id> | memories | search <words> | search-options <JSON> (scoped recall; use graph <graph_node> on a hit)\ngraph [node-id] | graph-at <sequence> | rebuild-graph\npause | resume | remove | pending | retry <id> | quit\nReads never wake a life. PgUp/PgDn scroll. Provider shown above.".into();
                        continue;
                    }
                    if cmd == "pending" {
                        output = serde_json::to_string_pretty(&history.summary())?;
                        continue;
                    }
                    let request = if cmd == "retry" {
                        history.retry(arg).map_err(str::to_owned)
                    } else {
                        let request: Result<(Method, String, Option<Value>), String> = match cmd {
                            "list" => Ok((Method::GET, "/v1/replicants".into(), None)),
                            "host" => Ok((Method::GET, "/v1/host/budget".into(), None)),
                            "create" => std::fs::read_to_string(arg)
                                .map(|seed| {
                                    (
                                        Method::POST,
                                        "/v1/replicants".into(),
                                        Some(json!({"seed": seed})),
                                    )
                                })
                                .map_err(|_| "Cannot read seed file.".into()),
                            _ if selected.is_empty() => Err("Select a life first.".into()),
                            "say" => Ok((
                                Method::POST,
                                format!("/v1/threads/{selected}/messages"),
                                Some(json!({"body":arg})),
                            )),
                            "share-permissions" => Ok((
                                Method::GET,
                                format!("/v1/replicants/{selected}/share-permissions"),
                                None,
                            )),
                            "approve-share" => {
                                let parts: Vec<_> = arg.split_whitespace().collect();
                                if let [peer, work, revision] = parts.as_slice() {
                                    Ok((
                                        Method::POST,
                                        format!("/v1/replicants/{selected}/share-permissions"),
                                        Some(
                                            json!({"recipient":peer,"work_id":work,"revision":revision,"purpose":"reading","allowed_use":"private_read","assessment":"clear_for_export"}),
                                        ),
                                    ))
                                } else {
                                    Err("Use approve-share <peer-id> <work-id> <revision> after reviewing the exact export content and rights.".into())
                                }
                            }
                            "revoke-share" if !arg.is_empty() => Ok((
                                Method::DELETE,
                                format!("/v1/replicants/{selected}/share-permissions/{arg}"),
                                None,
                            )),
                            "invitations" => Ok((
                                Method::GET,
                                format!("/v1/replicants/{selected}/invitations"),
                                None,
                            )),
                            "introduce" => match arg.split_once(' ') {
                                Some((other, note)) if !note.trim().is_empty() => Ok((
                                    Method::POST,
                                    "/v1/introductions".into(),
                                    Some(json!({"left":selected,"right":other,"note":note})),
                                )),
                                _ => Err("Use introduce <other-life-id> <note>.".into()),
                            },
                            "contacts" => Ok((
                                Method::GET,
                                format!("/v1/replicants/{selected}/contacts"),
                                None,
                            )),
                            "mute" | "unmute" => Ok((
                                Method::POST,
                                format!("/v1/replicants/{selected}/contact-mute"),
                                Some(json!({"muted": cmd == "mute"})),
                            )),
                            "block" | "unblock" => Ok((
                                Method::POST,
                                format!("/v1/replicants/{selected}/contact-boundary"),
                                Some(json!({"blocked": cmd == "block"})),
                            )),
                            "graph" | "graph-at" => {
                                let mut url =
                                    reqwest::Url::parse("http://localhost/").expect("static URL");
                                url.set_path(&format!("/v1/replicants/{selected}/graph"));
                                if !arg.is_empty() {
                                    url.query_pairs_mut().append_pair(
                                        if cmd == "graph-at" { "at" } else { "node" },
                                        arg,
                                    );
                                }
                                Ok((
                                    Method::GET,
                                    format!(
                                        "{}{}",
                                        url.path(),
                                        url.query().map(|q| format!("?{q}")).unwrap_or_default()
                                    ),
                                    None,
                                ))
                            }
                            "rebuild-graph" => Ok((
                                Method::POST,
                                format!("/v1/operator/replicants/{selected}/graph/rebuild"),
                                None,
                            )),
                            "draft" => Ok((
                                reqwest::Method::GET,
                                format!("/v1/replicants/{selected}/drafts/{arg}"),
                                None,
                            )),
                            "timeline" | "status" | "decisions" | "library" | "memories"
                            | "goals" | "drafts" | "self" => Ok((
                                Method::GET,
                                format!("/v1/replicants/{selected}/{cmd}"),
                                None,
                            )),
                            "import" => std::fs::read_to_string(arg)
                                .map_err(|_| "Cannot read work file.".to_string())
                                .and_then(|source| {
                                    serde_json::from_str::<crate::continuity::WorkInput>(&source)
                                        .map_err(|_| "Invalid work JSON.".into())
                                })
                                .map(|work| {
                                    (
                                        Method::POST,
                                        format!("/v1/replicants/{selected}/library"),
                                        Some(serde_json::to_value(work).expect("typed work")),
                                    )
                                }),
                            "search-options" => serde_json::from_str::<
                                crate::continuity::SearchOptions,
                            >(arg)
                            .map_err(|error| error.to_string())
                            .map(|options| {
                                (
                                    Method::POST,
                                    format!("/v1/replicants/{selected}/search"),
                                    Some(serde_json::to_value(options).expect("typed search")),
                                )
                            }),
                            "search" => Ok((
                                Method::POST,
                                format!("/v1/replicants/{selected}/search"),
                                Some(json!({"query": arg})),
                            )),
                            "revoke"
                                if !arg.is_empty()
                                    && arg.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
                                    }) =>
                            {
                                Ok((
                                    Method::DELETE,
                                    format!("/v1/replicants/{selected}/library/{arg}"),
                                    None,
                                ))
                            }
                            "more" if !next_cursor.is_empty() => Ok((
                                Method::GET,
                                format!(
                                    "/v1/replicants/{selected}/{page_kind}?cursor={next_cursor}"
                                ),
                                None,
                            )),
                            "pause" | "resume" => Ok((
                                Method::POST,
                                format!("/v1/replicants/{selected}/{cmd}"),
                                None,
                            )),
                            "remove" => {
                                Ok((Method::DELETE, format!("/v1/replicants/{selected}"), None))
                            }
                            _ => Err("Unknown command.".into()),
                        };
                        request.and_then(|(method, path, body)| {
                            history.prepare(method, path, body).map_err(str::to_owned)
                        })
                    };
                    output = match request {
                        Err(message) => message,
                        Ok(request) => {
                            let mut req = client
                                .request(
                                    request.method.clone(),
                                    format!("{}{}", url.trim_end_matches('/'), request.path),
                                )
                                .bearer_auth(token.trim())
                                .header("Idempotency-Key", &request.key);
                            if let Some(body) = &request.body {
                                req = req.json(body);
                            }
                            let uncertain = if request.is_read() {
                                "Read failed. Try the command again.".to_string()
                            } else {
                                format!(
                                    "Outcome unknown. Use retry {} to resend the same request. Pending requests are retained until this TUI exits.",
                                    request.key
                                )
                            };
                            match req.send() {
                                Ok(response) => {
                                    let status = response.status();
                                    match response.json::<Value>() {
                                        Ok(body) => {
                                            if !status.is_server_error()
                                                && status != reqwest::StatusCode::REQUEST_TIMEOUT
                                            {
                                                history.resolve(&request.key);
                                            }
                                            if cmd == "list" && status.is_success() {
                                                let lives = chat::Life::parse_list(&body);
                                                if lives.is_empty() {
                                                    output = "No replicants are available.".into();
                                                } else {
                                                    let index = lives
                                                        .iter()
                                                        .position(|life| life.id == selected)
                                                        .unwrap_or(0);
                                                    picker = Some((
                                                        lives,
                                                        ListState::default()
                                                            .with_selected(Some(index)),
                                                    ));
                                                }
                                                continue;
                                            }
                                            if let Some(cursor) = body["next_cursor"].as_str() {
                                                next_cursor = cursor.to_owned();
                                                if cmd == "timeline" || cmd == "decisions" {
                                                    page_kind = if cmd == "decisions" {
                                                        "decisions"
                                                    } else {
                                                        "timeline"
                                                    };
                                                }
                                            }
                                            let suffix = if status.is_server_error()
                                                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                                            {
                                                format!("\n{uncertain}")
                                            } else {
                                                String::new()
                                            };
                                            format!(
                                                "{status}\n{}{suffix}",
                                                serde_json::to_string_pretty(&body)?
                                            )
                                        }
                                        Err(_) => uncertain,
                                    }
                                }
                                Err(_) => uncertain,
                            }
                        }
                    };
                }
                _ => {}
            }
        }
    }
    Ok(selected)
}
