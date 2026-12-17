use replicant_engine::tui::chat::{Chat, Composer, draw, wrapped};
use serde_json::json;
const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";
fn chat() -> Chat {
    let mut chat = Chat {
        actor: "creator".into(),
        role: "operator".into(),
        provider: "fixture".into(),
        ..Default::default()
    };
    chat.apply_lives(&json!([
        {"id":A,"name":"Mara","status":"running","creator_id":"creator"},
        {"id":B,"name":"Rowan","status":"running","creator_id":"creator"}
    ]));
    chat
}
#[test]
fn conversation_filters_private_foreign_and_peer_events_and_deduplicates_pages() {
    let mut chat = chat();
    let message = |seq, life, audience, sender, body| json!({"life_id":life,"sequence":seq,"kind":"message","audience":audience,"observed_at":"2026-12-14T12:00:00Z","payload":{"sender_id":sender,"body":body}});
    let page = json!({"items":[
        message(1,A,"participant","creator","Hello"),message(2,A,"participant",A,"Hi there"),
        message(3,A,"observer",B,"PEER_PRIVATE"),message(4,B,"participant","creator","FOREIGN_PRIVATE"),
        message(5,A,"participant",B,"WRONG_SENDER"),
        {"life_id":A,"sequence":6,"kind":"draft_revision_created","audience":"observer","payload":{"body":"DRAFT_PRIVATE"}},
        {"life_id":A,"sequence":7,"kind":"message","audience":"participant","payload":{"sender_id":A,"recipient_id":B,"body":"WRONG_RECIPIENT"}}
    ],"next_cursor":"opaque"});
    chat.apply_page(A, &page);
    chat.apply_page(A, &page);
    assert_eq!(chat.conversations[A].messages.len(), 2);
    assert_eq!(chat.conversations[A].cursor, "opaque");
    assert_eq!(chat.conversations[A].messages[&1].0, "You");
    assert_eq!(chat.conversations[A].messages[&2].0, "Mara");
    assert!(chat.conversations[B].messages.is_empty());
}
#[test]
fn uncertain_sends_preserve_key_body_and_target_across_selection_changes() {
    let mut chat = chat();
    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .insert("Hello 🦀");
    let original = chat.prepare_send(false).unwrap();
    assert!(chat.prepare_send(false).is_err());
    chat.sent(A, None);
    assert!(chat.prepare_send(false).is_err());
    let retry = chat.prepare_send(true).unwrap();
    assert_eq!(
        (retry.key, retry.body, retry.path),
        (original.key, original.body, original.path)
    );
    chat.selected = 1;
    chat.conversations
        .get_mut(B)
        .unwrap()
        .composer
        .insert("Separate draft");
    chat.sent(A, Some(202));
    assert!(chat.conversations[A].composer.text.is_empty());
    assert_eq!(chat.conversations[B].composer.text, "Separate draft");
    assert_eq!(chat.selected_id().as_deref(), Some(B));
}
#[test]
fn rejected_messages_preserve_draft_and_observers_and_paused_lives_cannot_send() {
    let mut chat = chat();
    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .insert("Keep me");
    chat.prepare_send(false).unwrap();
    chat.sent(A, Some(403));
    assert_eq!(chat.conversations[A].composer.text, "Keep me");
    assert!(chat.conversations[A].pending.is_none());
    chat.role = "observer".into();
    assert!(chat.prepare_send(false).is_err());
    chat.role = "operator".into();
    chat.lives[0].status = "paused".into();
    assert!(chat.prepare_send(false).is_err());
    chat.lives[0].status = "running".into();
    chat.actor = "other".into();
    assert!(chat.prepare_send(false).is_err());
}
#[test]
fn unicode_editing_and_wrapping_preserve_boundaries_and_strip_terminal_controls() {
    let mut c = Composer::default();
    c.insert("a🦀界");
    c.left();
    c.insert("é");
    assert_eq!(c.text, "a🦀é界");
    c.backspace();
    c.left();
    c.backspace();
    assert_eq!(c.text, "🦀界");
    c.insert("\x1b\x07x");
    assert!(!c.text.contains('\x1b'));
    assert_eq!(wrapped("a界b\nnext", 3), vec!["a界", "b", "nex", "t"]);
    c.insert(&"a".repeat(16385));
    assert!(c.text.len() < 16384);
}

