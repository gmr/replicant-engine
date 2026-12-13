//! Basic creator/management client. Every operation goes through HTTP.
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    widgets::{Block, Paragraph, Wrap},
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
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}
pub fn run(url: &str, token_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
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
    let identity = format!(
        "role={} actor={}",
        identity["role"].as_str().unwrap_or("unknown"),
        identity["actor_id"].as_str().unwrap_or("unknown")
    );
    enable_raw_mode()?;
    let _guard = TerminalGuard;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut input = String::new();
    let mut scroll = 0u16;
    let mut next_cursor = String::new();
    let mut page_kind = "timeline";
    let mut selected = String::new();
    let mut output = "Use list or create <seed-path>, then select <id>.".to_string();
    loop {
        terminal.draw(|frame| {
            let regions = Layout::vertical([Constraint::Length(6), Constraint::Min(2), Constraint::Length(3)]).split(frame.area());
            frame.render_widget(Paragraph::new(format!("replicant-engine · {identity}\nSelected: {}\nlist | create <path> | select <id> | say <text> | timeline | status | decisions | more | pause | resume | remove | quit · PgUp/PgDn", sanitize(&selected))).wrap(Wrap { trim: true }).block(Block::bordered()), regions[0]);
            frame.render_widget(Paragraph::new(sanitize(&output)).wrap(Wrap { trim: false }).scroll((scroll, 0)).block(Block::bordered().title("Authorized API response")), regions[1]);
            frame.render_widget(Paragraph::new(sanitize(&input)).block(Block::bordered().title("Command")), regions[2]);
        })?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        if let Event::Key(key) = event::read()? {
            if key.kind != KeyEventKind::Press {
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
                    let request: Result<(Method, String, Option<Value>), String> = match cmd {
                        "list" => Ok((Method::GET, "/v1/replicants".into(), None)),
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
                        "timeline" | "status" | "decisions" => Ok((
                            Method::GET,
                            format!("/v1/replicants/{selected}/{cmd}"),
                            None,
                        )),
                        "more" if !next_cursor.is_empty() => Ok((
                            Method::GET,
                            format!("/v1/replicants/{selected}/{page_kind}?cursor={next_cursor}"),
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
                    output = match request {
                        Err(message) => message,
                        Ok((method, path, body)) => {
                            let mut req = client
                                .request(method, format!("{}{path}", url.trim_end_matches('/')))
                                .bearer_auth(token.trim())
                                .header("Idempotency-Key", Uuid::new_v4().to_string());
                            if let Some(body) = body {
                                req = req.json(&body);
                            }
                            match req.send() {
                                Ok(response) => { let status = response.status(); match response.json::<Value>() { Ok(body) => { if let Some(cursor) = body["next_cursor"].as_str() { next_cursor = cursor.to_owned(); if cmd == "timeline" || cmd == "decisions" { page_kind = if cmd == "decisions" { "decisions" } else { "timeline" }; } } format!("{status}\n{}", serde_json::to_string_pretty(&body)?) }, Err(_) => "Invalid API response.".into() } }
                                Err(_) => "Request failed. The daemon may be unavailable; a mutation's outcome may be unknown.".into()
                            }
                        }
                    };
                }
                _ => {}
            }
        }
    }
    Ok(())
}
