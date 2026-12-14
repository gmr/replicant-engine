//! Conversation-first HTTP client. Reads never create events or wake a life.
use super::{requests::Mutation, sanitize};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, List, ListItem, ListState, Paragraph},
};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Default)]
pub struct Composer {
    pub text: String,
    pub cursor: usize,
}
impl Composer {
    pub fn insert(&mut self, text: &str) {
        let text = sanitize(text);
        if self.text.len() + text.len() <= 16384 {
            self.text.insert_str(self.cursor, &text);
            self.cursor += text.len();
        }
    }
    pub fn left(&mut self) {
        self.cursor = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
    }
    pub fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }
    pub fn backspace(&mut self) {
        let end = self.cursor;
        self.left();
        self.text.replace_range(self.cursor..end, "");
    }
}
#[derive(Clone)]
pub struct Life {
    pub id: String,
    pub name: String,
    pub status: String,
    pub creator: String,
}
impl Life {
    pub(super) fn parse_list(value: &Value) -> Vec<Self> {
        let mut lives: Vec<_> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                Uuid::parse_str(id).ok()?;
                Some(Life {
                    id: id.into(),
                    name: sanitize(v["name"].as_str().unwrap_or("Unnamed")),
                    status: v["status"].as_str().unwrap_or("unknown").into(),
                    creator: v["creator_id"].as_str().unwrap_or("").into(),
                })
            })
            .collect();
        lives.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        lives
    }
}
#[derive(Default)]
pub struct Conversation {
    pub composer: Composer,
    pub cursor: String,
    pub messages: BTreeMap<i64, (String, String, String)>,
    pub notice: String,
    pub pending: Option<Mutation>,
    pub sending: bool,
    pub polling: bool,
    pub activity: Option<&'static str>,
    pub last_action: Option<&'static str>,
    pub scroll: usize,
}
#[derive(Default)]
pub struct Chat {
    pub lives: Vec<Life>,
    pub selected: usize,
    pub conversations: BTreeMap<String, Conversation>,
    pub actor: String,
    pub role: String,
    pub provider: String,
    pub sidebar: bool,
    pub hide_thinking: bool,
    pub help: bool,
    pub notice: String,
}
impl Chat {
    pub fn selected_id(&self) -> Option<String> {
        self.lives.get(self.selected).map(|l| l.id.clone())
    }
    pub fn open_list_command(&mut self) -> bool {
        let Some(id) = self.selected_id() else {
            return false;
        };
        let Some(conversation) = self.conversations.get_mut(&id) else {
            return false;
        };
        if conversation.pending.is_some()
            || !matches!(conversation.composer.text.trim(), "list" | "/list")
        {
            return false;
        }
        conversation.composer = Composer::default();
        self.sidebar = true;
        true
    }

