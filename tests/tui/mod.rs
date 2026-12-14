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
        terminal.draw(|f| draw(f, &chat)).unwrap();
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