#[test]
fn vertical_navigation_keeps_the_display_column_across_short_and_wrapped_lines() {
    let mut composer = Composer::default();
    composer.insert("ab界cd12\nx\npqrs");
    composer.cursor = "ab界".len();
    composer.move_vertical(5, -1);
    assert_eq!(composer.cursor, "ab界".len());
    composer.move_vertical(5, 1);
    assert_eq!(composer.cursor, "ab界cd12".len());
    composer.move_vertical(5, 1);
    assert_eq!(composer.cursor, "ab界cd12\nx".len());
    composer.move_vertical(5, 1);
    assert_eq!(composer.cursor, composer.text.len());
    composer.move_vertical(5, -1);
    composer.move_vertical(5, -1);
    composer.move_vertical(5, -1);
    composer.insert("!");
    assert_eq!(composer.text, "ab界!cd12\nx\npqrs");
}

#[test]
fn cursor_at_a_soft_wrap_uses_the_same_row_for_drawing_and_navigation() {
    use ratatui::{
        Terminal,
        backend::{Backend, TestBackend},
    };
    let mut chat = chat();
    let composer = &mut chat.conversations.get_mut(A).unwrap().composer;
    composer.insert(&"a".repeat(29));
    composer.left();
    let mut terminal = Terminal::new(TestBackend::new(48, 14)).unwrap();
    terminal.draw(|frame| draw(frame, &mut chat)).unwrap();
    let wrapped_cursor = terminal.backend_mut().get_cursor_position().unwrap();
    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .move_vertical(28, -1);
    terminal.draw(|frame| draw(frame, &mut chat)).unwrap();
    let start = terminal.backend_mut().get_cursor_position().unwrap();
    assert_eq!(start.x, wrapped_cursor.x);
    assert_eq!(start.y + 1, wrapped_cursor.y);
    assert_eq!(chat.conversations[A].composer.cursor, 0);
}
#[test]
fn page_down_works_at_once_after_too_many_page_ups() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut chat = chat();
    let conversation = chat.conversations.get_mut(A).unwrap();
    for n in 0..40 {
        let message = ("Mara".into(), String::new(), format!("message {n}"));
        conversation.messages.insert(n, message);
    }
    conversation.scroll = 10000;
    let mut terminal = Terminal::new(TestBackend::new(60, 20)).unwrap();
    let mut screen = |chat: &mut _| {
        terminal.draw(|frame| draw(frame, chat)).unwrap();
        let cells = &terminal.backend().buffer().content;
        cells.iter().map(|cell| cell.symbol()).collect::<String>()
    };
    let top = screen(&mut chat);
    assert!(top.contains("message 0 ") && top.contains("End for newer"));
    let scroll = chat.conversations[A].scroll;
    assert!(scroll < 130, "{scroll}");
    chat.conversations.get_mut(A).unwrap().scroll = scroll - 10;
    assert!(!screen(&mut chat).contains("message 0 "));
    chat.conversations.get_mut(A).unwrap().scroll = 0;
    let newest = screen(&mut chat);
    assert!(newest.contains("message 39") && !newest.contains("End for newer"));
}

#[test]
fn chat_renders_at_normal_small_and_minimum_terminal_sizes() {
    use ratatui::{Terminal, backend::TestBackend};
    let mut chat = chat();
    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .insert("Hello Mara");
    for (width, height) in [(120, 32), (60, 20), (48, 14), (30, 8)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, &mut chat)).unwrap();
        let content = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        if width >= 48 {
            assert!(content.contains("Mara"));
            assert!(content.contains("Message"));
        } else {
            assert!(content.contains("Enlarge"));
        }
    }
}