    pub fn apply_lives(&mut self, value: &Value) {
        let selected = self.selected_id();
        self.lives = Life::parse_list(value);
        self.selected = selected
            .and_then(|id| self.lives.iter().position(|l| l.id == id))
            .unwrap_or(0);
        for life in &self.lives {
            self.conversations.entry(life.id.clone()).or_default();
        }
    }
    pub fn apply_page(&mut self, id: &str, value: &Value) {
        let Some(life) = self.lives.iter().find(|l| l.id == id) else {
            return;
        };
        let conversation = self.conversations.entry(id.into()).or_default();
        for event in value["items"].as_array().into_iter().flatten() {
            if chat_activity_allowed(&self.role)
                && event["life_id"] == id
                && event["audience"] == "observer"
            {
                // Only describe known events. Never render their payloads or model notes.
                conversation.last_action = match event["kind"].as_str() {
                    Some("work_read") => Some("Read a work"),
                    Some("draft_revision_created") => Some("Wrote privately"),
                    Some("reflection_recorded") => Some("Reflected"),
                    Some("opinion_recorded") => Some("Formed an opinion"),
                    Some("inference_failed") => Some("Generation failed"),
                    Some("work_reserved") => None,
                    _ => conversation.last_action,
                };
            }
            // An operator's timeline can contain other conversations and private events.
            // The chat surface displays only participant-visible messages in this pair.
            if event["life_id"] != id
                || event["kind"] != "message"
                || event["audience"] != "participant"
            {
                continue;
            }
            let payload = &event["payload"];
            let sender = payload["sender_id"].as_str().unwrap_or("");
            if life.creator != self.actor || (sender != self.actor && sender != id) {
                continue;
            }
            if payload["recipient_id"]
                .as_str()
                .is_some_and(|r| r != id && r != self.actor)
            {
                continue;
            }
            if let (Some(seq), Some(body)) = (event["sequence"].as_i64(), payload["body"].as_str())
            {
                let who = if sender == self.actor {
                    "You"
                } else {
                    &life.name
                };
                conversation.messages.insert(
                    seq,
                    (
                        who.into(),
                        sanitize(event["observed_at"].as_str().unwrap_or("")),
                        sanitize(body),
                    ),
                );
            }
        }
        while conversation.messages.len() > 500 {
            conversation.messages.pop_first();
        }
        if let Some(cursor) = value["next_cursor"].as_str() {
            conversation.cursor = cursor.into();
        }
    }
    pub fn toggle_thinking(&mut self) {
        self.hide_thinking = !self.hide_thinking;
        for c in self.conversations.values_mut() {
            c.activity = None;
        }
    }
    pub fn update_activity(&mut self, id: &str, status: &Value) {
        if self.hide_thinking || !chat_activity_allowed(&self.role) {
            return;
        }
        if let Some(c) = self.conversations.get_mut(id) {
            c.activity = match status["work_state"].as_str() {
                Some("processing") => Some("Thinking…"),
                Some("queued") => Some("Queued"),
                Some("retry_backoff") => Some("Waiting to retry"),
                Some("host_budget_exhausted" | "budget_exhausted") => {
                    Some("Waiting for compute budget")
                }
                Some("asleep") => Some("Sleeping"),
                Some("idle")
                    if status["latest_outcome"]["result"]["verdict"] == "hold_for_review" =>
                {
                    Some("An action was held for review")
                }
                Some("idle") => c.last_action,
                _ => None,
            };
        }
    }
    pub fn prepare_send(&mut self, retry: bool) -> Result<Mutation, &'static str> {
        let life = self
            .lives
            .get(self.selected)
            .ok_or("Select a replicant first.")?;
        if !matches!(self.role.as_str(), "operator" | "participant" | "agent")
            || life.creator != self.actor
        {
            return Err(
                "Chat is available to this replicant's creator. This credential can only inspect it.",
            );
        }
        if life.status != "running" {
            return Err("This replicant is paused. Resume it in Advanced tools before sending.");
        }
        let conversation = self.conversations.entry(life.id.clone()).or_default();
        if conversation.sending {
            return Err("Sending…");
        }
        let request = if retry {
            conversation
                .pending
                .clone()
                .ok_or("There is no uncertain message to retry.")?
        } else {
            if conversation.pending.is_some() {
                return Err("Delivery is uncertain. Ctrl+R retries the same message safely.");
            }
            if conversation.composer.text.trim().is_empty() {
                return Err("Write a message first.");
            }
            Mutation {
                method: Method::POST,
                path: format!("/v1/threads/{}/messages", life.id),
                body: Some(json!({"body":conversation.composer.text})),
                key: Uuid::new_v4().to_string(),
            }
        };
        conversation.pending = Some(request.clone());
        conversation.sending = true;
        conversation.notice = "Sending…".into();
        Ok(request)
    }
    pub fn sent(&mut self, id: &str, status: Option<u16>) {
        let Some(c) = self.conversations.get_mut(id) else {
            return;
        };
        c.sending = false;
        match status {
            Some(200..=299) => { c.pending=None; c.composer=Composer::default(); c.scroll=0; c.notice="Delivered to inbox".into(); }
            Some(code) if code<500 && code!=408 => { c.pending=None; c.notice=match code { 403=>"Message not accepted: contact or credential does not permit it.", 404=>"Replicant is unavailable.",409=>"Message not accepted: the replicant's state changed.",429=>"Inbox is full. Your draft is preserved; try later.",_=>"Message not accepted. Your draft is preserved." }.into(); }
            _=>c.notice="Delivery uncertain. Ctrl+R retries this exact message without duplicating it. Keep this TUI open until resolved.".into(),
        }
    }
}
fn chat_activity_allowed(role: &str) -> bool {
    matches!(role, "operator" | "observer")
}
#[derive(Clone)]
enum Kind {
    Lives,
    ScopedLives(Vec<String>),
    Page(String),
    Activity(String),
    Send(String),
}
struct Task {
    kind: Kind,
    request: Mutation,
}
struct Reply {
    kind: Kind,
    status: Option<u16>,
    body: Value,
}
fn get(path: String) -> Mutation {
    Mutation {
        method: Method::GET,
        path,
        body: None,
        key: String::new(),
    }
}
fn perform(client: &Client, url: &str, token: &str, r: &Mutation) -> (Option<u16>, Value) {
    let mut req = client
        .request(r.method.clone(), format!("{url}{}", r.path))
        .bearer_auth(token);
    if !r.key.is_empty() {
        req = req.header("Idempotency-Key", &r.key);
    }
    if let Some(body) = &r.body {
        req = req.json(body);
    }
    match req.send() {
        Ok(response) => {
            let status = response.status().as_u16();
            match response.json() {
                Ok(body) => (Some(status), body),
                Err(_) => (None, Value::Null),
            }
        }
        Err(_) => (None, Value::Null),
    }
}
fn worker(
    client: Client,
    url: String,
    token: String,
) -> (mpsc::SyncSender<Task>, mpsc::Receiver<Reply>) {
    let (send, receive) = mpsc::sync_channel::<Task>(8);
    let (results, replies) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(task) = receive.recv() {
            let (status, body) = if let Kind::ScopedLives(ids) = &task.kind {
                let mut lives = vec![];
                let mut error = None;
                for id in ids {
                    let (status, life) =
                        perform(&client, &url, &token, &get(format!("/v1/replicants/{id}")));
                    if status == Some(200) {
                        lives.push(life);
                    } else if status != Some(404) {
                        error = Some(status);
                    }
                }
                match error {
                    Some(status) => (status, Value::Null),
                    None => (Some(200), json!(lives)),
                }
            } else {
                perform(&client, &url, &token, &task.request)
            };
            if results
                .send(Reply {
                    kind: task.kind,
                    status,
                    body,
                })
                .is_err()
            {
                break;
            }
        }
    });
    (send, replies)
}
/// Prewrap using terminal display widths, preserving explicit newlines and Unicode.
pub fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = vec![];
    let mut line = String::new();
    let mut columns = 0;
    for c in text.chars() {
        if c == '\n' {
            lines.push(std::mem::take(&mut line));
            columns = 0;
            continue;
        }
        let size = if c.is_ascii() {
            1
        } else {
            Line::from(c.to_string()).width()
        };
        if columns + size > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            columns = 0;
        }
        line.push(c);
        columns += size;
    }
    lines.push(line);
    lines
}
pub fn draw(frame: &mut Frame, chat: &Chat) {
    let area = frame.area();
    if area.width < 48 || area.height < 14 {
        frame.render_widget(
            Paragraph::new("Enlarge the terminal to at least 48 × 14. Ctrl+Q quits."),
            area,
        );
        return;
    }
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(6),
        Constraint::Length(2),
    ])
    .split(area);
    let thinking = if !chat_activity_allowed(&chat.role) {
        "restricted"
    } else if chat.hide_thinking {
        "off"
    } else {
        "on"
    };
    let heading = format!(
        " Replicant Engine  ·  {}  ·  {}  ·  {} ",
        chat.actor, chat.role, chat.provider
    );
    frame.render_widget(
        Paragraph::new(format!(
            "F2 Tools   F3 Help   F4 Thinking {thinking}   Ctrl+Q Quit"
        ))
        .block(
            Block::bordered()
                .title(sanitize(&heading))
                .border_style(Style::default().fg(Color::Cyan)),
        ),
        rows[0],
    );
    let columns = Layout::horizontal([
        Constraint::Length(if area.width < 80 { 18 } else { 25 }),
        Constraint::Min(20),
    ])
    .split(rows[1]);
    let items: Vec<_> = chat
        .lives
        .iter()
        .map(|l| ListItem::new(format!("{}\n  {}", l.name, l.status)))
        .collect();
    let mut selection =
        ListState::default().with_selected((!items.is_empty()).then_some(chat.selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(
                Block::bordered()
                    .title(" Replicants ")
                    .border_style(Style::default().fg(if chat.sidebar {
                        Color::Cyan
                    } else {
                        Color::DarkGray
                    })),
            )
            .highlight_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("› "),
        columns[0],
        &mut selection,
    );
    let right = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(5),
        Constraint::Length(2),
    ])
    .split(columns[1]);
    let life = chat.lives.get(chat.selected);
    let conversation = life.and_then(|l| chat.conversations.get(&l.id));
    let title = life.map_or(" Chat ".into(), |l| format!(" {} · {} ", l.name, l.status));
    let width = right[0].width.saturating_sub(2) as usize;
    let height = right[0].height.saturating_sub(2) as usize;
    let mut lines = Vec::<Line>::new();
    let hint = if chat.help {
        Some(
            "F3 closes help. F2 opens advanced commands.\nType list or press Tab to open the life picker. ↑ ↓ moves, Enter selects.\nEnter sends. Ctrl+J inserts a new line.\n/search <public topic> and /fetch <public HTTPS URL> use enabled web tools.\nPgUp / PgDn scroll. Ctrl+R retries an uncertain send.\nF4 toggles activity for operators and observers. Private reasoning is excluded.\nCtrl+Q exits.",
        )
    } else if life.is_none() {
        Some("Use F2 and type create examples/mara.toml to get started.")
    } else if life.is_some_and(|l| l.creator != chat.actor) {
        Some("Chat requires the creator’s credential. Use F2 to inspect this life.")
    } else if conversation.is_none_or(|c| c.messages.is_empty()) {
        Some("Start a conversation by typing below. Replies appear here automatically.")
    } else {
        None
    };
    let scroll = conversation.map_or(0, |c| c.scroll);
    if let Some(hint) = hint {
        lines.extend(wrapped(hint, width).into_iter().map(Line::from));
    } else if let Some(c) = conversation {
        // Render from the newest message back, stopping at the top of the viewport.
        for (who, time, body) in c.messages.values().rev() {
            let stamp = time.get(11..16).unwrap_or("");
            lines.push(Line::default());
            lines.extend(wrapped(body, width).into_iter().rev().map(Line::from));
            lines.push(Line::styled(
                format!("{who}   {stamp} UTC"),
                Style::default()
                    .fg(if who == "You" {
                        Color::Cyan
                    } else {
                        Color::Green
                    })
                    .add_modifier(Modifier::BOLD),
            ));
            if lines.len() >= height + scroll {
                break;
            }
        }
        lines.reverse();
    }
    let offset = if chat.help {
        scroll.min(lines.len().saturating_sub(height))
    } else {
        lines.len().saturating_sub(height + scroll)
    };
    frame.render_widget(
        Paragraph::new(
            lines
                .into_iter()
                .skip(offset)
                .take(height)
                .collect::<Vec<_>>(),
        )
        .block(Block::bordered().title(title)),
        right[0],
    );
    let composer = conversation.map(|c| &c.composer);
    let text = composer.map_or("", |c| c.text.as_str());
    let width = right[1].width.saturating_sub(2) as usize;
    let input = wrapped(text, width);
    let prefix = wrapped(composer.map_or("", |c| &c.text[..c.cursor]), width);
    let cursor_row = prefix.len().saturating_sub(1);
    let first = cursor_row.saturating_sub(2);
    frame.render_widget(
        Paragraph::new(
            input
                .into_iter()
                .skip(first)
                .take(3)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .block(
            Block::bordered()
                .title(" Message · Enter sends ")
                .border_style(Style::default().fg(if chat.sidebar {
                    Color::DarkGray
                } else {
                    Color::Cyan
                })),
        ),
        right[1],
    );
    if !chat.sidebar && conversation.is_some_and(|c| c.pending.is_none()) {
        let x = prefix
            .last()
            .map_or(0, |s| Line::from(s.as_str()).width())
            .min(width.saturating_sub(1));
        frame.set_cursor_position((
            right[1].x + 1 + x as u16,
            right[1].y + 1 + (cursor_row - first) as u16,
        ));
    }
    frame.render_widget(
        Paragraph::new(sanitize(&conversation.map_or_else(String::new, |c| {
            if !chat.hide_thinking
                && chat_activity_allowed(&chat.role)
                && let Some(activity) = c.activity
            {
                format!("{activity}\n{}", c.notice)
            } else {
                c.notice.clone()
            }
        })))
        .style(Style::default().fg(Color::Yellow)),
        right[2],
    );
    frame.render_widget(
        Paragraph::new(sanitize(&format!(
            "{}\nlist / Tab choose life · ↑↓ move · Enter select or send · Ctrl+R retry",
            chat.notice
        ))),
        rows[2],
    );
}

