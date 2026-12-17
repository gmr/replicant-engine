//! Basic creator/management client. Every operation goes through HTTP.
pub mod chat;
pub mod requests;
pub mod status;
pub mod timeline;

pub fn run(url: &str, token_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    chat::run(url, token_file)
}
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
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
fn load_file_for_chat(role: &str, path: &str) -> Result<Value, &'static str> {
    use std::io::Read;
    if role != "operator" {
        return Err("Only the operator can attach a file.");
    }
    let path = path.trim();
    if path.is_empty() {
        return Err("Use /file <path>.");
    }
    let path = if let Some(relative) = path.strip_prefix("~/") {
        Path::new(&std::env::var_os("HOME").ok_or("Could not find the home directory.")?)
            .join(relative)
    } else {
        Path::new(path).to_owned()
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Use a UTF-8 file name.")?;
    if !path.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err("Choose a readable regular text file.");
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .map_err(|_| "Could not open the file.")?
        .take(crate::continuity::MAX_WORK_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the file.")?;
    if bytes.len() > crate::continuity::MAX_WORK_BYTES {
        return Err("Text files must be at most 256 KiB.");
    }
    let text = String::from_utf8(bytes).map_err(|_| "The file must be UTF-8 text.")?;
    if text.trim().is_empty() {
        return Err("The text file is empty.");
    }
    Ok(json!({"body":text,"file_name":name}))
}

pub fn draw_text_view(frame: &mut Frame, area: Rect, title: &str, text: &str, scroll: &mut usize) {
    let block = Block::bordered().title(title);
    let body = block.inner(area);
    frame.render_widget(block, area);
    if body.is_empty() {
        return;
    }
    let text = sanitize(text).replace('\t', "    ");
    let lines = chat::wrapped(&text, body.width as usize);
    let height = body.height as usize;
    *scroll = (*scroll).min(lines.len().saturating_sub(height));
    frame.render_widget(
        Paragraph::new(
            lines[*scroll..]
                .iter()
                .take(height)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        body,
    );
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
    run_commands_view(url, token_file, initial_selection, "")
}

fn run_commands_view(
    url: &str,
    token_file: &Path,
    initial_selection: &str,
    command: &str,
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
    let role = identity["role"].as_str().unwrap_or("unknown").to_owned();
    let operator = (identity["role"] == "operator")
        .then(|| identity["actor_id"].as_str())
        .flatten()
        .map(str::to_owned);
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
    let mut input = command.to_owned();
    // Removal has no undo, so it waits here for a second Enter.
    let removal = command.split_whitespace().next() == Some("remove");
    let mut launch = !command.is_empty() && !removal;
    let mut history = requests::RequestHistory::default();
    let mut scroll = 0;
    let mut next_cursor = String::new();
    let mut page_kind = "timeline";
    let mut selected = initial_selection.to_owned();
    let mut output = if removal {
        "Enter removes this life. You cannot undo this. Esc returns to chat.".to_string()
    } else {
        "Use list to select by name, or create <seed-path>.".to_string()
    };
    let mut output_title = "Tools";
    let mut timeline: Option<timeline::Timeline> = None;
    let mut live_feed: Option<timeline::LiveFeed> = None;
    let mut detail: Option<(&str, String)> = None;
    let mut detail_scroll = 0;
    let mut picker: Option<(Vec<chat::Life>, ListState)> = None;
    loop {
        if let Some(update) = live_feed.as_ref().and_then(timeline::LiveFeed::take_update) {
            match update {
                timeline::Update::Unavailable => {
                    live_feed = None;
                    timeline = None;
                    detail = None;
                    next_cursor.clear();
                    output = "Live timeline unavailable. Run timeline to open it again.".into();
                }
                update => {
                    if let Some(view) = &mut timeline {
                        view.apply_update(update, operator.as_deref(), detail.is_some());
                    }
                }
            }
        }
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
            } else if let Some((title, text)) = &detail {
                draw_text_view(frame, regions[1], title, text, &mut detail_scroll);
            } else if let Some(view) = &mut timeline {
                view.draw(frame, regions[1]);
            } else {
                draw_text_view(frame, regions[1], output_title, &output, &mut scroll);
            }
            frame.render_widget(Paragraph::new(sanitize(&input)).block(Block::bordered().title("Advanced command · Esc returns to chat")), regions[2]);
        })?;
        let event = if std::mem::take(&mut launch) {
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        } else {
            if !event::poll(Duration::from_millis(250))? {
                continue;
            }
            event::read()?
        };
        if let Event::Key(key) = event {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if detail.is_some() {
                match key.code {
                    KeyCode::Esc => detail = None,
                    KeyCode::Up => detail_scroll = detail_scroll.saturating_sub(1),
                    KeyCode::Down => detail_scroll = detail_scroll.saturating_add(1),
                    KeyCode::PageUp => detail_scroll = detail_scroll.saturating_sub(10),
                    KeyCode::PageDown => detail_scroll = detail_scroll.saturating_add(10),
                    KeyCode::Home => detail_scroll = 0,
                    KeyCode::End => detail_scroll = usize::MAX,
                    _ => {}
                }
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
            if let Some(view) = timeline.as_mut() {
                match key.code {
                    KeyCode::Up => {
                        view.move_selection(-1);
                        continue;
                    }
                    KeyCode::Down => {
                        view.move_selection(1);
                        continue;
                    }
                    KeyCode::PageUp => {
                        view.move_selection(-10);
                        continue;
                    }
                    KeyCode::PageDown => {
                        view.move_selection(10);
                        continue;
                    }
                    KeyCode::Home => {
                        view.move_selection(isize::MIN);
                        continue;
                    }
                    KeyCode::End => {
                        view.move_selection(isize::MAX);
                        continue;
                    }
                    KeyCode::Enter if input.is_empty() => {
                        if let Some(row) = view.selected() {
                            detail = Some((" Timeline event · Esc closes ", row.detail()));
                            detail_scroll = 0;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Esc => break,
                KeyCode::PageDown => scroll = scroll.saturating_add(10),
                KeyCode::PageUp => scroll = scroll.saturating_sub(10),
                KeyCode::Home => scroll = 0,
                KeyCode::End => scroll = usize::MAX,
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) if input.len() < 16384 => input.push(c),
                KeyCode::Enter => {
                    scroll = 0;
                    let line = std::mem::take(&mut input);
                    let (cmd, arg) = line.split_once(' ').unwrap_or((&line, ""));
                    if cmd == "reasoning" {
                        let entry = timeline.as_ref().and_then(timeline::Timeline::selected);
                        let decision = entry.and_then(|entry| entry.decision);
                        let attempt = entry.and_then(|entry| entry.attempt);
                        detail = Some((
                            " Private reasoning · Audited access · Esc closes ",
                            read_timeline_reasoning(
                                &client, &parsed, &selected, decision, attempt, arg, &token,
                            ),
                        ));
                        detail_scroll = 0;
                        continue;
                    }
                    if cmd == "more" && live_feed.is_some() {
                        continue;
                    }
                    live_feed = None;
                    let previous_page = timeline.take();
                    let recent = cmd == "timeline" && arg.trim() != "all";
                    output_title = "Tools";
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
                        output = "list | host | create <seed.toml> | select <id>\nsay <text> | timeline | decisions | more | status\nTimeline: ↑↓ select, Enter opens the full event, End follows the latest. Use timeline all and more to page through history. Select a decision or failed inference, then type reasoning for its reasoning and model output.\nlibrary | import <work.json> | revoke <work-id>\nshare-permissions | approve-share <peer> <work> <revision> | revoke-share <permission>\ngoals | self | graph | contacts | invitations | introduce <other-id> <note> | block | unblock | mute | unmute | drafts | draft <id> | memories | search <words> | search-options <JSON> (scoped recall; use graph <graph_node> on a hit)\ngraph [node-id] | graph-at <sequence> | rebuild-graph\npause | resume | refresh (end tiredness and sleep) | sleep [hours] (start a sleep with a review and a dream) | remove | pending | retry <id> | quit\nrequests (tools that the life asked for) | approve <id> [answer] | decline <id> [answer]\nshutdown (stop the daemon after the current operation)\nReads never wake a life. PgUp/PgDn scroll. Provider shown above.".into();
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
                            "shutdown" => Ok((Method::POST, "/v1/host/shutdown".into(), None)),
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
                            "/file" | "file" => load_file_for_chat(&role, arg)
                                .map_err(str::to_owned)
                                .map(|body| {
                                    (
                                        Method::POST,
                                        format!("/v1/threads/{selected}/messages"),
                                        Some(body),
                                    )
                                }),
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
                            "timeline" => Ok((
                                Method::GET,
                                format!(
                                    "/v1/replicants/{selected}/timeline{}",
                                    if recent { "?recent=true" } else { "" }
                                ),
                                None,
                            )),
                            "status" | "decisions" | "library" | "memories" | "goals"
                            | "drafts" | "self" => Ok((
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
                            "requests" => Ok((
                                Method::GET,
                                format!("/v1/replicants/{selected}/tool-requests"),
                                None,
                            )),
                            "approve" | "decline" => {
                                let (request, answer) = arg.split_once(' ').unwrap_or((arg, ""));
                                if request.len() >= 8
                                    && request.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                                {
                                    Ok((
                                        Method::POST,
                                        format!(
                                            "/v1/replicants/{selected}/tool-requests/{request}"
                                        ),
                                        Some(
                                            json!({"approved": cmd == "approve", "answer": answer}),
                                        ),
                                    ))
                                } else {
                                    Err(format!(
                                        "Use {cmd} <id> [answer]. Type requests to see the IDs."
                                    ))
                                }
                            }
                            "pause" | "resume" | "refresh" => Ok((
                                Method::POST,
                                format!("/v1/replicants/{selected}/{cmd}"),
                                None,
                            )),
                            "sleep" => status::sleep_seconds(arg).map(|seconds| {
                                (
                                    Method::POST,
                                    format!("/v1/replicants/{selected}/sleep"),
                                    Some(json!({"duration_seconds": seconds})),
                                )
                            }),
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
                            let response = if recent {
                                timeline::request_recent(&client, req)
                            } else {
                                req.send().map(|response| (response, false))
                            };
                            match response {
                                Ok((response, is_recent_page)) => {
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
                                            if status.is_success()
                                                && (cmd == "timeline"
                                                    || (cmd == "more" && page_kind == "timeline"))
                                            {
                                                let mut view = timeline::Timeline::default();
                                                view.set_page(&body, operator.as_deref());
                                                if recent
                                                    && let Some(cursor) =
                                                        body["next_cursor"].as_str()
                                                {
                                                    view.start_live();
                                                    live_feed = Some(timeline::LiveFeed::start(
                                                        client.clone(),
                                                        reqwest::Url::parse(&format!(
                                                            "{}/v1/replicants/{selected}/timeline",
                                                            url.trim_end_matches('/')
                                                        ))?,
                                                        token.trim().to_owned(),
                                                        cursor.to_owned(),
                                                    ));
                                                } else if is_recent_page {
                                                    view.move_selection(isize::MAX);
                                                }
                                                if cmd == "more"
                                                    && view.entries.is_empty()
                                                    && let Some(mut previous) = previous_page
                                                {
                                                    previous.no_newer_events = true;
                                                    view = previous;
                                                }
                                                timeline = Some(view);
                                                continue;
                                            }
                                            if cmd == "requests" && status.is_success() {
                                                output_title = " Tool requests ";
                                                output = status::tool_requests(&body);
                                                continue;
                                            }
                                            if cmd == "sleep"
                                                && (status.is_success()
                                                    || status == reqwest::StatusCode::CONFLICT)
                                            {
                                                output_title = " Sleep ";
                                                output = if status.is_success() {
                                                    "Asleep. The sleep review comes first, then a dream. Type self later to see a self-image. A message or refresh ends the sleep early."
                                                } else {
                                                    "Not possible now: the life is asleep already, is paused, or has a message to answer. Try again after the answer."
                                                }
                                                .into();
                                                continue;
                                            }
                                            if cmd == "self" && status.is_success() {
                                                output_title = " Self-image ";
                                                output = status::self_image(&body);
                                                continue;
                                            }
                                            if cmd == "status" {
                                                output_title = " Replicant status ";
                                                output = if status.is_success() {
                                                    status::summarize(&body)
                                                } else {
                                                    format!(
                                                        "Could not read replicant status ({status})."
                                                    )
                                                };
                                                continue;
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
                                        Err(_) if request.is_read() && !status.is_success() => {
                                            format!("Read failed ({status}).")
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

fn read_timeline_reasoning(
    client: &Client,
    base: &reqwest::Url,
    life: &str,
    decision: Option<Uuid>,
    attempt: Option<Uuid>,
    token_file: &str,
    session_token: &str,
) -> String {
    let (Ok(life), Some(decision)) = (Uuid::parse_str(life), decision) else {
        return "Select a decision in the timeline first.".into();
    };
    // Without a token file, use the session's own operator credential.
    let token = if token_file.trim().is_empty() {
        session_token.to_owned()
    } else {
        let Ok(token) = std::fs::read_to_string(token_file.trim()) else {
            return "Could not read the reasoning credential file.".into();
        };
        token
    };
    let path = match attempt {
        Some(attempt) => format!("attempts/{attempt}"),
        None => "reasoning".into(),
    };
    let Ok(url) = base.join(&format!(
        "/v1/operator/replicants/{life}/decisions/{decision}/{path}"
    )) else {
        return "Could not build the reasoning request.".into();
    };
    let Ok(response) = client.get(url).bearer_auth(token.trim()).send() else {
        return "Could not load reasoning from the daemon.".into();
    };
    match response.status().as_u16() {
        200 => match response.json::<Value>() {
            Ok(body) => render_reasoning(&body),
            Err(_) => "The daemon returned an unreadable reasoning response.".into(),
        },
        401 | 403 => {
            "This credential cannot read reasoning; use an operator or reasoning credential.".into()
        }
        404 => "No reasoning record was found for this decision.".into(),
        _ => "Could not load reasoning from the daemon.".into(),
    }
}

/// Reasoning first, then any rejected output in its own labelled section.
fn render_reasoning(body: &Value) -> String {
    let mut text = match body["text"].as_str().filter(|s| !s.is_empty()) {
        Some(text) if body["status"] == "truncated" => format!(
            "Retained excerpt · Transcript reached the storage limit.\n\n{}",
            sanitize(text)
        ),
        Some(text) => sanitize(text),
        None if body["status"] == "deleted" => "Reasoning for this decision was deleted.".into(),
        None => "The provider has no retained reasoning for this decision.".into(),
    };
    let rejected = &body["rejected_output"];
    if rejected.is_object() {
        let reason = [&body["failure_code"], &body["failure_field"]]
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(" at ");
        text.push_str("\n\n── Model output the engine did not accept ──");
        if !reason.is_empty() {
            text.push_str(&format!("\nReason: {}", sanitize(&reason)));
        }
        text.push_str(&match rejected["text"].as_str() {
            Some(output) if rejected["status"] == "truncated" => format!(
                "\nCut at the 48,000-byte storage limit.\n\n{}",
                sanitize(output)
            ),
            Some(output) => format!("\n\n{}", sanitize(output)),
            None => "\nThe rejected output was deleted.".into(),
        });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_output_has_its_own_labelled_section() {
        let body = serde_json::json!({"status":"complete","text":"Thinking.",
            "failure_code":"trailing_text","failure_field":null,
            "rejected_output":{"status":"truncated","text":"{} and prose"}});
        let text = render_reasoning(&body);
        let (reasoning, rejected) = text
            .split_once("Model output the engine did not accept")
            .unwrap();
        assert_eq!(reasoning.trim_end_matches(['\n', '─', ' ']), "Thinking.");
        assert!(rejected.contains("Reason: trailing_text"));
        assert!(rejected.contains("storage limit"));
        assert!(rejected.ends_with("{} and prose"));
        let plain = render_reasoning(&serde_json::json!({"status":"complete","text":"Only this."}));
        assert_eq!(plain, "Only this.");
    }
}