#[test]
fn list_command_opens_the_picker_without_sending_or_discarding_another_draft() {
    let mut chat = chat();
    chat.conversations
        .get_mut(B)
        .unwrap()
        .composer
        .insert("Keep my draft");
    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .insert("list");
    assert!(chat.open_list_command());
    assert!(chat.sidebar);
    assert_eq!(
        chat.lives
            .iter()
            .map(|life| life.name.as_str())
            .collect::<Vec<_>>(),
        ["Mara", "Rowan"]
    );
    assert!(chat.conversations[A].composer.text.is_empty());
    assert_eq!(chat.conversations[B].composer.text, "Keep my draft");
    assert!(chat.conversations[A].pending.is_none());

    chat.conversations
        .get_mut(A)
        .unwrap()
        .composer
        .insert("list the choices");
    assert!(!chat.open_list_command());
    assert_eq!(chat.conversations[A].composer.text, "list the choices");
}

#[test]
fn timeline_projects_messages_reflections_and_decisions_without_rendering_arbitrary_payloads() {
    use ratatui::{Terminal, backend::TestBackend};
    use replicant_engine::tui::timeline::Timeline;

    let date = "2026-12-14T23:09:17Z";
    let page = json!({"items":[
        {"life_id":A,"kind":"message","observed_at":date,"payload":{"sender_id":"creator","body":"Read this, Mara."}},
        {"life_id":A,"kind":"message","observed_at":date,"payload":{"sender_id":A,"body":"I finished the first page."}},
        {"life_id":A,"kind":"reflection_recorded","observed_at":date,"payload":{"body":"I noticed an unreliable narrator.","reasoning":"PRIVATE_TRACE"}},
        {"life_id":A,"kind":"policy_audit","observed_at":date,"payload":{"action_id":B,"verdict":"allow","reason":"within policy and scope","action_kind":"wait","text":"PRIVATE_TRACE"}}
    ]});
    let mut view = Timeline::default();
    view.set_page(&page, Some("creator"));
    assert_eq!(view.entries[0].actor, "Operator");
    assert_eq!(view.entries[1].actor, "Replicant");
    assert_eq!(view.entries[2].content, "I noticed an unreliable narrator.");
    view.move_selection(isize::MAX);
    assert_eq!(view.selected().unwrap().action, "Decided to wait");
    assert_eq!(view.selected().unwrap().decision.unwrap().to_string(), B);
    assert!(!view.selected().unwrap().content.contains("PRIVATE_TRACE"));
    view.move_selection(isize::MIN);
    for width in [48, 110] {
        let mut terminal = Terminal::new(TestBackend::new(width, 18)).unwrap();
        terminal
            .draw(|frame| view.draw(frame, frame.area()))
            .unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        for header in ["Time", "Action", "Actor", "Content"] {
            assert!(screen.contains(header));
        }
        assert!(!screen.contains("PRIVATE_TRACE"));
        if width == 110 {
            assert!(screen.contains("Read this, Mara."));
            assert!(screen.contains("I noticed an unreliable narrator."));
        }
    }
}

#[test]
fn status_distinguishes_failure_chosen_silence_and_delivery() {
    use replicant_engine::tui::status::summarize;

    let mut status = json!({
        "name":"Mara", "work_state":"idle", "lifecycle_status":"running", "active_ms":60_000,
        "queue":{"pending":0,"processing":0,"delayed":0},
        "last_creator_turn":{"job_status":"done","replied":false,"observed_at":"2026-12-14T23:09:17Z","error":"invalid structured decision; output withheld"},
        "next_wake_active_ms":125_000
    });
    let failed = summarize(&status);
    assert!(failed.contains("Mara · Idle"));
    assert!(failed.contains("Inference failed · invalid structured decision"));
    assert!(failed.contains("in 1m 5s"));
    status["last_creator_turn"]["error"] = serde_json::Value::Null;
    status["last_creator_turn"]["action_kind"] = json!("wait");
    status["last_creator_turn"]["verdict"] = json!("allow");
    assert!(summarize(&status).contains("Chose to wait."));
    status["last_creator_turn"]["action_kind"] = json!("read");
    assert!(summarize(&status).contains("Read from the library without sending a reply."));
    status["last_creator_turn"]["replied"] = json!(true);
    assert!(summarize(&status).contains("Reply delivered."));
}