pub fn run(url: &str, token_file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let parsed = reqwest::Url::parse(url)?;
    if parsed.scheme() != "http"
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
    {
        return Err("client requires a loopback HTTP URL".into());
    }
    let token = std::fs::read_to_string(token_file)?.trim().to_owned();
    let url = url.trim_end_matches('/').to_owned();
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let identity: Value = client
        .get(format!("{url}/v1/me"))
        .bearer_auth(&token)
        .send()?
        .error_for_status()?
        .json()?;
    let health: Value = client
        .get(format!("{url}/v1/health"))
        .send()?
        .error_for_status()?
        .json()?;
    let mut chat = Chat {
        actor: identity["actor_id"].as_str().unwrap_or("").into(),
        role: identity["role"].as_str().unwrap_or("").into(),
        provider: health["provider"].as_str().unwrap_or("unknown").into(),
        sidebar: false,
        ..Default::default()
    };
    let scopes = identity["life_scope"]
        .as_str()
        .unwrap_or("")
        .split(',')
        .filter(|id| Uuid::parse_str(id).is_ok())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let (tasks, replies) = worker(client, url.clone(), token);
    let mut next_list = Instant::now();
    let mut next_page = Instant::now();
    let mut listing = false;
    let mut preferred_selection: Option<String> = None;
    loop {
        enable_raw_mode()?;
        let guard = super::TerminalGuard;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            event::EnableBracketedPaste
        )?;
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let advanced = loop {
            while let Ok(reply) = replies.try_recv() {
                match reply.kind {
                    Kind::Lives | Kind::ScopedLives(_) => {
                        listing = false;
                        if reply.status == Some(200) {
                            chat.apply_lives(&reply.body);
                            if let Some(id) = preferred_selection.as_deref()
                                && let Some(index) =
                                    chat.lives.iter().position(|life| life.id == id)
                            {
                                chat.selected = index;
                                preferred_selection = None;
                                next_page = Instant::now();
                            }
                            chat.notice.clear();
                        } else {
                            chat.notice =
                                "Cannot refresh replicants. Check the daemon and credential."
                                    .into();
                            if matches!(reply.status, Some(401 | 403)) {
                                chat.lives.clear();
                                chat.conversations.clear();
                            }
                        }
                    }
                    Kind::Page(id) => {
                        if let Some(c) = chat.conversations.get_mut(&id) {
                            c.polling = false;
                        }
                        if reply.status == Some(200) {
                            chat.apply_page(&id, &reply.body);
                        } else if let Some(c) = chat.conversations.get_mut(&id) {
                            c.notice =
                                "Cannot refresh conversation. Retrying automatically.".into();
                            if matches!(reply.status, Some(401 | 403 | 404)) {
                                c.messages.clear();
                                c.cursor.clear();
                            }
                        }
                    }
                    Kind::Activity(id) => chat.update_activity(&id, &reply.body),
                    Kind::Send(id) => {
                        chat.sent(&id, reply.status);
                        next_page = Instant::now();
                    }
                }
            }
            if !listing && Instant::now() >= next_list {
                let kind = if chat.role == "operator" {
                    Kind::Lives
                } else {
                    Kind::ScopedLives(scopes.clone())
                };
                if tasks
                    .try_send(Task {
                        kind,
                        request: get("/v1/replicants".into()),
                    })
                    .is_ok()
                {
                    listing = true;
                    next_list = Instant::now() + Duration::from_secs(5);
                }
            }
            if Instant::now() >= next_page
                && let Some(id) = chat.selected_id()
            {
                let c = chat.conversations.entry(id.clone()).or_default();
                if !c.polling {
                    let mut path = format!("/v1/threads/{id}/messages");
                    if !c.cursor.is_empty() {
                        let mut uri = reqwest::Url::parse("http://localhost/")?;
                        uri.query_pairs_mut().append_pair("cursor", &c.cursor);
                        path.push('?');
                        path.push_str(uri.query().unwrap_or(""));
                    }
                    if tasks
                        .try_send(Task {
                            kind: Kind::Page(id.clone()),
                            request: get(path),
                        })
                        .is_ok()
                    {
                        c.polling = true;
                        if !chat.hide_thinking && chat_activity_allowed(&chat.role) {
                            let _ = tasks.try_send(Task {
                                request: get(format!("/v1/replicants/{id}/status")),
                                kind: Kind::Activity(id),
                            });
                        }
                        next_page = Instant::now() + Duration::from_secs(1);
                    }
                }
            }
            terminal.draw(|f| draw(f, &chat))?;
            if !event::poll(Duration::from_millis(50))? {
                continue;
            }
            let event = event::read()?;
            if let Event::Paste(text) = event {
                if !chat.sidebar
                    && let Some(id) = chat.selected_id()
                {
                    let c = chat.conversations.entry(id).or_default();
                    if c.pending.is_none() {
                        c.composer.insert(&text);
                    }
                }
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind != KeyEventKind::Press {
                continue;
            }
            if key.code == KeyCode::Char('q') && key.modifiers.contains(KeyModifiers::CONTROL) {
                break false;
            }
            match key.code {
                KeyCode::F(2) => break true,
                KeyCode::F(1) => chat.help = false,
                KeyCode::F(3) => {
                    chat.help = !chat.help;
                    if let Some(id) = chat.selected_id() {
                        chat.conversations.entry(id).or_default().scroll = 0;
                    }
                }
                KeyCode::F(4) => {
                    chat.toggle_thinking();
                    next_page = Instant::now();
                }
                _ if chat.help
                    && !matches!(key.code, KeyCode::Esc | KeyCode::PageUp | KeyCode::PageDown) =>
                {
                    continue;
                }
                KeyCode::Tab => chat.sidebar = !chat.sidebar,
                KeyCode::Esc => {
                    chat.sidebar = true;
                    chat.help = false;
                }
                KeyCode::Up if chat.sidebar => {
                    preferred_selection = None;
                    chat.selected = chat.selected.saturating_sub(1);
                    next_page = Instant::now();
                }
                KeyCode::Down if chat.sidebar => {
                    preferred_selection = None;
                    chat.selected = (chat.selected + 1).min(chat.lives.len().saturating_sub(1));
                    next_page = Instant::now();
                }
                KeyCode::Enter if chat.sidebar => chat.sidebar = chat.lives.is_empty(),
                KeyCode::PageUp | KeyCode::PageDown => {
                    if let Some(id) = chat.selected_id() {
                        let c = chat.conversations.entry(id).or_default();
                        if (key.code == KeyCode::PageUp) != chat.help {
                            c.scroll = c.scroll.saturating_add(10).min(10000);
                        } else {
                            c.scroll = c.scroll.saturating_sub(10);
                        }
                    }
                }
                KeyCode::Enter if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                    if !chat.open_list_command() {
                        send(&mut chat, &tasks, false);
                    }
                }
                KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    send(&mut chat, &tasks, true)
                }
                _ if !chat.sidebar => {
                    if let Some(id) = chat.selected_id() {
                        let c = chat.conversations.entry(id).or_default();
                        if c.pending.is_none() {
                            match key.code {
                                KeyCode::Char(ch)
                                    if !key
                                        .modifiers
                                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                                {
                                    c.composer.insert(&ch.to_string())
                                }
                                KeyCode::Char('j')
                                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                {
                                    c.composer.insert("\n")
                                }
                                KeyCode::Enter => c.composer.insert("\n"),
                                KeyCode::Backspace => c.composer.backspace(),
                                KeyCode::Left => c.composer.left(),
                                KeyCode::Right => c.composer.right(),
                                KeyCode::Home => c.composer.cursor = 0,
                                KeyCode::End => c.composer.cursor = c.composer.text.len(),
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        };
        drop(terminal);
        drop(guard);
        if !advanced {
            return Ok(());
        }
        let selected = super::run_commands(
            &url,
            token_file,
            chat.selected_id().as_deref().unwrap_or(""),
        )?;
        if !selected.is_empty() {
            if let Some(index) = chat.lives.iter().position(|life| life.id == selected) {
                chat.selected = index;
            }
            preferred_selection = Some(selected);
        }
        next_list = Instant::now();
        next_page = Instant::now();
    }
}
fn send(chat: &mut Chat, tasks: &mpsc::SyncSender<Task>, retry: bool) {
    let Some(id) = chat.selected_id() else {
        chat.notice = "Select a replicant first.".into();
        return;
    };
    match chat.prepare_send(retry) {
        Ok(request) => {
            if tasks
                .try_send(Task {
                    kind: Kind::Send(id.clone()),
                    request,
                })
                .is_err()
            {
                let c = chat
                    .conversations
                    .get_mut(&id)
                    .expect("selected conversation");
                c.sending = false;
                c.notice = "Connection queue busy. Ctrl+R retries this message.".into();
            }
        }
        Err(message) => chat.conversations.entry(id).or_default().notice = message.into(),
    }
}