#[test]
fn end_scroll_displays_the_final_wrapped_lines_of_an_open_view() {
    use ratatui::{Terminal, backend::TestBackend};
    use replicant_engine::tui::draw_text_view;

    let text = format!("START OF FILE\n{}\nEND OF FILE", "x".repeat(160));
    let mut terminal = Terminal::new(TestBackend::new(30, 5)).unwrap();
    let mut scroll = usize::MAX;
    terminal
        .draw(|frame| draw_text_view(frame, frame.area(), "File", &text, &mut scroll))
        .unwrap();
    let screen = |terminal: &Terminal<TestBackend>| {
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>()
    };
    assert!(screen(&terminal).contains("END OF FILE"));
    assert!(!screen(&terminal).contains("START OF FILE"));
    assert!(scroll > 0 && scroll < usize::MAX);
    scroll = 0;
    terminal
        .draw(|frame| draw_text_view(frame, frame.area(), "File", &text, &mut scroll))
        .unwrap();
    assert!(screen(&terminal).contains("START OF FILE"));
}

#[test]
fn slash_commands_leave_the_chat_box_and_never_reach_the_life() {
    let mut chat = chat();
    let mut enter = |text: &str| {
        let c = chat.conversations.get_mut(A).unwrap();
        c.composer = Default::default();
        c.composer.insert(text);
        let command = chat.take_command();
        (command, chat.conversations[A].composer.text.clone())
    };
    assert_eq!(enter("/shutdown"), (Some("shutdown".into()), String::new()));
    assert_eq!(
        enter("/graph some-node "),
        (Some("graph some-node".into()), String::new())
    );
    // A typing error stays in the box and is not sent.
    assert_eq!(
        enter("/shutdwon"),
        (Some(String::new()), "/shutdwon".into())
    );
    for message in [
        "hello",
        "/search tides",
        "/fetch https://example.org",
        "/file notes.txt",
        "/Users/me is a path",
        "/tmp/notes is a path",
        "/",
    ] {
        assert_eq!(enter(message), (None, message.into()));
    }
}

#[test]
fn clear_hides_old_messages_until_history_is_asked_for() {
    let mut chat = chat();
    let page = |seq: i64, body: &str, cursor: &str| json!({"items":[{"life_id":A,"sequence":seq,"kind":"message","audience":"participant","observed_at":"2026-12-14T12:00:00Z","payload":{"sender_id":"creator","body":body}}],"next_cursor":cursor});
    chat.apply_page(A, &page(1, "Old", "one"));
    chat.conversations.get_mut(A).unwrap().clearing = true;
    // A page that was already on its way does not bring old messages back.
    chat.apply_page(A, &page(2, "Late", "two"));
    chat.apply_clear(A, &page(3, "Newest", "three"));
    assert!(chat.conversations[A].messages.is_empty());
    assert_eq!(chat.conversations[A].cursor, "three");
    chat.apply_page(A, &page(4, "New", "four"));
    assert_eq!(chat.conversations[A].messages.len(), 1);

    // A later session starts from the same place.
    let mut later = self::chat();
    later.conversations.clear();
    later.cleared = chat.cleared.clone();
    later.apply_lives(&json!([{"id":A,"name":"Mara","status":"running","creator_id":"creator"}]));
    assert_eq!(later.conversations[A].cursor, "three");
    later.show_history(A);
    assert!(later.conversations[A].cursor.is_empty());
    assert!(later.cleared.is_empty());
}
